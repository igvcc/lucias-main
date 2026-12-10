#!/usr/bin/env python3
"""Unified QA analyzer for Lucias runtime logs and consecutive frame captures.

Produces:
  1. Log fault audit: counts & ranks ERROR lucias_gpu::regions, D3D12 ERROR/CORRUPTION,
     indirect execution drops, missing pipelines, stalls, VRAM budget overflow,
     pager refusals, and Avg/p95/p99 FPS.
  2. Consecutive-frame flicker analysis: compares consecutive PNG captures (when
     captured with LUCIAS_CAPTURE_WORLD_EVERY=1 on a static camera) to detect
     dark/shadow temporal flickering and emit a flicker heatmap PNG.
"""
import argparse
import collections
import glob
import math
import os
import re
import statistics
import sys


def analyze_log(log_path: str) -> dict:
    stats = {
        "world_fps": [],
        "world_p99": [],
        "world_vram_used": [],
        "world_vram_budget": [],
        "world_cpu_prep": [],
        "world_draws": [],
        "regions_errors": collections.Counter(),
        "d3d12_errors": collections.Counter(),
        "indirect_drops": collections.Counter(),
        "stalls": [],
        "panics": [],
        "pager_refusals": 0,
        "dropped_no_pso": 0,
    }
    if not os.path.isfile(log_path):
        return stats

    ansi = re.compile(r"\x1b\[[0-9;]*m")
    with open(log_path, "r", encoding="utf-8", errors="replace") as f:
        for raw_line in f:
            s = ansi.sub("", raw_line).strip()
            if "fps, " in s and "draws/frame" in s:
                m_fps = re.search(r"(\d+(?:\.\d+)?)\s+fps,\s+(\d+(?:\.\d+)?)\s+ms/frame", s)
                m_draws = re.search(r"(\d+)\s+draws/frame", s)
                m_prep = re.search(r"\((\d+(?:\.\d+)?)\s+ms preparing", s)
                m_no_pso = re.search(r"dropped per frame:\s+(\d+)\s+without a host pipeline", s)
                if m_fps and m_draws:
                    fps = float(m_fps.group(1))
                    draws = int(m_draws.group(1))
                    if draws > 100 and fps > 0:
                        stats["world_fps"].append(fps)
                        stats["world_draws"].append(draws)
                        if m_prep:
                            stats["world_cpu_prep"].append(float(m_prep.group(1)))
                        if m_no_pso:
                            stats["dropped_no_pso"] += int(m_no_pso.group(1))
            elif "99th percentile" in s or "99th " in s:
                m = re.search(r"99th(?:\s+percentile)?\s+(\d+(?:\.\d+)?)", s)
                if m and stats["world_fps"]:
                    stats["world_p99"].append(float(m.group(1)))
            elif "in use " in s and "MB of a budget of " in s:
                m = re.search(r"in use\s+(\d+)\s+MB of a budget of\s+(\d+)\s+MB", s)
                if m and stats["world_fps"]:
                    stats["world_vram_used"].append(int(m.group(1)))
                    stats["world_vram_budget"].append(int(m.group(2)))
            elif "streamed memory: " in s and "refusals" in s:
                m = re.search(r"streamed memory:\s+(\d+)\s+refusals", s)
                if m:
                    stats["pager_refusals"] = max(stats["pager_refusals"], int(m.group(1)))

            if "ERROR lucias_gpu::regions" in s or "ERROR larp_gpu::regions" in s:
                m = re.search(r"(reader|asker)=([^\s]+)", s)
                key = m.group(2) if m else "unknown"
                stats["regions_errors"][key] += 1
            elif "D3D12 debug layer:" in s:
                m_id = re.search(r"id=(\d+)\s+severity=(\d+)", s)
                if m_id and int(m_id.group(2)) <= 1:
                    norm = re.sub(r"0x[0-9a-fA-F]+", "0x...", s.split("D3D12 debug layer: ", 1)[1])
                    stats["d3d12_errors"][f"id={m_id.group(1)}: {norm[:150]}"] += 1
            elif "indirect execution: dropped" in s:
                m = re.search(r"stride=(\d+).*?max=(\d+)", s)
                key = f"stride={m.group(1)} max={m.group(2)}" if m else s[-80:]
                stats["indirect_drops"][key] += 1
            elif "WARN lucias_gpu::stall:" in s and "no frame begun" in s:
                stats["stalls"].append(s[:180])
            elif "panicked at" in s or "unhandled exception" in s or "0x887A000" in s:
                stats["panics"].append(s[:200])

    return stats


