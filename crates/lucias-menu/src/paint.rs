//! Apple Glass Minimal CPU painter for the in-game trainer menu.
//!
//! Renders two layers side by side (unselected, selected) in premultiplied RGBA
//! so the GPU overlay can slide the selection pill smoothly without CPU repaints.

use crate::font::{Atlas, Face, FontSource};
use crate::model::{Right, View};

pub const LEFT: f32 = 28.0;
pub const TOP: f32 = 28.0;

const WIDTH: f32 = 400.0;
const HEADER: f32 = 54.0;
const SUBTITLE: f32 = 30.0;
const ROW: f32 = 36.0;
const FOOTER: f32 = 26.0;
const GAP: f32 = 8.0;
const PAD: f32 = 14.0;
const RADIUS: f32 = 12.0;
const HELP_RADIUS: f32 = 10.0;
const PILL_RADIUS: f32 = 8.0;
const TITLE_PX: f32 = 23.0;
const BODY_PX: f32 = 16.0;
const CAPTION_PX: f32 = 13.0;
const HELP_LINES: usize = 3;

pub type Colour = [u8; 4];

// v2.0 Ultra-Minimalist Obsidian palette (dark frosted glass + 1px hairlines + ice-blue/emerald).
pub const GLASS_CARD: Colour = [13, 14, 18, 224];
pub const GLASS_HEADER: Colour = [18, 20, 26, 236];
pub const GLASS_PILL: Colour = [255, 255, 255, 22];
pub const GLASS_PILL_BORDER: Colour = [255, 255, 255, 56];
pub const GLASS_BORDER: Colour = [255, 255, 255, 24];
pub const GLASS_SPECULAR: Colour = [255, 255, 255, 42];
pub const DIVIDER: Colour = [255, 255, 255, 20];
pub const ACCENT_BLUE: Colour = [147, 197, 253, 255];
pub const TOGGLE_ON: Colour = [52, 211, 153, 255];
pub const TOGGLE_OFF: Colour = [255, 255, 255, 36];
pub const WHITE: Colour = [244, 244, 245, 255];
pub const TEXT_SECONDARY: Colour = [212, 216, 224, 255];
pub const TEXT_MUTED: Colour = [139, 144, 158, 255];
pub const WARN: Colour = [251, 191, 36, 255];

pub struct Fonts {
    pub script: Atlas,
    pub body: Atlas,
    pub bold: Atlas,
    pub scale: f32,
}

