//! The card's memory as one budget for the whole layer: what the system
//! allows, what the layer aims to stay under, and what each pool may be
//! asked to give up for it.
//!
//! The system accounts a budget of the card's own memory to the process and
//! does not refuse what goes past it: it moves the excess to the PC's
//! memory, the card then reads it from there, and frames take seconds until
//! the device is removed (two release runs on a card with a budget of
//! 7.1 GB, as a Series S: 11.8 and 13.6 GB in use at the removal). Nothing
//! of the title's sizes itself by the host's card (its budgets are constants
//! by console), so the bound is the layer's to keep. `crate::hostmem` is
//! the account of what each pool holds; this module is what is done with it.
//!
//! **The figures.** The system's budget and use ([`figures`]) are asked once
//! a frame and held: every reader in a frame goes by the same figures, and
//! a copy made on a title thread costs no call into the system. The launch
//! may name a lower budget (`lucias run --card-budget`, [`ask`]): for a
//! card other programs share, and for a run on a large card that is to
//! behave as a small one.
//!
//! **The target** is the budget less a margin ([`Figures::target`]): the
//! system's budget moves by hundreds of MB while a title runs, and what no
//! pool names (the runtime's and the driver's own) grows with it. The layer
//! aims to keep the use at or under the target.
//!
//! **The classes.** A pool is of one class ([`Class`]), which says what is
//! done with it when the use nears the target, in this order:
//! - a cache is dropped (the kept mip textures, `crate::mips` `Store::trim`;
//!   free space of the layer's heaps);
//! - what can be placed in the PC's memory instead is placed there
//!   ([`may_place`], asked when a copy is made);
//! - the title's own demand is left to the title, which bounds it by its
//!   stream budget: that budget stepped down while the world ran had the
//!   title retry refused loads tens of thousands of times a frame and shed
//!   slowly, so nothing here moves it; the player can ask for coarser
//!   streamed textures (the texture detail, [`ask_texture_drop`]), which the
//!   title then streams by its own level choice;
//! - the rest is required and is never refused.
//!
//! What was given up is counted in every build and said with the account's
//! line ([`line`]).

use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::hostmem::Pool;

/// What may be done with a pool's memory when the use nears the target
/// (module comment), in the order it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum Class {
    /// Held to save work, made again from what the title or the layer still
    /// has: dropped first.
    Cache = 0,
    /// On the card for speed, with a variant in the PC's memory.
    Placeable,
    /// What the title streams, bounded by its own stream budget.
    TitleDemand,
    /// What the title's frame cannot do without.
    Required,
}

/// Every class, in [`Class`]'s order, with its name in the line.
pub(crate) const CLASSES: [(Class, &str); 4] = [
    (Class::Cache, "cache"),
    (Class::Placeable, "placeable"),
    (Class::TitleDemand, "the title's streaming"),
    (Class::Required, "required"),
];

/// The class of `pool`'s memory on the card. The streamed textures are two
/// classes in one pool: the kept ones are a cache, counted apart by the
/// caller (`crate::mips::kept_bytes`).
pub(crate) fn class(pool: Pool) -> Class {
    match pool {
        Pool::Streamed | Pool::Geometry => Class::TitleDemand,
        Pool::Copies | Pool::Bind => Class::Placeable,
        Pool::Textures
        | Pool::FedHeap
        | Pool::RayTracing
        | Pool::FrameGen
        | Pool::Sharpen
        | Pool::Upload
        | Pool::ReadBack
        | Pool::Diagnostics
        | Pool::AliasPool => Class::Required,
    }
}

/// The budget the launch asked for, in bytes; 0: the system's.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// The launch names a budget of the card's memory (`lucias run
/// --card-budget`), in bytes: it takes the place of the system's where it
/// is lower. Call before the title runs.
pub fn ask(budget: Option<u64>) {
    ASKED.store(budget.unwrap_or(0), Relaxed);
    if let Some(b) = budget {
        tracing::info!("card memory: budget {} MB (--card-budget); the lower of it and the system's holds", b >> 20);
    }
}

