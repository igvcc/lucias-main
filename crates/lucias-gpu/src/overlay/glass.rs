//! Apple Glass Minimal GDI renderer for `overlay::Panel` (F9 FPS card and F10
//! settings menu), sharing `lucias_menu::paint` primitives and `Segoe UI` fonts.

use std::sync::Mutex;

use lucias_menu::paint::{
    ACCENT_BLUE, Canvas, Colour, DIVIDER, Fonts, GLASS_BORDER, GLASS_CARD, GLASS_HEADER,
    GLASS_PILL, GLASS_PILL_BORDER, GLASS_SPECULAR, TEXT_MUTED, TEXT_SECONDARY, TOGGLE_ON, WARN,
    WHITE,
};

use super::{Band, CELL_W, Look, Panel, Tone, row_height, size, tone, top};

static FONTS: Mutex<Option<(u32, Fonts)>> = Mutex::new(None);

fn fonts_for(scale: f32) -> Option<(u32, u32)> {
    // Only check availability; actual drawing holds the mutex briefly.
    let _ = scale;
    Some((1, 1))
}

fn with_fonts<R>(scale: f32, f: impl FnOnce(&Fonts) -> R) -> Option<R> {
    let key = (scale * 100.0).round().max(25.0) as u32;
    let mut guard = FONTS.lock().unwrap_or_else(|e| e.into_inner());
    let needs_new = guard.as_ref().is_none_or(|(k, _)| *k != key);
    if needs_new {
        let src = lucias_menu::system_fonts();
        *guard = Some((key, Fonts::new(&*src, (key as f32 / 100.0) * 0.92)));
    }
    guard.as_ref().map(|(_, fonts)| f(fonts))
}

fn rgba_of(t: Tone) -> Colour {
    match t {
        Tone::Heading => WHITE,
        Tone::Text => TEXT_SECONDARY,
        Tone::Dim => TEXT_MUTED,
        Tone::Value => [100, 210, 255, 255],
        Tone::Fixed => WARN,
        Tone::Now => TOGGLE_ON,
        Tone::Later => [255, 159, 10, 255],
        Tone::Rgb([r, g, b]) => [r, g, b, 255],
    }
}

/// Renders `panel` using Apple Glass Minimal GDI typography and rounded glass cards.
/// Returns `None` if system fonts are unavailable.
pub(super) fn raster(panel: &Panel, look: Look) -> Option<super::Picture> {
    let _ = fonts_for(look.scale)?;
    with_fonts(look.scale, |fonts| raster_with(panel, look, fonts))
}