impl Fonts {
    pub fn new(source: &dyn FontSource, scale: f32) -> Fonts {
        let px = |base: f32| (base * scale).round().max(6.0) as u32;
        Fonts {
            script: source.atlas(Face::Bold, px(TITLE_PX)),
            body: source.atlas(Face::Body, px(BODY_PX)),
            bold: source.atlas(Face::Bold, px(CAPTION_PX)),
            scale,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Layers {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub rows_top: u32,
    pub row_height: u32,
    pub rows: usize,
    pub highlight: usize,
    pub page: usize,
    pub scroll: usize,
    pub depth: usize,
    pub scale: f32,
}

impl Layers {
    pub fn band_top(&self) -> u32 {
        self.rows_top + self.highlight as u32 * self.row_height
    }
}

#[derive(Clone, Copy)]
struct Metrics {
    width: u32,
    header: u32,
    subtitle: u32,
    row: u32,
    footer: u32,
    gap: u32,
    pad: i32,
    radius: f32,
    help_radius: f32,
    pill_radius: f32,
    scale: f32,
}

impl Metrics {
    fn at(scale: f32) -> Metrics {
        let px = |base: f32| (base * scale).round().max(1.0) as u32;
        Metrics {
            width: px(WIDTH),
            header: px(HEADER),
            subtitle: px(SUBTITLE),
            row: px(ROW),
            footer: px(FOOTER),
            gap: px(GAP),
            pad: px(PAD) as i32,
            radius: (RADIUS * scale).max(4.0),
            help_radius: (HELP_RADIUS * scale).max(3.0),
            pill_radius: (PILL_RADIUS * scale).max(3.0),
            scale,
        }
    }
}

pub fn paint(view: &View, fonts: &Fonts) -> Layers {
    let m = Metrics::at(fonts.scale);
    let shown = view.rows.len();
    let rows_top = m.header + m.subtitle;
    let rows_h = shown as u32 * m.row;
    let card_h = rows_top + rows_h + m.footer;

    let help_lines = if view.footer.is_empty() {
        Vec::new()
    } else {
        wrap(&fonts.bold, &view.footer, m.width as i32 - 2 * m.pad, HELP_LINES)
    };
    let line_step = fonts.bold.height().max(1) as u32 + (4.0 * m.scale).round() as u32;
    let help_h = if help_lines.is_empty() {
        0
    } else {
        m.gap + help_lines.len() as u32 * line_step + m.pad as u32
    };
    let height = card_h + help_h;
    let mut pixels = vec![0u8; 2 * m.width as usize * height as usize * 4];

    for layer in 0..2 {
        let mut c = Canvas {
            width: m.width,
            height,
            stride: 2 * m.width,
            x_offset: layer as u32 * m.width,
            pixels: &mut pixels,
        };
        // Main frosted glass card.
        c.rounded_rect(0, 0, m.width, card_h, m.radius, GLASS_CARD);
        c.rounded_top_band(0, 0, m.width, m.header, m.radius, GLASS_HEADER);
        c.rounded_border(0, 0, m.width, card_h, m.radius, GLASS_BORDER, GLASS_SPECULAR);

        // Header: clean title + subtle badge.
        let title_base = ((m.header as i32 - fonts.script.height()) / 2 + fonts.script.ascent).max(2);
        c.text(&fonts.script, m.pad, title_base, "LUCIAS", WHITE);
        let badge = "MOD MENU";
        let bw = fonts.bold.measure(badge);
        let badge_base = ((m.header as i32 - fonts.bold.height()) / 2 + fonts.bold.ascent).max(2);
        c.text(&fonts.bold, m.width as i32 - m.pad - bw, badge_base, badge, ACCENT_BLUE);

        // Hairline divider below header.
        c.rect(m.pad as u32, m.header - 1, m.width - 2 * m.pad as u32, 1, DIVIDER);

        // Subtitle breadcrumb & item counter.
        let sub_base = m.header as i32 + (m.subtitle as i32 - fonts.bold.height()) / 2 + fonts.bold.ascent;
        let caption = view.caption.to_uppercase();
        c.text(&fonts.bold, m.pad, sub_base, &caption, TEXT_SECONDARY);
        if !view.counter.is_empty() {
            let cw = fonts.bold.measure(&view.counter);
            c.text(&fonts.bold, m.width as i32 - m.pad - cw, sub_base, &view.counter, TEXT_MUTED);
        }
        c.rect(m.pad as u32, rows_top - 1, m.width - 2 * m.pad as u32, 1, DIVIDER);

        // Rows.
        let selected_layer = layer == 1;
        for (i, row) in view.rows.iter().enumerate() {
            let ry = rows_top + i as u32 * m.row;
            if selected_layer {
                let inset_x = (8.0 * m.scale).round() as u32;
                let inset_y = (3.0 * m.scale).round() as u32;
                let pw = m.width - 2 * inset_x;
                let ph = m.row - 2 * inset_y;
                c.rounded_rect(inset_x, ry + inset_y, pw, ph, m.pill_radius, GLASS_PILL);
                c.rounded_border(inset_x, ry + inset_y, pw, ph, m.pill_radius, GLASS_PILL_BORDER, GLASS_SPECULAR);
                let bar_w = (3.0 * m.scale).round().max(2.0) as u32;
                let bar_h = (ph as f32 * 0.56).round() as u32;
                c.rounded_rect(
                    inset_x + (5.0 * m.scale).round() as u32,
                    ry + inset_y + (ph - bar_h) / 2,
                    bar_w,
                    bar_h,
                    1.5,
                    ACCENT_BLUE,
                );
            }
            let text_col = if !row.enabled {
                TEXT_MUTED
            } else if selected_layer {
                [255, 255, 255, 255]
            } else {
                WHITE
            };
            let ty = ry as i32 + (m.row as i32 - fonts.body.height()) / 2 + fonts.body.ascent;
            let tx = m.pad + if selected_layer { (6.0 * m.scale).round() as i32 } else { 0 };
            c.text(&fonts.body, tx, ty, &row.label, text_col);

            match &row.right {
                Right::Nothing => {}
                Right::Submenu => {
                    let rw = fonts.bold.measure(">");
                    let r_y = ry as i32 + (m.row as i32 - fonts.bold.height()) / 2 + fonts.bold.ascent;
                    c.text(&fonts.bold, m.width as i32 - m.pad - rw, r_y, ">", TEXT_SECONDARY);
                }
                Right::Toggle(on) => {
                    let tw = (36.0 * m.scale).round().max(16.0) as u32;
                    let th = (20.0 * m.scale).round().max(10.0) as u32;
                    let tx = m.width - m.pad as u32 - tw;
                    let ty_box = ry + (m.row - th) / 2;
                    let track = if !row.enabled {
                        [255, 255, 255, 22]
                    } else if *on {
                        TOGGLE_ON
                    } else {
                        TOGGLE_OFF
                    };
                    c.rounded_rect(tx, ty_box, tw, th, th as f32 / 2.0, track);
                    let knob = th.saturating_sub((4.0 * m.scale).round().max(2.0) as u32);
                    let pad_k = (th - knob) / 2;
                    let kx = if *on { tx + tw - knob - pad_k } else { tx + pad_k };
                    let knob_col = if row.enabled { [255, 255, 255, 255] } else { [180, 184, 192, 200] };
                    c.rounded_rect(kx, ty_box + pad_k, knob, knob, knob as f32 / 2.0, knob_col);
                }
                Right::Value(val) => {
                    let s = if selected_layer {
                        format!("<  {val}  >")
                    } else {
                        val.clone()
                    };
                    let vw = fonts.body.measure(&s);
                    let vc = if !row.enabled {
                        TEXT_MUTED
                    } else if selected_layer {
                        ACCENT_BLUE
                    } else {
                        TEXT_SECONDARY
                    };
                    c.text(&fonts.body, m.width as i32 - m.pad - vw, ty, &s, vc);
                }
            }
        }

        // Footer bar: scroll hint + controls.
        let fy = rows_top + rows_h;
        c.rect(m.pad as u32, fy, m.width - 2 * m.pad as u32, 1, DIVIDER);
        let hint = if view.more_above && view.more_below {
            "^ v  Scroll   |   Enter Select   |   Back Close"
        } else if view.more_above {
            "^  More above   |   Enter Select"
        } else if view.more_below {
            "v  More below   |   Enter Select"
        } else {
            "F4 Close   |   Enter Select   |   < > Adjust"
        };
        let hw = fonts.bold.measure(hint);
        let hy = fy as i32 + (m.footer as i32 - fonts.bold.height()) / 2 + fonts.bold.ascent;
        c.text(&fonts.bold, (m.width as i32 - hw) / 2, hy, hint, TEXT_MUTED);

        // Help / feedback pill card below main card.
        if !help_lines.is_empty() {
            let top = card_h + m.gap;
            let hh = height - top;
            c.rounded_rect(0, top, m.width, hh, m.help_radius, GLASS_CARD);
            c.rounded_border(0, top, m.width, hh, m.help_radius, GLASS_BORDER, GLASS_SPECULAR);
            let mut ly = top as i32 + m.pad / 2 + fonts.bold.ascent;
            let col = if view.footer_warns { WARN } else { TEXT_SECONDARY };
            for line in &help_lines {
                c.text(&fonts.bold, m.pad, ly, line, col);
                ly += line_step as i32;
            }
        }
    }

    Layers {
        width: m.width,
        height,
        pixels,
        rows_top,
        row_height: m.row,
        rows: shown,
        highlight: view.highlight,
        page: view.page,
        scroll: view.scroll,
        depth: view.depth,
        scale: fonts.scale,
    }
}

pub struct Canvas<'a> {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub x_offset: u32,
    pub pixels: &'a mut [u8],
}

impl Canvas<'_> {
    pub fn blend_px(&mut self, x: u32, y: u32, col: Colour, cov: f32) {
        if x >= self.width || y >= self.height || cov <= 0.0 {
            return;
        }
        let a = (col[3] as f32 / 255.0) * cov.clamp(0.0, 1.0);
        if a <= 0.0 {
            return;
        }
        let sr = (col[0] as f32 / 255.0) * a;
        let sg = (col[1] as f32 / 255.0) * a;
        let sb = (col[2] as f32 / 255.0) * a;
        let idx = ((y * self.stride + self.x_offset + x) * 4) as usize;
        let dr = self.pixels[idx] as f32 / 255.0;
        let dg = self.pixels[idx + 1] as f32 / 255.0;
        let db = self.pixels[idx + 2] as f32 / 255.0;
        let da = self.pixels[idx + 3] as f32 / 255.0;
        let inv = 1.0 - a;
        self.pixels[idx] = ((sr + dr * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
        self.pixels[idx + 1] = ((sg + dg * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
        self.pixels[idx + 2] = ((sb + db * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
        self.pixels[idx + 3] = ((a + da * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
    }

    pub fn rect(&mut self, x: u32, y: u32, w: u32, h: u32, col: Colour) {
        for py in y..y.saturating_add(h).min(self.height) {
            for px in x..x.saturating_add(w).min(self.width) {
                self.blend_px(px, py, col, 1.0);
            }
        }
    }

    pub fn rounded_rect(&mut self, x: u32, y: u32, w: u32, h: u32, r: f32, col: Colour) {
        if w == 0 || h == 0 {
            return;
        }
        let r = r.min(w as f32 * 0.5).min(h as f32 * 0.5);
        for py in 0..h {
            for px in 0..w {
                let cov = corner_cov(px as f32 + 0.5, py as f32 + 0.5, w as f32, h as f32, r);
                if cov > 0.0 {
                    self.blend_px(x + px, y + py, col, cov);
                }
            }
        }
    }

    pub fn rounded_top_band(&mut self, x: u32, y: u32, w: u32, h: u32, r: f32, col: Colour) {
        if w == 0 || h == 0 {
            return;
        }
        let r = r.min(w as f32 * 0.5).min(h as f32);
        for py in 0..h {
            for px in 0..w {
                let fy = py as f32 + 0.5;
                let cov = if fy < r {
                    corner_cov(px as f32 + 0.5, fy, w as f32, h as f32 * 2.0, r)
                } else {
                    1.0
                };
                if cov > 0.0 {
                    self.blend_px(x + px, y + py, col, cov);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn rounded_border(&mut self, x: u32, y: u32, w: u32, h: u32, r: f32, col: Colour, top_col: Colour) {
        if w < 2 || h < 2 {
            return;
        }
        let r = r.min(w as f32 * 0.5).min(h as f32 * 0.5);
        for py in 0..h {
            for px in 0..w {
                let fx = px as f32 + 0.5;
                let fy = py as f32 + 0.5;
                let outer = corner_cov(fx, fy, w as f32, h as f32, r);
                let inner = if px >= 1 && px + 1 < w && py >= 1 && py + 1 < h {
                    corner_cov(fx - 1.0, fy - 1.0, (w - 2) as f32, (h - 2) as f32, (r - 1.0).max(0.0))
                } else {
                    0.0
                };
                let ring = (outer - inner).max(0.0);
                if ring > 0.0 {
                    let c = if py <= 1 { top_col } else { col };
                    self.blend_px(x + px, y + py, c, ring);
                }
            }
        }
    }

    pub fn text(&mut self, atlas: &Atlas, x: i32, y_baseline: i32, s: &str, col: Colour) {
        let mut cx = x;
        for ch in s.chars() {
            let Some(g) = atlas.glyph(ch) else {
                continue;
            };
            for gy in 0..g.height {
                for gx in 0..g.width {
                    let alpha = g.alpha[(gy * g.width + gx) as usize];
                    if alpha == 0 {
                        continue;
                    }
                    let px = cx + g.left + gx as i32;
                    let py = y_baseline - g.top + gy as i32;
                    if px >= 0 && py >= 0 {
                        self.blend_px(px as u32, py as u32, col, alpha as f32 / 255.0);
                    }
                }
            }
            cx += g.advance;
        }
    }
}

fn corner_cov(x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    if r <= 0.0 {
        return 1.0;
    }
    let dx = (r - x).max(x - (w - r)).max(0.0);
    let dy = (r - y).max(y - (h - r)).max(0.0);
    if dx == 0.0 || dy == 0.0 {
        return 1.0;
    }
    let dist = (dx * dx + dy * dy).sqrt();
    (r + 0.5 - dist).clamp(0.0, 1.0)
}

fn wrap(atlas: &Atlas, text: &str, max_w: i32, max_lines: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let cand = if cur.is_empty() {
            word.to_string()
        } else {
            format!("{cur} {word}")
        };
        if atlas.measure(&cand) <= max_w || cur.is_empty() {
            cur = cand;
        } else {
            lines.push(cur);
            cur = word.to_string();
            if lines.len() >= max_lines {
                return lines;
            }
        }
    }
    if !cur.is_empty() && lines.len() < max_lines {
        lines.push(cur);
    }
    lines
}
