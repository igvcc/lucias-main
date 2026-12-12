//! The host's command allocators, shared by the lists a thread records one
//! after another in a frame.
//!
//! D3D12's rules: an allocator backs any number of lists, but only one of
//! them may be recording at a time; it may be reset only once the card
//! runs no list recorded from it; a list may be reset onto any allocator of
//! its type once it is closed, its earlier submission still running or
//! not. Its memory grows with what is recorded and is reused, not given
//! back, at its reset.
//!
//! So an allocator is taken by a thread for the frame (`crate::queue`'s
//! presents) it is taken in, and every list that thread opens in that frame
//! records from it while no other list is recording from it (a second list
//! the thread has open at the same time takes a second allocator). Each
//! list opened on it holds a [`Lease`] until its recording is done with:
//! the list is opened again (its submission has finished by then), given
//! back once its flight has landed, or dropped. When the frame has moved on
//! and every lease is back, the allocator is reset and kept for the next
//! thread that needs one. The lists the card may still run hold their
//! leases, and only those: that is what keeps an allocator from being reset
//! under them, whichever thread recorded, submitted or landed them.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;

/// The kinds of allocator: direct lists, copy queue lists, and native compute queue lists.
pub(crate) const DIRECT: usize = 0;
pub(crate) const COPY: usize = 1;
pub(crate) const COMPUTE: usize = 2;
const KINDS: [D3D12_COMMAND_LIST_TYPE; 3] = [
    D3D12_COMMAND_LIST_TYPE_DIRECT,
    D3D12_COMMAND_LIST_TYPE_COPY,
    D3D12_COMMAND_LIST_TYPE_COMPUTE,
];

/// Packed `Pooled::state` layout:
/// - bits `0..32`: `leases` (lists recorded since reset whose recording is live)
/// - bit `32`: `RECORDING` (one of those lists is currently recording)
/// - bit `33`: `TAKEN` (owned by a thread's `Taken` for the current frame)
const LEASES_MASK: u64 = 0xFFFF_FFFF;
const LEASES_UNIT: u64 = 1;
const RECORDING: u64 = 1 << 32;
const TAKEN_BIT: u64 = 1 << 33;

/// One allocator and what it is used for.
struct Pooled {
    allocator: ID3D12CommandAllocator,
    kind: usize,
    state: AtomicU64,
    /// The last frame a list was opened on it, for the counts.
    frame: AtomicU64,
    /// When it was made ([`retire`]).
    born: Instant,
}

// SAFETY: D3D12 allocators may be used from any thread; every use of this
// one (a list opened on it, its reset) is claimed via `state` atomics first,
// so two threads never use it at once.
unsafe impl Send for Pooled {}
// SAFETY: as above.
unsafe impl Sync for Pooled {}

impl Drop for Pooled {
    fn drop(&mut self) {
        COUNTS[ALIVE].fetch_sub(1, Relaxed);
    }
}

/// What a list holds of the allocator it was opened on, until its recording
/// is done with: dropped, it gives the allocator back.
pub(crate) struct Lease {
    pooled: Arc<Pooled>,
    /// The list is recording (opened and not closed yet).
    recording: AtomicBool,
}