/// The card's memory as the layer goes by it, in bytes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Figures {
    /// The budget: the system's, or the launch's where that is lower.
    pub(crate) budget: u64,
    /// The system's own budget.
    pub(crate) system: u64,
    /// The card's own memory in use, by the system's count.
    pub(crate) used: u64,
}

impl Figures {
    /// What the layer aims to stay under: the budget less a twelfth of
    /// it (~91.7%), at least [`MARGIN_LEAST`], strictly below [`EMERGENCY_BUDGET_PCT`].
    pub(crate) fn target(&self) -> u64 {
        self.budget.saturating_sub((self.budget / 12).max(MARGIN_LEAST))
    }

    /// The free space the streamed textures' heaps are held at while the
    /// use is near the target (`crate::mips` `Store::trim`): what the
    /// textures of the next frames take with no heap made. A sixteenth of
    /// the budget, between [`RESERVE_LEAST`] and [`RESERVE_MOST`].
    pub(crate) fn reserve(&self) -> u64 {
        (self.budget / 16).clamp(RESERVE_LEAST, RESERVE_MOST)
    }
}

/// The least margin between the budget and the target.
const MARGIN_LEAST: u64 = 256 << 20;
/// The bounds of [`Figures::reserve`].
const RESERVE_LEAST: u64 = 256 << 20;
const RESERVE_MOST: u64 = 1 << 30;

/// How long figures are held when no frame begins (a load).
const HELD: Duration = Duration::from_millis(50);

/// The last look at the system: the frame and the time of it, what it
/// gave, and the bytes of the streamed textures' heaps then.
struct Look {
    frame: u64,
    at: Option<Instant>,
    figures: Option<Figures>,
    heaps: u64,
    governor: DynamicGovernor,
}

static LOOK: Mutex<Look> = Mutex::new(Look {
    frame: 0,
    at: None,
    figures: None,
    heaps: 0,
    governor: DynamicGovernor::new(),
});

/// The figures of this frame and the streamed textures' heaps' bytes at the
/// look that gave them; the system is asked at the first call of a frame
/// (and after [`HELD`] where none begins). `None`: the system reports none,
/// or no host is made yet (the frame line's telemetry asks too, and must
/// not make one).
fn look() -> (Option<Figures>, u64) {
    // Before the look is kept: a later caller with a host gets its own.
    let Some(host) = crate::host::host_if_initialized() else {
        return (None, 0);
    };
    let frame = crate::frame::current();
    let mut l = LOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if l.at.is_some_and(|at| l.frame == frame && at.elapsed() < HELD) {
        return (l.figures, l.heaps);
    }
    let asked = ASKED.load(Relaxed);
    l.figures = host.video_memory().map(|[system, used, ..]| Figures {
        budget: effective_budget(system, asked),
        system,
        used,
    });
    l.heaps = crate::texheap::bytes().map_or(0, |[heaps, _]| heaps);
    PLACED_SINCE.store(0, Relaxed);
    let now = Instant::now();
    (l.frame, l.at) = (frame, Some(now));
    add(LOOKS, 1);
    if l.figures.is_some_and(|f| f.used > f.target()) {
        add(LOOKS_OVER, 1);
    }
    let figures = l.figures;
    let heaps = l.heaps;
    let gov_change = if dynamic_vram_enabled() && TEXTURE_DROP_PLACED.load(Relaxed) {
        l.governor.step(figures, now)
    } else {
        None
    };
    drop(l);
    crate::texheap::keep_spares(spare_blocks(figures));
    crate::texheap::release_aged_spares();
    if let Some((old, new, reason)) = gov_change {
        AUTO_TEXTURE_DROP.store(u64::from(new), Relaxed);
        tracing::info!(
            old_drop = old,
            new_drop = new,
            used_mb = figures.map_or(0, |f| f.used >> 20),
            target_mb = figures.map_or(0, |f| f.target() >> 20),
            budget_mb = figures.map_or(0, |f| f.budget >> 20),
            "card memory: dynamic VRAM texture drop {old} -> {new} ({reason})"
        );
    }
    (figures, heaps)
}

