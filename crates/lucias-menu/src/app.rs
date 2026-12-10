//! The running menu: a background thread reads keys/pads, updates the menu,
//! and repaints only when the view or scale changes.

use std::sync::atomic::{AtomicU16, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::{Duration, Instant};

use crate::actions::Player;
use crate::font::FontSource;
use crate::input::{Held, Keys, Withheld};
use crate::knobs;
use crate::model::{Input, Menu, View};
use crate::paint::{Fonts, Layers, paint};
use crate::tree::{Lucias, pages};

/// Rows shown at once.
pub const VISIBLE: usize = 10;

/// Whether the menu is on: unless `lucias_menu=0`.
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("lucias_menu").is_none_or(|v| v != "0"))
}

fn opens_at_start(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|v| v == "1")
}

static WITHHELD_KEYS: AtomicU16 = AtomicU16::new(0);
static WITHHELD_PAD: AtomicU16 = AtomicU16::new(0);
static HEIGHT: AtomicU32 = AtomicU32::new(1080);
static PAINTED: Mutex<(u64, Option<Arc<Layers>>)> = Mutex::new((0, None));

pub fn is_open() -> bool {
    knobs::work() & knobs::DRAW != 0
}

pub fn withheld_key(vk: u8) -> bool {
    let mask = WITHHELD_KEYS.load(Ordering::Relaxed);
    mask != 0 && crate::input::withheld(mask, vk)
}

pub fn withheld_pad() -> u16 {
    WITHHELD_PAD.load(Ordering::Relaxed)
}

pub struct Frame {
    pub version: u64,
    pub layers: Arc<Layers>,
    pub origin: Option<(i32, i32)>,
}

pub fn set_height(height: u32) {
    if HEIGHT.load(Ordering::Relaxed) != height {
        HEIGHT.store(height, Ordering::Relaxed);
    }
}

pub fn frame(height: u32) -> Option<Frame> {
    set_height(height);
    if !is_open() {
        return None;
    }
    let painted = PAINTED.lock().unwrap_or_else(|e| e.into_inner());
    let layers = painted.1.clone()?;
    Some(Frame {
        version: painted.0,
        layers,
        origin: None,
    })
}

pub fn scale_for(height: u32) -> f32 {
    (height.max(1) as f32 / 1080.0 * knobs::MENU_SCALE.get()).max(0.25)
}

pub fn start() {
    static STARTED: Once = Once::new();
    if !enabled() {
        return;
    }
    STARTED.call_once(|| {
        #[cfg(windows)]
        {
            let _ = std::thread::Builder::new()
                .name("lucias-menu".into())
                .spawn(run);
        }
    });
}

pub struct App {
    pub menu: Menu,
    pub backend: Lucias,
    fonts: Option<Fonts>,
    source: Box<dyn FontSource + Send>,
    last: Option<(View, f32)>,
    painted_at: Option<Instant>,
}

impl App {
    pub fn new(source: Box<dyn FontSource + Send>) -> App {
        App {
            menu: Menu::new(pages(), VISIBLE),
            backend: Lucias::new(Box::new(Player::default())),
            fonts: None,
            source,
            last: None,
            painted_at: None,
        }
    }

    pub fn handle(&mut self, input: Input) -> bool {
        self.menu.handle(input, &mut self.backend)
    }

    pub fn repaint(&mut self, scale: f32) -> Option<Layers> {
        let view = self.menu.view(&self.backend);
        if self
            .last
            .as_ref()
            .is_some_and(|(v, s)| *v == view && *s == scale)
        {
            return None;
        }
        if self.fonts.as_ref().is_none_or(|f| f.scale != scale) {
            self.fonts = Some(Fonts::new(&*self.source, scale));
        }
        let layers = paint(&view, self.fonts.as_ref()?);
        self.last = Some((view, scale));
        self.painted_at = Some(Instant::now());
        Some(layers)
    }
}

pub fn system_fonts() -> Box<dyn FontSource + Send> {
    #[cfg(windows)]
    return Box::new(crate::gdi::Gdi);
    #[cfg(not(windows))]
    Box::new(crate::font::Dots)
}

pub fn preview(inputs: &[Input], scale: f32) -> Layers {
    let mut app = App::new(system_fonts());
    app.handle(Input::Toggle);
    for &i in inputs {
        app.handle(i);
    }
    app.repaint(scale).expect("a first picture")
}

#[cfg(windows)]
fn run() {
    let mut app = App::new(system_fonts());
    if opens_at_start(std::env::var_os("lucias_menu_OPEN").as_deref()) {
        app.handle(Input::Toggle);
    }
    let mut keys = Keys::default();
    let mut withheld = Withheld::default();
    let mut pads = crate::poll::Pads::default();
    let mut version = 0u64;
    loop {
        let now = Instant::now();
        let focused = crate::poll::focused() && !knobs::keyboard_elsewhere();
        let pad = pads.buttons();
        let held = if focused {
            Held::of_keys(crate::poll::held_keys())
        } else {
            Held::default()
        };
        let held = held.union(Held::of_pad(pad));
        let mut changed = false;
        for input in keys.step(held, now) {
            changed |= app.handle(input);
        }
        let open = app.menu.is_open();
        if !open && is_open() {
            knobs::set_work(knobs::DRAW, false);
        }
        let mask = withheld.update(open, |vk| focused && crate::poll::down(vk));
        WITHHELD_KEYS.store(mask, Ordering::Relaxed);
        WITHHELD_PAD.store(
            if open { crate::input::PAD_MENU } else { 0 },
            Ordering::Relaxed,
        );
        if open {
            let stale = app
                .painted_at
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(500));
            if changed
                || stale
                || app
                    .last
                    .as_ref()
                    .is_some_and(|(_, s)| *s != scale_for(HEIGHT.load(Ordering::Relaxed)))
            {
                if let Some(layers) = app.repaint(scale_for(HEIGHT.load(Ordering::Relaxed))) {
                    version += 1;
                    *PAINTED.lock().unwrap_or_else(|e| e.into_inner()) =
                        (version, Some(Arc::new(layers)));
                } else {
                    app.painted_at = Some(Instant::now());
                }
            }
            if !is_open() {
                knobs::set_work(knobs::DRAW, true);
            }
        }
        std::thread::sleep(Duration::from_millis(if open { 8 } else { 16 }));
    }
}