impl Lease {
    /// The list was closed: the allocator may take another list.
    pub(crate) fn closed(&self) {
        if self.recording.swap(false, Relaxed) {
            self.pooled.state.fetch_and(!RECORDING, std::sync::atomic::Ordering::Release);
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let delta = LEASES_UNIT + if *self.recording.get_mut() { RECORDING } else { 0 };
        let prev = self.pooled.state.fetch_sub(delta, std::sync::atomic::Ordering::AcqRel);
        let next = prev - delta;
        if (next & (LEASES_MASK | TAKEN_BIT)) == 0 {
            free(self.pooled.clone());
        }
    }
}

/// Maximum reset command allocators kept warm per kind (`DIRECT` / `COPY`)
/// so bursts do not retain hundreds of heavyweight native command heaps in RAM
/// for the rest of the session.
const MAX_FREE_ALLOCATORS: usize = 32;

/// Allocators reset, with no list recorded from them, by kind, each with
/// the time it was kept (only populated when `retire()` is enabled).
static FREE: Mutex<[Vec<(Arc<Pooled>, Option<Instant>)>; 3]> = Mutex::new([Vec::new(), Vec::new(), Vec::new()]);

/// Allocators let go since the start ([`retire`]).
static RETIRED: AtomicU64 = AtomicU64::new(0);

/// An allocator older than this is let go at its reset instead of kept.
const MAX_AGE: Duration = Duration::from_secs(120);
/// An allocator kept reset this long with no thread taking it is let go.
const IDLE: Duration = Duration::from_secs(30);

/// Whether allocators are let go after [`MAX_AGE`] / [`IDLE`]: under Wine
/// by default, `LUCIAS_ALLOCATOR_RETIRE=0` keeps them, `=1` lets them go on
/// native Windows too.
fn retire() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let value = std::env::var_os("LUCIAS_ALLOCATOR_RETIRE");
        let on = retire_from(value.as_deref(), crate::host::on_wine);
        tracing::info!(
            on,
            "command allocators: let go at their reset after {} s, and after {} s kept with no thread \
             taking them (LUCIAS_ALLOCATOR_RETIRE; default on under Wine)",
            MAX_AGE.as_secs(),
            IDLE.as_secs()
        );
        on
    })
}

/// [`retire`] from the variable's value: an on or off switch word decides,
/// anything else leaves it to `wine`.
fn retire_from(value: Option<&std::ffi::OsStr>, wine: impl FnOnce() -> bool) -> bool {
    const WORDS: [&str; 8] = ["0", "off", "false", "no", "1", "on", "true", "yes"];
    match lucias_core::switch::word_in("LUCIAS_ALLOCATOR_RETIRE", value, &WORDS) {
        Some("0" | "off" | "false" | "no") => false,
        Some(_) => true,
        None => wine(),
    }
}

/// How many of `kept` (times, in the order they were kept) waited `idle`
/// or longer at `now`: the first that many.
fn waited_too_long(kept: impl IntoIterator<Item = Instant>, now: Instant, idle: Duration) -> usize {
    kept.into_iter().take_while(|&at| now.saturating_duration_since(at) >= idle).count()
}

/// Lets allocators go on a thread of their own so COM/driver release never
/// stalls the thread that recorded or landed the last list.
fn let_go(gone: Vec<Arc<Pooled>>) {
    if gone.is_empty() {
        return;
    }
    RETIRED.fetch_add(gone.len() as u64, Relaxed);
    static TO: OnceLock<Mutex<Option<std::sync::mpsc::Sender<Vec<Arc<Pooled>>>>>> = OnceLock::new();
    let to = TO.get_or_init(|| {
        let (send, receive) = std::sync::mpsc::channel::<Vec<Arc<Pooled>>>();
        let spawned = std::thread::Builder::new().name("lucias-allocators-let-go".into()).spawn(move || {
            for gone in receive {
                drop(gone);
            }
        });
        Mutex::new(spawned.ok().map(|_| send))
    });
    let sent = match &*to.lock().unwrap_or_else(|e| e.into_inner()) {
        Some(send) => send.send(gone).map_err(|e| e.0),
        None => Err(gone),
    };
    drop(sent);
}

/// Keeps `pool` bounded to `max` entries, draining older excess entries into
/// the returned vector so D3D12 COM drops happen outside the [`FREE`] mutex.
fn trim_pool_to<T>(pool: &mut Vec<T>, max: usize) -> Vec<T> {
    if pool.len() <= max {
        return Vec::new();
    }
    let excess = pool.len() - max;
    let drained: Vec<T> = pool.drain(..excess).collect();
    if pool.capacity() > max.saturating_mul(4).max(32) {
        pool.shrink_to(max);
    }
    drained
}