/// Empty heaps each of the streamed textures' pools keeps while the use is
/// at or under the target: 64 of them (4 GiB) on roomy cards, capped to 4
/// (256 MiB) on `<10 GiB` cards so transient dips below target do not
/// accumulate GiBs of empty heaps behind the 10 s spare grace period.
pub(crate) const SPARES_ROOM: usize = 64;
const SPARES_ROOM_SMALL: usize = 4;
/// The same while the use is over the target, or the system reports no
/// figures.
pub(crate) const SPARES_TIGHT: usize = 2;

/// How many empty heaps each of the streamed textures' pools keeps, by the
/// card's memory: [`SPARES_ROOM`] with the use at or under the target (the
/// kept heaps are in the use, so they go as soon as it passes), else
/// [`SPARES_TIGHT`]. Said to the allocator at each look (`crate::texheap`
/// `keep_spares`), the one place the layer reads the use against the
/// target once a frame.
/// Percentage of the DXGI local VRAM budget at which emergency shedding kicks
/// in (`spare_blocks -> 0` and `DynamicGovernor` emergency level `3`).
/// Set to 94% (~425 MB below 100% on an 8 GB GPU, strictly above `target()`'s
/// ~91.7%) so textures shed *before* Windows WDDM evicts hot GPU buffers across
/// PCIe (which otherwise leaves the process stuck at 2-3 FPS until restart).
const EMERGENCY_BUDGET_PCT: u64 = 94;

#[inline]
pub(crate) fn at_emergency_budget(f: Figures) -> bool {
    f.budget > 0 && f.used.saturating_mul(100) >= f.budget.saturating_mul(EMERGENCY_BUDGET_PCT)
}

pub(crate) fn spare_blocks(figures: Option<Figures>) -> usize {
    match figures {
        Some(f) if at_emergency_budget(f) => 0,
        Some(f) if f.used <= f.target() => {
            if f.budget < 10 << 30 { SPARES_ROOM_SMALL } else { SPARES_ROOM }
        }
        _ => SPARES_TIGHT,
    }
}

/// The effective local-memory budget for a one-time policy decision. Unlike
/// [`figures`], this does not take the frame look lock or reset
/// `PLACED_SINCE`, so asking for a residency default cannot disturb the
/// per-frame placement accounting. The launch's `--card-budget` cap applies.
pub(crate) fn residency_budget() -> Option<u64> {
    let host = crate::host::host_if_initialized()?;
    let [system, ..] = host.video_memory()?;
    Some(effective_budget(system, ASKED.load(Relaxed)))
}

fn effective_budget(system: u64, asked: u64) -> u64 {
    if asked == 0 { system } else { system.min(asked) }
}

/// The card's memory as the layer goes by it this frame; `None`: the
/// system reports no figures.
pub(crate) fn figures() -> Option<Figures> {
    look().0
}

/// True when the card's DXGI local VRAM budget is tight (<= 10 GiB, e.g. 8 GB GPUs).
pub(crate) fn tight_budget() -> bool {
    figures().is_some_and(|f| f.budget > 0 && f.budget <= (10 << 30))
}

/// `LUCIAS_VRAM_GUARD` (default ON for <= 10 GiB VRAM budgets, opt-in `=1`
/// above that; `0`/`off`/`false`/`no` disables): proactively drops kept mip
/// caches at 88% of the DXGI budget, preventing silent spill into shared system
/// RAM and DLSS-G VRAM exhaustion on 8 GB GPUs.
pub(crate) fn vram_guard() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if let Some(&on) = ON.get() {
        return on;
    }
    let env = std::env::var("LUCIAS_VRAM_GUARD").ok();
    let explicit = env.as_deref().map(|v| v.trim().to_ascii_lowercase());
    if let Some(ref val) = explicit {
        let on = matches!(val.as_str(), "1" | "on" | "true" | "yes");
        return *ON.get_or_init(|| {
            if on {
                tracing::info!("card memory: VRAM guard active at 88% budget (LUCIAS_VRAM_GUARD)");
            }
            on
        });
    }
    if figures().is_none() {
        return false;
    }
    let on = tight_budget();
    *ON.get_or_init(|| {
        if on {
            tracing::info!("card memory: VRAM guard enabled automatically at 88% budget for <= 10 GiB GPU (LUCIAS_VRAM_GUARD=0 disables)");
        }
        on
    })
}