def analyze_flicker(frames_dir: str, out_heatmap: str) -> dict:
    result = {"frames": 0, "pairs": 0, "mean_luma_diff": 0.0, "flicker_pct": 0.0, "max_pair_flicker_pct": 0.0}
    if not frames_dir or not os.path.isdir(frames_dir):
        return result
    def _frame_num(p: str) -> int:
        m = re.search(r"(\d+)(?=\.png$)", os.path.basename(p))
        return int(m.group(1)) if m else 0

    pngs = sorted(glob.glob(os.path.join(frames_dir, "*.png")), key=_frame_num)
    result["frames"] = len(pngs)
    if len(pngs) < 2:
        return result
    try:
        from PIL import Image
        import numpy as np
    except ImportError:
        result["note"] = "PIL/numpy not installed; skipping pixel flicker heatmap"
        return result

    prev = None
    pair_diffs = []
    pair_flickers = []
    heat = None
    # Sample last 30 consecutive open-world frames (numerically sorted)
    for p in pngs[-30:]:
        try:
            with Image.open(p) as im:
                img = im.convert("RGB")
                arr = np.asarray(img, dtype=np.float32)
        except Exception:
            # Skip any partially flushed frame captured right as the process exited
            continue
        luma = 0.2126 * arr[:, :, 0] + 0.7152 * arr[:, :, 1] + 0.0722 * arr[:, :, 2]
        if prev is not None and prev.shape == luma.shape:
            diff = np.abs(luma - prev)
            pair_diffs.append(float(diff.mean()))
            # Pixel flickering threshold: > 18 luma jump between adjacent frames
            mask = diff > 18.0
            pair_flickers.append(float(mask.mean() * 100.0))
            if heat is None:
                heat = np.zeros_like(diff)
            heat = np.maximum(heat, diff)
        prev = luma

    if pair_diffs:
        result["pairs"] = len(pair_diffs)
        result["mean_luma_diff"] = round(statistics.mean(pair_diffs), 3)
        result["flicker_pct"] = round(statistics.mean(pair_flickers), 3)
        result["max_pair_flicker_pct"] = round(max(pair_flickers), 3)
        if heat is not None and out_heatmap:
            norm = np.clip(heat * 4.0, 0, 255).astype(np.uint8)
            rgb = np.stack([norm, np.clip(norm // 2, 0, 255), np.zeros_like(norm)], axis=-1)
            Image.fromarray(rgb).save(out_heatmap)
            result["heatmap"] = out_heatmap
    return result


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--log", required=True)
    ap.add_argument("--frames", default="")
    ap.add_argument("--heatmap", default="")
    ap.add_argument("--out", required=True)
    args = ap.parse_args()

    st = analyze_log(args.log)
    fl = analyze_flicker(args.frames, args.heatmap)

    lines = ["# Lucias Live QA Report", ""]
    if st["world_fps"]:
        avg_fps = statistics.mean(st["world_fps"])
        min_fps = min(st["world_fps"])
        avg_p99 = statistics.mean(st["world_p99"]) if st["world_p99"] else 0.0
        avg_prep = statistics.mean(st["world_cpu_prep"]) if st["world_cpu_prep"] else 0.0
        max_vram = max(st["world_vram_used"]) if st["world_vram_used"] else 0
        min_budget = min(st["world_vram_budget"]) if st["world_vram_budget"] else 0
        lines += [
            "## Performance & VRAM (Open World)",
            f"- Samples: {len(st['world_fps'])}",
            f"- **Avg FPS**: {avg_fps:.2f} (Min: {min_fps:.2f})",
            f"- **Avg p99**: {avg_p99:.1f} ms | **Avg CPU prep**: {avg_prep:.2f} ms",
            f"- **Peak VRAM**: {max_vram} MB / {min_budget} MB budget",
            f"- **Pager refusals**: {st['pager_refusals']} | **Dropped (no PSO)**: {st['dropped_no_pso']}",
            "",
        ]
    else:
        lines += ["## Performance & VRAM", "- No open-world frames (>100 draws/frame) recorded.", ""]

    lines += [
        "## Flicker Analysis",
        f"- Frames: {fl['frames']} | Pairs: {fl['pairs']}",
        f"- Mean luma diff: {fl['mean_luma_diff']} | **Flicker pixels (>18 luma)**: {fl['flicker_pct']}% (max pair: {fl['max_pair_flicker_pct']}%)",
    ]
    if fl.get("heatmap"):
        lines.append(f"- Heatmap saved: `{fl['heatmap']}`")
    if fl.get("note"):
        lines.append(f"- Note: {fl['note']}")
    lines.append("")

    lines.append(f"## GPU Region Read Errors ({sum(st['regions_errors'].values())} total)")
    for k, v in st["regions_errors"].most_common(10):
        lines.append(f"- `{k}`: {v}")
    lines.append("")

    lines.append(f"## D3D12 Debug Layer Errors ({sum(st['d3d12_errors'].values())} total)")
    for k, v in st["d3d12_errors"].most_common(15):
        lines.append(f"- ({v}x) `{k}`")
    lines.append("")

    lines.append(f"## Dropped Indirect Executions ({sum(st['indirect_drops'].values())} total)")
    for k, v in st["indirect_drops"].most_common(10):
        lines.append(f"- `{k}`: {v}")
    lines.append("")

    lines.append(f"## Stalls ({len(st['stalls'])}) & Panics/Device-Lost ({len(st['panics'])})")
    for s in st["stalls"][:5]:
        lines.append(f"- STALL: `{s}`")
    for p in st["panics"][:5]:
        lines.append(f"- PANIC/FAULT: `{p}`")

    os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
    with open(args.out, "w", encoding="utf-8") as f:
        f.write("\n".join(lines) + "\n")
    print("\n".join(lines))


if __name__ == "__main__":
    main()