/// Resets an allocator no lease and no thread holds and keeps it for reuse up
/// to [`MAX_FREE_ALLOCATORS`] per kind, or lets it go ([`retire`]).
/// (Nothing else can reach it: no thread takes it, no list is on it.)
fn free(pooled: Arc<Pooled>) {
    // SAFETY: every list recorded from it since its reset gave its lease
    // back: none is recording, and none the card may still run.
    if let Err(e) = unsafe { pooled.allocator.Reset() } {
        crate::host::fail(format_args!("a command allocator did not reset ({e})"));
    }
    COUNTS[RESET].fetch_add(1, Relaxed);
    let retire = retire();
    if retire && pooled.born.elapsed() >= MAX_AGE {
        let_go(vec![pooled]);
        return;
    }
    let kind = pooled.kind;
    let now = retire.then(Instant::now);
    let gone = {
        let mut free = FREE.lock().unwrap_or_else(|e| e.into_inner());
        free[kind].push((pooled, now));
        let mut drained: Vec<Arc<Pooled>> = if let Some(now) = now {
            let n = waited_too_long(free[kind].iter().filter_map(|&(_, at)| at), now, IDLE);
            free[kind].drain(..n).map(|(p, _)| p).collect()
        } else {
            Vec::new()
        };
        drained.extend(trim_pool_to(&mut free[kind], MAX_FREE_ALLOCATORS).into_iter().map(|(p, _)| p));
        drained
    };
    let_go(gone);
}

/// A thread's allocators for the frame, by kind.
struct Taken {
    frame: u64,
    by_kind: [Vec<Arc<Pooled>>; 3],
}

fn drain_preserving_capacity<T>(items: &mut Vec<T>, mut consume: impl FnMut(T)) {
    for item in items.drain(..) {
        consume(item);
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_FREE_ALLOCATORS, drain_preserving_capacity, retire_from, trim_pool_to, waited_too_long};
    use std::ffi::OsStr;
    use std::time::{Duration, Instant};

    #[test]
    fn allocators_go_by_default_only_under_wine() {
        assert!(retire_from(None, || true));
        assert!(!retire_from(None, || false));
        assert!(!retire_from(Some(OsStr::new("")), || false));
        for off in ["0", " 0 ", "off", "FALSE", "no"] {
            assert!(!retire_from(Some(OsStr::new(off)), || true), "{off:?}");
        }
        for on in ["1", "on", " Yes ", "true"] {
            assert!(retire_from(Some(OsStr::new(on)), || false), "{on:?}");
        }
        assert!(retire_from(Some(OsStr::new("maybe")), || true));
        assert!(!retire_from(Some(OsStr::new("maybe")), || false));
    }

    #[test]
    fn only_the_allocators_kept_longest_go() {
        let now = Instant::now();
        let at = |ago: u64| now - Duration::from_secs(ago);
        let idle = Duration::from_secs(30);
        assert_eq!(waited_too_long([at(90), at(31), at(30), at(29), at(1)], now, idle), 3);
        assert_eq!(waited_too_long([at(29), at(1)], now, idle), 0);
        assert_eq!(waited_too_long(Vec::new(), now, idle), 0);
        assert_eq!(waited_too_long([at(5), at(40)], now, idle), 0);
    }

    #[test]
    fn draining_allocators_keeps_the_per_kind_vector_allocation() {
        let mut allocators = Vec::with_capacity(8);
        allocators.extend([1, 2, 3]);
        let allocation = allocators.as_ptr();
        let capacity = allocators.capacity();
        let mut released = Vec::new();

        drain_preserving_capacity(&mut allocators, |allocator| released.push(allocator));

        assert_eq!(released, [1, 2, 3]);
        assert!(allocators.is_empty());
        assert_eq!(allocators.as_ptr(), allocation);
        assert_eq!(allocators.capacity(), capacity);
    }

    #[test]
    fn trim_pool_to_caps_at_max_drains_oldest_and_shrinks_excess_capacity() {
        let mut pool = Vec::with_capacity(MAX_FREE_ALLOCATORS * 5);
        pool.extend(0..(MAX_FREE_ALLOCATORS + 5));

        let drained = trim_pool_to(&mut pool, MAX_FREE_ALLOCATORS);

        assert_eq!(drained, (0..5).collect::<Vec<_>>());
        assert_eq!(pool, (5..(MAX_FREE_ALLOCATORS + 5)).collect::<Vec<_>>());
        assert!(pool.capacity() < MAX_FREE_ALLOCATORS * 5);
        assert!(pool.capacity() >= MAX_FREE_ALLOCATORS);
    }

    #[test]
    fn trim_pool_to_noops_at_or_below_max() {
        let mut pool: Vec<usize> = (0..MAX_FREE_ALLOCATORS).collect();
        let drained = trim_pool_to(&mut pool, MAX_FREE_ALLOCATORS);
        assert!(drained.is_empty());
        assert_eq!(pool.len(), MAX_FREE_ALLOCATORS);
    }
}