/// True when [`vram_guard`] is active and local VRAM usage is at or above 88% of the budget.
pub(crate) fn vram_pressure(f: Figures) -> bool {
    vram_guard() && f.budget > 0 && f.used.saturating_mul(100) >= f.budget.saturating_mul(88)
}

/// The texture detail the player asked for (`lucias_game` `settings.rs`
/// `Target::TextureDetail`): how many levels below the title's choice every
/// streamed texture is asked for, 0 to 2. The title's own band choice is
/// replaced whole by one that takes this many bands off its answer
/// (`apps/lucias` `hooks.rs` `stream_band`); the title then drops the
/// levels through its own jobs and sets its own views. Textures loaded
/// whole with their resource have no bands and keep every level.
static USER_TEXTURE_DROP: AtomicU64 = AtomicU64::new(0);
/// Dynamic texture-detail drop managed by [`DynamicGovernor`] (`0..=2`).
static AUTO_TEXTURE_DROP: AtomicU64 = AtomicU64::new(0);

/// Whether the title's band choice is the layer's (`stream_band` placed).
static TEXTURE_DROP_PLACED: AtomicBool = AtomicBool::new(false);

static DYNAMIC_VRAM_ON: OnceLock<bool> = OnceLock::new();

const HARD_OVER_BUDGET_HOLD: Duration = Duration::from_secs(2);
const HARD_OVER_BUDGET_COOLDOWN: Duration = Duration::from_secs(4);
const SOFT_OVER_TARGET_HOLD: Duration = Duration::from_secs(5);
const SOFT_OVER_TARGET_COOLDOWN: Duration = Duration::from_secs(6);
const RECOVERY_HOLD: Duration = Duration::from_secs(15);
const RECOVERY_COOLDOWN: Duration = Duration::from_secs(10);
const RECOVERY_MARGIN_MIN: u64 = 512 << 20;
const RECOVERY_MARGIN_MAX: u64 = 1024 << 20;

/// Pure hysteresis state machine driving [`AUTO_TEXTURE_DROP`] from live DXGI
/// VRAM pressure without stepping the title's stream pool budget mid-world.
#[derive(Debug, Clone, Copy)]
struct DynamicGovernor {
    level: u32,
    over_budget_since: Option<Instant>,
    over_target_since: Option<Instant>,
    under_recovery_since: Option<Instant>,
    last_change: Option<Instant>,
}

impl DynamicGovernor {
    const fn new() -> Self {
        Self {
            level: 0,
            over_budget_since: None,
            over_target_since: None,
            under_recovery_since: None,
            last_change: None,
        }
    }

    fn reset_sustained(&mut self) {
        self.over_budget_since = None;
        self.over_target_since = None;
        self.under_recovery_since = None;
    }

    fn cooldown_elapsed(&self, now: Instant, cooldown: Duration) -> bool {
        self.last_change
            .is_none_or(|last| now.saturating_duration_since(last) >= cooldown)
    }