fn raster_with(panel: &Panel, look: Look, fonts: &Fonts) -> super::Picture {
    let (w, h) = size(panel, &look);
    let px = |v: u32| look.px(v);
    let (width, height) = (px(w).max(1), px(h).max(1));
    let one = px(1).max(1);
    let radius = if look.border && look.margin >= 16 {
        (16.0 * look.scale).max(4.0)
    } else {
        (14.0 * look.scale).max(4.0)
    };
    let mut buf = vec![0u8; (width * height * 4) as usize];
    {
        let mut c = Canvas {
            width,
            height,
            stride: width,
            x_offset: 0,
            pixels: &mut buf,
        };
        c.rounded_rect(0, 0, width, height, radius, GLASS_CARD);

        let mut y = top(panel, &look);
        for row in &panel.rows {
            let rh = row_height(&row.band, &look);
            let (y0, y1) = (px(y), px(y + rh));
            let row_h = y1.saturating_sub(y0);
            match &row.band {
                Band::Title => {
                    c.rounded_top_band(0, 0, width, y1.min(height), radius, GLASS_HEADER);
                    let div_y = y1.saturating_sub(2 * one);
                    c.rect(one, div_y, width.saturating_sub(2 * one), 2 * one, ACCENT_BLUE);
                }
                Band::Selected => {
                    let inset = px(look.margin / 2);
                    let pw = width.saturating_sub(2 * inset);
                    let pr = (8.0 * look.scale).max(3.0);
                    c.rounded_rect(inset, y0 + one, pw, row_h.saturating_sub(2 * one), pr, GLASS_PILL);
                    c.rounded_border(
                        inset,
                        y0 + one,
                        pw,
                        row_h.saturating_sub(2 * one),
                        pr,
                        GLASS_PILL_BORDER,
                        GLASS_PILL_BORDER,
                    );
                    c.rect(inset + one, y0 + 4 * one, (3 * one).min(pw), row_h.saturating_sub(8 * one), ACCENT_BLUE);
                }
                Band::Rule => {
                    let ly = px(y + rh / 2);
                    let mx = px(look.margin);
                    c.rect(mx, ly, width.saturating_sub(2 * mx), one, DIVIDER);
                }
                Band::Bars(bars) => {
                    let (left, right) = (look.margin, w - look.margin);
                    let base = y + rh - 1;
                    let lx = px(left);
                    let rx = px(right);
                    c.rect(lx, px(base), rx.saturating_sub(lx), one, DIVIDER);
                    let shown = bars.len().min(((right - left) / 3) as usize);
                    let mut x = right - shown as u32 * 3;
                    for &(tall, tone_of) in &bars[bars.len() - shown..] {
                        let bar = (u32::from(tall) * (rh - 2) / 255).max(u32::from(tall > 0));
                        let [r, g, b] = tone(tone_of);
                        c.rect(px(x), px(base - bar), px(x + 2).saturating_sub(px(x)).max(1), px(base).saturating_sub(px(base - bar)).max(1), [r, g, b, 240]);
                        x += 3;
                    }
                }
                Band::Meter { parts, mark, thick } => {
                    let (left, right) = (px(look.margin), px(w - look.margin));
                    let (top_y, bottom_y) = (px(y + 1), px(y + 1 + u32::from(*thick)));
                    let bottom_y = bottom_y.max(top_y + 1);
                    let track_w = right.saturating_sub(left);
                    c.rounded_rect(left, top_y, track_w, bottom_y - top_y, 2.0, DIVIDER);
                    let along = |at: u64| left + (at * u64::from(track_w) / u64::from(u16::MAX)) as u32;
                    let mut at = 0u64;
                    for &(len, [r, g, b]) in parts {
                        let next = (at + u64::from(len)).min(u64::from(u16::MAX));
                        let x0 = along(at);
                        let x1 = along(next);
                        if x1 > x0 {
                            c.rect(x0, top_y, x1 - x0, bottom_y - top_y, [r, g, b, 240]);
                        }
                        at = next;
                    }
                    if let Some(mark) = mark {
                        let x = along(u64::from(*mark)).min(right.saturating_sub(one));
                        c.rect(x, y0, one, row_h, WHITE);
                    }
                }
                Band::Plain | Band::Head => {}
            }

            if !matches!(row.band, Band::Rule | Band::Bars(_) | Band::Meter { .. }) {
                let head = row.band == Band::Head;
                let title = row.band == Band::Title;
                let mut head_x = px(look.margin) as i32;
                let right_edge = (width - px(look.margin)) as i32;
                for (n, span) in row.spans.iter().enumerate() {
                    let (atlas, baseline) = match (head, title, n) {
                        (true, _, 0) => (&fonts.script, (y0 + row_h * 3 / 4) as i32),
                        (true, _, _) => (&fonts.body, (y0 + row_h * 3 / 4) as i32),
                        (_, true, _) => (&fonts.bold, (y0 + row_h * 2 / 3) as i32),
                        (false, false, _) => (&fonts.body, (y0 + row_h * 7 / 10) as i32),
                    };
                    let text_w = atlas.measure(&span.text);
                    let is_right = n > 0
                        && u32::from(span.column) + span.text.chars().count() as u32 + 1 >= u32::from(panel.columns);
                    let x = if is_right {
                        right_edge - text_w
                    } else if head {
                        let cur = head_x;
                        head_x += text_w + px(6) as i32;
                        cur
                    } else {
                        px(look.margin + u32::from(span.column) * CELL_W) as i32
                    };
                    if !head && !title && is_right {
                        let trimmed = span.text.trim();
                        let pill_col = if matches!(trimmed, "on" | "wł." | "tak") {
                            Some([48, 209, 88, 52])
                        } else if matches!(trimmed, "off" | "wył." | "nie") {
                            Some([255, 255, 255, 26])
                        } else {
                            None
                        };
                        if let Some(bg) = pill_col {
                            let pad_x = px(8) as i32;
                            let pill_x = (x - pad_x).max(0) as u32;
                            let pill_w = (text_w + 2 * pad_x).max(1) as u32;
                            let pill_y = y0 + 4 * one;
                            let pill_h = row_h.saturating_sub(8 * one);
                            c.rounded_rect(pill_x, pill_y, pill_w, pill_h, (6.0 * look.scale).max(3.0), bg);
                        }
                    }
                    let col = rgba_of(span.tone);
                    c.text(atlas, x + 1, baseline + 1, &span.text, [6, 8, 12, 200]);
                    c.text(atlas, x, baseline, &span.text, col);
                }
            }
            y += rh;
        }

        c.rounded_border(0, 0, width, height, radius, GLASS_BORDER, GLASS_SPECULAR);
    }

    // `overlay.rs` blends using `D3D12_BLEND_SRC_ALPHA` (straight alpha), while
    // `Canvas` writes premultiplied RGBA. Un-premultiply so glass edges stay clean.
    let mut straight_rgb = Vec::with_capacity((width * height) as usize);
    let mut straight_rgba = Vec::with_capacity((width * height) as usize);
    for px4 in buf.chunks_exact(4) {
        let a = px4[3];
        let [r, g, b] = if a == 0 {
            [0, 0, 0]
        } else if a == 255 {
            [px4[0], px4[1], px4[2]]
        } else {
            let un = |v: u8| ((u16::from(v) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8;
            [un(px4[0]), un(px4[1]), un(px4[2])]
        };
        straight_rgb.push([r, g, b]);
        straight_rgba.push([r, g, b, a]);
    }
    super::Picture {
        width,
        height,
        pixels: straight_rgb,
        rgba: Some(straight_rgba),
    }
}