impl Taken {
    /// The frame moved on (or the thread ends): its allocators take no
    /// more lists, and those with no lease out are reset.
    fn let_go(&mut self) {
        for kind in &mut self.by_kind {
            drain_preserving_capacity(kind, |pooled| {
                let prev = pooled.state.fetch_and(!TAKEN_BIT, std::sync::atomic::Ordering::AcqRel);
                if (prev & LEASES_MASK) == 0 {
                    free(pooled);
                }
            });
        }
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        self.let_go();
    }
}

thread_local! {
    static TAKEN: RefCell<Taken> = const { RefCell::new(Taken { frame: 0, by_kind: [Vec::new(), Vec::new(), Vec::new()] }) };
}

/// Opens a list on an allocator of `kind` of this thread's (`with` resets a
/// list onto it, or makes one on it): the lease it holds, and what `with`
/// gave.
fn open_with<T>(
    kind: usize,
    with: impl FnOnce(&ID3D12CommandAllocator) -> windows::core::Result<T>,
) -> windows::core::Result<(Lease, T)> {
    let frame = crate::queue::presented();
    let pooled = TAKEN
        .try_with(|taken| -> windows::core::Result<Arc<Pooled>> {
            let mut taken = taken.borrow_mut();
            if taken.frame != frame {
                taken.let_go();
                taken.frame = frame;
            }
            let found = taken.by_kind[kind].iter().find(|p| claim(p, frame)).cloned();
            match found {
                Some(p) => Ok(p),
                None => {
                    let p = take(kind, true)?;
                    claim(&p, frame);
                    taken.by_kind[kind].push(p.clone());
                    Ok(p)
                }
            }
        })
        .unwrap_or_else(|_| {
            // The thread is ending: one allocator for this list alone.
            let p = take(kind, false)?;
            claim(&p, frame);
            Ok(p)
        })?;
    let lease = Lease { pooled, recording: AtomicBool::new(true) };
    COUNTS[LISTS].fetch_add(1, Relaxed);
    let made = with(&lease.pooled.allocator)?;
    Ok((lease, made))
}

/// Claims `pooled` for a list to record on, if none is recording on it.
fn claim(pooled: &Pooled, frame: u64) -> bool {
    let mut cur = pooled.state.load(std::sync::atomic::Ordering::Acquire);
    loop {
        if (cur & RECORDING) != 0 {
            return false;
        }
        let next = (cur | RECORDING) + LEASES_UNIT;
        match pooled.state.compare_exchange_weak(
            cur,
            next,
            std::sync::atomic::Ordering::AcqRel,
            Relaxed,
        ) {
            Ok(_) => break,
            Err(actual) => cur = actual,
        }
    }
    if pooled.frame.swap(frame, Relaxed) != frame {
        COUNTS[USED].fetch_add(1, Relaxed);
    }
    true
}

/// A reset allocator of `kind`, kept or made, taken by a thread (`taken`)
/// or by one list alone.
fn take(kind: usize, taken: bool) -> windows::core::Result<Arc<Pooled>> {
    let kept = FREE.lock().unwrap_or_else(|e| e.into_inner())[kind].pop().map(|(p, _)| p);
    let pooled = match kept {
        Some(p) => p,
        None => {
            let Some(host) = crate::host::host() else {
                return Err(windows::core::Error::empty());
            };
            crate::made::at(
                if kind == COPY {
                    "copy command allocator"
                } else if kind == COMPUTE {
                    "compute command allocator"
                } else {
                    "command allocator"
                },
                0,
            );
            // SAFETY: plain object creation.
            let allocator: ID3D12CommandAllocator = unsafe { host.device.CreateCommandAllocator(KINDS[kind]) }?;
            COUNTS[ALIVE].fetch_add(1, Relaxed);
            Arc::new(Pooled {
                allocator,
                kind,
                state: AtomicU64::new(0),
                frame: AtomicU64::new(0),
                born: Instant::now(),
            })
        }
    };
    if taken {
        pooled.state.fetch_or(TAKEN_BIT, std::sync::atomic::Ordering::Release);
    }
    Ok(pooled)
}