    fn step(
        &mut self,
        figures: Option<Figures>,
        now: Instant,
    ) -> Option<(u32, u32, &'static str)> {
        let Some(f) = figures.filter(|f| f.budget > 0) else {
            self.reset_sustained();
            return None;
        };

        let target = f.target();
        if at_emergency_budget(f) {
            self.under_recovery_since = None;
            self.over_target_since.get_or_insert(now);
            let since = *self.over_budget_since.get_or_insert(now);
            // At >=92% of DXGI budget (before WDDM evicts hot buffers over PCIe):
            // allow stepping up to emergency level 3 (coarsest valid band of the
            // 4 mip bands) so even a player on TD=2 sheds ~500-800 MB smoothly.
            if self.level < MOST_EMERGENCY_DROP
                && now.saturating_duration_since(since) >= HARD_OVER_BUDGET_HOLD
                && self.cooldown_elapsed(now, HARD_OVER_BUDGET_COOLDOWN)
            {
                let old = self.level;
                self.level += 1;
                self.reset_sustained();
                self.last_change = Some(now);
                return Some((old, self.level, "near/over DXGI budget (>=92%)"));
            }
            return None;
        }

        if f.used > target {
            self.over_budget_since = None;
            self.under_recovery_since = None;
            let since = *self.over_target_since.get_or_insert(now);
            if self.level < MOST_TEXTURE_DROP
                && now.saturating_duration_since(since) >= SOFT_OVER_TARGET_HOLD
                && self.cooldown_elapsed(now, SOFT_OVER_TARGET_COOLDOWN)
            {
                let old = self.level;
                self.level += 1;
                self.reset_sustained();
                self.last_change = Some(now);
                return Some((old, self.level, "sustained over VRAM target"));
            }
            return None;
        }

        self.over_budget_since = None;
        self.over_target_since = None;
        let recovery_margin = (f.budget / 6).clamp(RECOVERY_MARGIN_MIN, RECOVERY_MARGIN_MAX);
        if f.used.saturating_add(recovery_margin) <= f.budget {
            if self.level > 0 {
                let since = *self.under_recovery_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= RECOVERY_HOLD
                    && self.cooldown_elapsed(now, RECOVERY_COOLDOWN)
                {
                    let old = self.level;
                    self.level -= 1;
                    self.under_recovery_since = None;
                    self.last_change = Some(now);
                    return Some((old, self.level, "VRAM headroom recovered"));
                }
            } else {
                self.under_recovery_since = None;
            }
        } else {
            self.under_recovery_since = None;
        }
        None
    }
}

/// Whether the dynamic DXGI VRAM pressure governor (`LUCIAS_DYNAMIC_VRAM`) is enabled.
/// Enabled by default when unset; `0` / `false` / `off` / `no` disables it.
pub fn dynamic_vram_enabled() -> bool {
    *DYNAMIC_VRAM_ON.get_or_init(|| {
        match std::env::var("LUCIAS_DYNAMIC_VRAM").ok().as_deref().map(str::trim) {
            Some(s) if s.eq_ignore_ascii_case("0")
                || s.eq_ignore_ascii_case("false")
                || s.eq_ignore_ascii_case("off")
                || s.eq_ignore_ascii_case("no") => false,
            _ => true,
        }
    })
}

/// The player's texture detail: `levels` below the title's choice.
pub fn ask_texture_drop(levels: u32) {
    let levels = levels.min(MOST_TEXTURE_DROP);
    if USER_TEXTURE_DROP.swap(u64::from(levels), Relaxed) != u64::from(levels) {
        tracing::info!("card memory: streamed textures {levels} levels below the title's choice");
    }
}

/// The most levels [`ask_texture_drop`] takes for normal user selection (`0..=2`).
const MOST_TEXTURE_DROP: u32 = 2;
/// Emergency drop level (`3`, the coarsest of the title's 4 mip bands `0..=3`)
/// used only by [`DynamicGovernor`] when local VRAM exceeds the DXGI budget.
const MOST_EMERGENCY_DROP: u32 = 3;

fn combine_texture_drop(user: u64, auto: u64) -> u32 {
    user.max(auto).min(u64::from(MOST_EMERGENCY_DROP)) as u32
}

/// The levels below the title's choice; read at every band the title
/// chooses (`max(user, auto)` clamped to `0..=3`, with `3` only reachable via
/// [`DynamicGovernor`] when over DXGI VRAM budget).
pub fn texture_drop() -> u32 {
    combine_texture_drop(
        USER_TEXTURE_DROP.load(Relaxed),
        AUTO_TEXTURE_DROP.load(Relaxed),
    )
}

/// Dynamic texture-detail drop currently requested by the VRAM pressure governor (`0..=3`).
pub fn auto_texture_drop() -> u32 {
    AUTO_TEXTURE_DROP
        .load(Relaxed)
        .min(u64::from(MOST_EMERGENCY_DROP)) as u32
}

/// The title's band choice is the layer's: [`ask_texture_drop`] reaches it.
pub fn texture_drop_placed() {
    TEXTURE_DROP_PLACED.store(true, Relaxed);
}