/// Opens the closed list `list`, of `kind`, for recording on one of this
/// thread's allocators: the lease it holds until its recording is done
/// with. The list's earlier submission need not have finished.
pub(crate) fn open(kind: usize, list: &ID3D12GraphicsCommandList) -> windows::core::Result<Lease> {
    // SAFETY: a closed list of ours, onto an allocator of its type no other
    // list is recording on.
    open_with(kind, |allocator| unsafe { list.Reset(allocator, None) }).map(|(lease, ())| lease)
}

/// A new list of `kind`, open for recording on one of this thread's
/// allocators, and its lease.
pub(crate) fn create(kind: usize, device: &ID3D12Device) -> windows::core::Result<(Lease, ID3D12GraphicsCommandList)> {
    // SAFETY: plain object creation, on an allocator of its type no other
    // list is recording on.
    open_with(kind, |allocator| unsafe { device.CreateCommandList(0, KINDS[kind], allocator, None) })
}

/// A new list of `kind`, closed, on no allocator ([`open`] opens it).
pub(crate) fn closed_list(kind: usize, device: &ID3D12Device) -> windows::core::Result<ID3D12GraphicsCommandList> {
    use windows::core::Interface;
    // SAFETY: plain object creation.
    unsafe { device.cast::<ID3D12Device4>()?.CreateCommandList1(0, KINDS[kind], D3D12_COMMAND_LIST_FLAG_NONE) }
}

const USED: usize = 0;
const RESET: usize = 1;
const LISTS: usize = 2;
const SKIPPED: usize = 3;
const ALIVE: usize = 4;
/// Since the last report: allocators a list was opened on in a frame
/// (counted once a frame each), allocator resets, lists opened on them,
/// host lists a submission did not send as they held nothing
/// ([`skipped`]); and allocators alive.
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// A submission did not send a host list: it was given back with nothing
/// recorded since (a title list submitted again with no reset).
pub(crate) fn skipped() {
    COUNTS[SKIPPED].fetch_add(1, Relaxed);
}

/// Since the last report (diagnostics): untouched host lists skipped without
/// submission (`crate::host::HostList::untouched`: no draw, dispatch, copy,
/// clear, texture state, barrier, or bottom-of-pipe write).
#[cfg(feature = "diagnostics")]
static UNTOUCHED: AtomicU64 = AtomicU64::new(0);

/// An untouched host list with no work was skipped without submission (diagnostics).
#[cfg(feature = "diagnostics")]
pub(crate) fn skipped_untouched() {
    UNTOUCHED.fetch_add(1, Relaxed);
}

/// The report's line, per frame (every build, beside the host objects
/// made).
pub(crate) fn log(frames: f64) {
    let [used, reset, lists, skipped] = [USED, RESET, LISTS, SKIPPED].map(|i| COUNTS[i].swap(0, Relaxed));
    let free = FREE.lock().unwrap_or_else(|e| e.into_inner()).iter().map(Vec::len).sum::<usize>();
    #[cfg(feature = "diagnostics")]
    let untouched = format!(
        "; host lists skipped as untouched (no work or barriers) {:.1}",
        UNTOUCHED.swap(0, Relaxed) as f64 / frames
    );
    #[cfg(not(feature = "diagnostics"))]
    let untouched = "";
    tracing::debug!(
        "command allocators a frame: {:.1} recorded into, {:.1} lists opened on them ({:.1} an allocator), {:.1} reset; \
         {} alive, {free} of them reset and free, {} let go since the start; host lists not sent as they held \
         nothing {:.1}{untouched}",
        used as f64 / frames,
        lists as f64 / frames,
        lists as f64 / used.max(1) as f64,
        reset as f64 / frames,
        COUNTS[ALIVE].load(Relaxed),
        RETIRED.load(Relaxed),
        skipped as f64 / frames,
    );
}