/// The texture detail's line for the menu: empty when it takes effect.
pub fn texture_drop_status() -> String {
    if TEXTURE_DROP_PLACED.load(Relaxed) {
        String::new()
    } else {
        lucias_core::i18n::text("status.texture_drop_inactive").to_owned()
    }
}

/// Whether the streamed textures' heaps may grow by `bytes`: the use, with
/// what those heaps grew by since the frame's look, stays at or under the
/// target. With no figures, they may.
pub(crate) fn may_grow(bytes: u64) -> bool {
    let (Some(f), at_look) = look() else { return true };
    let grown = crate::texheap::bytes().map_or(0, |[heaps, _]| heaps.saturating_sub(at_look));
    f.used + grown + bytes <= f.target()
}

/// `LUCIAS_PLACE_PCT=<50..92>` (opt-in, default `80`, read once): percentage of
/// the card's DXGI budget up to which [`may_place`] keeps shadow/bind copies
/// on the GPU card instead of spilling them into shared PC RAM (PCIe bus).
fn place_pct() -> u64 {
    static PCT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *PCT.get_or_init(|| {
        let pct = std::env::var("LUCIAS_PLACE_PCT")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map_or(80, |p| p.clamp(50, 92));
        if pct != 80 {
            tracing::info!(pct, "card memory: placeable copies ceiling set to {pct}% of budget (LUCIAS_PLACE_PCT)");
        }
        pct
    })
}

/// Whether a copy of title memory of `bytes` may be made in the card's
/// memory instead of the PC's (`crate::shadow`): with it the use stays
/// under [`place_pct`]% of the budget (default 80%). Copies are made as
/// the world loads, before its textures and targets are on the card: the
/// remainder is theirs. With no figures, it may. What was allowed since
/// the frame's look is counted with the use: a load makes many copies
/// between two looks.
pub(crate) fn may_place(bytes: u64) -> bool {
    let Some(f) = figures() else { return true };
    let ceiling = f.budget / 100 * place_pct();
    let may = f.used + PLACED_SINCE.load(Relaxed) + bytes <= ceiling;
    if may {
        PLACED_SINCE.fetch_add(bytes, Relaxed);
    }
    may
}

/// Read-only headroom check against the 80% card budget without mutating `PLACED_SINCE`.
#[allow(dead_code)]
pub(crate) fn has_card_headroom(bytes: u64) -> bool {
    let Some(f) = figures() else { return true };
    f.used + PLACED_SINCE.load(Relaxed) + bytes <= f.budget / 10 * 8
}

/// Whether the host copies of the title's alias pool share memory as the
/// title's resources share pages (`crate::poolheap`): on a card whose
/// budget is under [`SHARE_UNDER`]. Sharing saves memory and nothing else,
/// so a card with room keeps a host copy of its own for each resource.
/// `LUCIAS_ALIAS_SHARE=1` or `0` says it for the run, whatever the card.
pub(crate) fn share_pool() -> bool {
    static ASKED: std::sync::LazyLock<Option<bool>> =
        std::sync::LazyLock::new(|| match std::env::var("LUCIAS_ALIAS_SHARE").as_deref() {
            Ok("1") => Some(true),
            Ok("0") => Some(false),
            _ => None,
        });
    // By the first figures there are, and then for the run: the budget
    // moves while the title runs, and a pool laid out is not taken apart.
    static BY_BUDGET: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    ASKED.unwrap_or_else(|| match BY_BUDGET.get() {
        Some(&share) => share,
        None => figures().is_some_and(|f| *BY_BUDGET.get_or_init(|| f.budget < SHARE_UNDER)),
    })
}

/// The budget under which the alias pool's host copies share memory
/// ([`share_pool`]): as a Series S, with a host copy each, the layer held
/// 9.4 to 9.7 GB on the card. (The system's budget is under the card's
/// size: a card of 10 GB has about 9.)
const SHARE_UNDER: u64 = 10 << 30;

/// The bytes [`may_place`] allowed since the last look at the system.
static PLACED_SINCE: AtomicU64 = AtomicU64::new(0);

// What was given up and what went past the target, since the last line.
const LOOKS: usize = 0;
const LOOKS_OVER: usize = 1;
/// Kept textures dropped for the target, and their bytes.
pub(crate) const KEPT_DROPPED: usize = 2;
pub(crate) const KEPT_DROPPED_BYTES: usize = 3;
/// Textures placed in a heap made past the target (no room in the heaps
/// there were), and textures larger than a heap, given one of their own.
pub(crate) const PAST_TARGET: usize = 4;
pub(crate) const OWN_HEAP: usize = 5;
/// Streamed textures placed; those of them placed on 4 KiB, and the bytes
/// that took less than the default alignment would have
/// (`crate::texheap`).
pub(crate) const PLACED: usize = 6;
pub(crate) const PLACED_SMALL: usize = 7;
pub(crate) const PLACED_SMALL_SAVED: usize = 8;
const COUNTS: usize = 9;

static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

/// Counts `n` of `what` (one of the constants above).
pub(crate) fn add(what: usize, n: u64) {
    COUNT[what].fetch_add(n, Relaxed);
}

/// The budget's part of the account's line (`crate::hostmem` `line`), with
/// `kept` bytes of kept textures and the account `a`; the counts are since
/// the last call.
pub(crate) fn line(a: &crate::hostmem::Account, kept: u64) -> String {
    let c: [u64; COUNTS] = std::array::from_fn(|i| COUNT[i].swap(0, Relaxed));
    let mb = |b: u64| b >> 20;
    let Some(f) = figures() else {
        return "; the card's budget: the system reports no figures, so nothing is bounded".to_owned();
    };
    let mut by = [0u64; CLASSES.len()];
    for (pool, bytes) in a.largest(crate::hostmem::Place::Card) {
        by[class(pool) as usize] += bytes;
    }
    // The kept textures are the streamed pool's cache; the heaps' free
    // space is nobody's.
    let kept = kept.min(by[Class::TitleDemand as usize]);
    by[Class::TitleDemand as usize] -= kept;
    by[Class::Cache as usize] += kept + a.free[crate::hostmem::Place::Card as usize];
    let named: u64 = by.iter().sum();
    by[Class::Required as usize] += f.used.saturating_sub(named);
    let classes = CLASSES.iter().map(|&(class, name)| format!("{name} {}", mb(by[class as usize]))).collect::<Vec<_>>().join(", ");
    let heaps = crate::texheap::blocks().map_or(String::new(), |[blocks, pooled, all, spare]| {
        format!(
            "; the streamed textures' heaps: {blocks} of {} MB, {spare} of them empty and kept, {} MB in heaps of one texture",
            mb(crate::texheap::BLOCK),
            mb(all.saturating_sub(pooled))
        )
    });
    let dyn_note = match auto_texture_drop() {
        0 => String::new(),
        n => format!("; dynamic VRAM texture drop -{n}"),
    };
    format!(
        "; the card's budget: target {} of a budget of {}{}, the use {} it by {}; by class: {classes} (what no pool names \
         is with the required){heaps}; since the last line: {} of {} looks over the target, {} kept textures dropped for \
         it ({} MB), {} textures placed in a heap made past it, {} given a heap of their own; of {} streamed textures \
         placed {} on 4 KiB, {} MB less than at 64 KiB{dyn_note}",
        mb(f.target()),
        mb(f.budget),
        if f.budget < f.system { " (--card-budget)" } else { "" },
        if f.used > f.target() { "over" } else { "under" },
        mb(f.used.abs_diff(f.target())),
        c[LOOKS_OVER],
        c[LOOKS],
        c[KEPT_DROPPED],
        mb(c[KEPT_DROPPED_BYTES]),
        c[PAST_TARGET],
        c[OWN_HEAP],
        c[PLACED],
        c[PLACED_SMALL],
        mb(c[PLACED_SMALL_SAVED]),
    )
}

#[cfg(test)]
mod tests {
    use super::{Figures, SPARES_ROOM, SPARES_ROOM_SMALL, SPARES_TIGHT, spare_blocks};

    const GB: u64 = 1 << 30;

    fn figures(budget: u64, used: u64) -> Option<Figures> {
        Some(Figures {
            budget,
            system: budget,
            used,
        })
    }

    #[test]
    fn heaps_are_kept_while_the_use_is_under_the_target() {
        let f = figures(16 * GB, 8 * GB);
        assert!(8 * GB < f.unwrap().target());
        assert_eq!(spare_blocks(f), SPARES_ROOM);
    }

    #[test]
    fn heaps_are_kept_with_the_use_at_the_target() {
        let target = figures(16 * GB, 0).unwrap().target();
        assert_eq!(spare_blocks(figures(16 * GB, target)), SPARES_ROOM);
    }

    #[test]
    fn few_heaps_are_kept_once_the_use_passes_the_target() {
        let target = figures(16 * GB, 0).unwrap().target();
        assert_eq!(spare_blocks(figures(16 * GB, target + 1)), SPARES_TIGHT);
        assert_eq!(spare_blocks(figures(16 * GB, 16 * GB * 95 / 100)), 0);
        assert_eq!(spare_blocks(figures(16 * GB, 16 * GB)), 0);
    }

    #[test]
    fn the_count_drops_when_the_use_rises_and_returns_when_it_falls() {
        let counts =
            [8 * GB, 15 * GB + GB / 2, 9 * GB].map(|used| spare_blocks(figures(16 * GB, used)));
        assert_eq!(counts, [SPARES_ROOM, 0, SPARES_ROOM]);
    }

    #[test]
    fn few_heaps_are_kept_with_no_figures() {
        assert_eq!(spare_blocks(None), SPARES_TIGHT);
    }

    #[test]
    fn a_small_card_follows_its_own_target() {
        let f = figures(4 * GB, 3 * GB);
        assert!(3 * GB < f.unwrap().target());
        assert_eq!(spare_blocks(f), SPARES_ROOM_SMALL);
        assert_eq!(
            spare_blocks(figures(4 * GB, 4 * GB - (200 << 20))),
            0
        );
    }

    #[test]
    fn governor_steps_to_emergency_level_3_only_over_budget_and_recovers() {
        use super::{
            DynamicGovernor, HARD_OVER_BUDGET_COOLDOWN, HARD_OVER_BUDGET_HOLD, RECOVERY_HOLD,
            combine_texture_drop,
        };
        use std::time::Instant;

        let mut gov = DynamicGovernor::new();
        let t0 = Instant::now();
        let near_budget = figures(8 * GB, 8 * GB * 95 / 100); // >=94% preventive emergency threshold
        let cool = figures(8 * GB, 6 * GB); // plenty of headroom

        // Sustained >=92% steps 0 -> 1 -> 2 -> 3 proactively before WDDM eviction.
        assert_eq!(gov.step(near_budget, t0), None);
        let t1 = t0 + HARD_OVER_BUDGET_HOLD;
        assert_eq!(gov.step(near_budget, t1).map(|x| (x.0, x.1)), Some((0, 1)));
        let t2 = t1 + HARD_OVER_BUDGET_COOLDOWN;
        assert_eq!(gov.step(near_budget, t2), None);
        let t3 = t2 + HARD_OVER_BUDGET_HOLD;
        assert_eq!(gov.step(near_budget, t3).map(|x| (x.0, x.1)), Some((1, 2)));
        let t4 = t3 + HARD_OVER_BUDGET_COOLDOWN;
        assert_eq!(gov.step(near_budget, t4), None);
        let t5 = t4 + HARD_OVER_BUDGET_HOLD;
        assert_eq!(gov.step(near_budget, t5).map(|x| (x.0, x.1)), Some((2, 3)));
        assert_eq!(combine_texture_drop(2, 3), 3);

        // Once headroom recovers, governor steps back down 3 -> 2.
        let t6 = t5 + RECOVERY_HOLD;
        assert_eq!(gov.step(cool, t6), None);
        let t7 = t6 + RECOVERY_HOLD;
        assert_eq!(gov.step(cool, t7).map(|x| (x.0, x.1)), Some((3, 2)));
    }
}
