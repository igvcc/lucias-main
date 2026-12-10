//! The trainer menu's game actions, done by the title's own code on the title's own thread
//! (`LUCIAS_GAME_ACTIONS=1`; `docs/mod-menu.md`, "Game actions").
//!
//! The title has a cheat system of its own, and the functions its cheats call take plain arguments: a ped and
//! a wanted level, an hour, a weather type. `lucias_loader::game_actions` finds them by the patterns of their
//! code and turns the title's once-a-frame call of its cheat input function into a call of [`frame_hook`]. The
//! menu (another thread) only queues a [`Request`]; the hook hands the title's deferred-call queue (the one its
//! own cheats go through) a function of ours, and that function does what was asked where the title would run
//! a cheat. Nothing of the title is called from a thread of ours.
//!
//! - `LUCIAS_GAME_ACTIONS=1` turns it on (off by default until it has been seen to work in the title).
//! - `LUCIAS_GAME_ACTIONS_RUN="<s>:<command>;..."` asks for commands that many seconds after the start, for a
//!   test without the keyboard: `info`, `cheat <n>`, `wanted <n>`, `time <h> [m [s]]`, `hours <+-n>`,
//!   `pause <0|1>`, `weather <n|name|free>`, `nudge <dx> <dy> <dz> [frames]`, `spawn <model name|0x key>` (a
//!   vehicle of any model the title has, made by the spawn its vehicle cheats call), `god <0|1>` (the player
//!   invincible, through the title's natives found by their handlers: `lucias_loader::natives`),
//!   `teleport <x> <y> <z>` (the title's own teleport, SET_ENTITY_COORDS, in the world's coordinates; the menu's
//!   Teleport page goes there too), `lift <metres>` (that far above the player's place in the world),
//!   and
//!   `native <0x hash> [slots]` (any native, its results into the log: the arguments are the asker's).
//! - `LUCIAS_GAME_ACTIONS_WARP=1` lets a teleport write the ped's position on the title's thread: an
//!   experiment, the title's own function for moving a ped was not found.
//!
//! What is done is logged to `%TEMP%\lucias-actions\log.txt` (addresses of the user's run: never committed).

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use lucias_loader::game_actions::{self as places, Site, Sites};
use lucias_loader::natives::{self, Natives};
use lucias_menu::model::Value;

mod mem {
    use core::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn ReadProcessMemory(process: *mut c_void, base: *const c_void, buf: *mut c_void, size: usize, read: *mut usize) -> i32;
        fn WriteProcessMemory(process: *mut c_void, base: *mut c_void, buf: *const c_void, size: usize, written: *mut usize) -> i32;
    }
    pub fn read(address: usize, out: &mut [u8]) -> bool {
        let mut got = 0usize;
        // SAFETY: GetCurrentProcess() is valid and out is writable for out.len() bytes.
        unsafe { ReadProcessMemory(GetCurrentProcess(), address as *const c_void, out.as_mut_ptr().cast(), out.len(), &mut got) != 0 && got == out.len() }
    }
    pub fn read_vec(address: usize, len: usize) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; len];
        read(address, &mut buf).then_some(buf)
    }
    pub fn read_u64(address: usize) -> Option<u64> {
        let mut b = [0u8; 8];
        read(address, &mut b).then(|| u64::from_le_bytes(b))
    }
    pub fn write(address: usize, bytes: &[u8]) -> bool {
        let mut wrote = 0usize;
        // SAFETY: GetCurrentProcess() is valid and ytes is readable for ytes.len() bytes.
        unsafe { WriteProcessMemory(GetCurrentProcess(), address as *mut c_void, bytes.as_ptr().cast(), bytes.len(), &mut wrote) != 0 && wrote == bytes.len() }
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetAsyncKeyState(vkey: i32) -> i16;
    }
    pub fn key_down(vkey: i32) -> bool {
        // SAFETY: GetAsyncKeyState is safe to call from any thread on Windows.
        unsafe { GetAsyncKeyState(vkey) < 0 }
    }
}

/// The title's deferred call takes four words: what the function is given, the function, how its argument is
/// copied into the queue and how the copy is dropped (the pattern of `Site::Defer` fills them in that order).
#[repr(C)]
struct Closure {
    data: *mut u32,
    call: unsafe extern "win64" fn(*mut u32),
    copy: unsafe extern "win64" fn(*mut u32, *const u32),
    drop: unsafe extern "win64" fn(*mut u32),
}

/// What the menu (or the test script) asks the title's thread to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// The F4 menu's Steady mode as its switch sets it (0 off, 30, 40), for a test without the
    /// keyboard (`steady <0|30|40>`): the same call the menu makes, the renderer's.
    Steady(u32),
    /// One of the title's own cheats, by its number in the title's table.
    Cheat(u32),
    /// The player's wanted level; 0 clears it.
    Wanted(i32),
    /// The time of day.
    Time { hour: i32, minute: i32, second: i32 },
    /// The hour, the minute kept.
    Hour(i32),
    /// So many hours on (or back).
    Hours(i32),
    /// The clock stopped or running.
    ClockPaused(bool),
    /// The weather type with this index, kept until [`Request::WeatherFree`].
    Weather(u32),
    /// The weather forced to what it is now.
    WeatherFreeze,
    WeatherFree,
    /// The ped's position written for so many frames (`LUCIAS_GAME_ACTIONS_WARP=1`). Relative: added to where
    /// the ped is when the request is taken.
    Warp { to: [f32; 3], relative: bool, frames: u32 },
    /// A vehicle of this model key ([`model_key`]) made by the title's vehicle spawn, as its vehicle cheats make
    /// theirs (ahead of the player; the vehicle the spawn made before goes, as with the cheats).
    Spawn(u64),
    /// The player's ped invincible or not: SET_ENTITY_INVINCIBLE on PLAYER_PED_ID's reference ([`natives`]).
    God(bool),
    /// The player's ped set at a place by the title's own teleport: SET_ENTITY_COORDS on PLAYER_PED_ID's reference.
    Teleport { to: [f32; 3] },
    /// The player's ped set so many metres above (or below) its place in the world (GET_ENTITY_COORDS, then
    /// [`Request::Teleport`]).
    Lift(f32),
    /// A native by its hash with these argument slots.
    Native { hash: u64, args: Vec<u64> },
    /// Adds `delta` cash to SP0_TOTAL_CASH and SP1_TOTAL_CASH via STAT_GET_INT / STAT_SET_INT.
    AddCash(i32),
    /// Teleports the player to the active map waypoint (`IS_WAYPOINT_ACTIVE` / `_GET_WAYPOINT_COORDS`).
    TeleportWaypoint,
    /// Sets player visibility (`SET_ENTITY_VISIBLE`).
    Invisible(bool),
    /// Sets player ragdoll (`SET_PED_CAN_RAGDOLL`).
    NoRagdoll(bool),
    /// Reveals all fog-of-war map tiles in [`Site::FogOfWar`].
    DiscoverMap,
    /// Applies one of the character's outfit presets (0..6).
    WardrobePreset(usize),
    /// Resets the character's default outfit and prop visibility.
    WardrobeReset,
    /// Removes worn clothing kits (keeping body/head) and knocks off props.
    WardrobeStrip,
    /// Knocks off hats, glasses, and attached props.
    WardrobeProps,
    /// Cleans blood, wetness, and outfit dirt.
    WardrobeClean,
    /// Sets outfit wetness level (0.0..1.0).
    WardrobeWet(f32),
    /// Sets ped sweat level (0..100).
    WardrobeSweat(f32),
    /// Sets player opacity (0..255).
    WardrobeAlpha(i32),
    /// Removes a single equipped clothing kit by index.
    WardrobeRemoveKit(usize),
    /// Repairs the current vehicle (fixed + engine/body/petrol tank health = 1.0).
    VehicleRepair,
    /// Washes dirt off the current vehicle.
    VehicleClean,
    /// Places the current vehicle upright on its wheels.
    VehicleFlip,
    /// Toggles vehicle invincibility and damage/tyre immunity.
    VehicleGod(bool),
    /// Toggles vehicle top-speed boost (+100%) and applies forward impulse when enabled.
    VehicleBoost(bool),
    /// Toggles seatbelt (cannot be knocked off / thrown out).
    VehicleSeatbelt(bool),
    /// Applies a random vehicle preset / cleans paint.
    VehiclePaint,
    /// Gives a full weapon collection and refills all major ammo types.
    WeaponsAll,
    /// Removes/drops/hides carried weapons and ammo.
    WeaponsRemove,
    /// Toggles no-reload (infinite ammo clip).
    WeaponsNoReload(bool),
    /// Toggles moon/low gravity on player and vehicle.
    MoonGravity(bool),
    /// Toggles random police patrols.
    NoPolice(bool),
    /// Toggles far artificial city lights (blackout).
    Blackout(bool),
    /// Toggles strong wind / storm weather.
    StrongWind(bool),
    /// Toggles noiseless / everyone & police ignore player.
    Noiseless(bool),
    /// Skips radio / mutes mobile radio.
    RadioOff(bool),
    /// What the runtime sees of the title, into the log.
    Info,
}

/// The title's functions, each at the address its pattern gave.
struct Game {
    base: usize,
    size: usize,
    sites: Sites,
    cheats_update: unsafe extern "win64" fn(),
    defer: unsafe extern "win64" fn(u32, *const Closure),
    /// The title's natives by hash ([`natives::scan`]).
    natives: Natives,
}

static GAME: OnceLock<Game> = OnceLock::new();
static QUEUE: Mutex<VecDeque<Request>> = Mutex::new(VecDeque::new());
/// Times the hook ran (the title's update steps), and times our deferred work ran: inside the hook's own call,
/// and later, at the queue's point of rest.
static FRAMES: AtomicU64 = AtomicU64::new(0);
static RAN_AT_ONCE: AtomicU64 = AtomicU64::new(0);
static RAN_LATER: AtomicU64 = AtomicU64::new(0);
static IN_HOOK: AtomicBool = AtomicBool::new(false);
/// The threads the hook and the work last ran on.
static HOOK_THREAD: AtomicU64 = AtomicU64::new(0);
static WORK_THREAD: AtomicU64 = AtomicU64::new(0);
/// A panic in our work: nothing more is done in the title.
static BROKEN: AtomicBool = AtomicBool::new(false);
/// The wanted level last seen (-1: not yet), and whether the menu wants it read again.
static WANTED: AtomicI32 = AtomicI32::new(-1);
static SAMPLE: AtomicBool = AtomicBool::new(false);
/// The wanted level last asked for a raise, and the update until which it is shown as asked.
static WANTED_ASKED: AtomicI32 = AtomicI32::new(0);
static WANTED_PENDING_UNTIL: AtomicU64 = AtomicU64::new(0);
/// Updates a raise is shown as asked before the title's own level is shown again.
const WANTED_PENDING_UPDATES: u64 = 600;
static NEVER_WANTED: AtomicBool = AtomicBool::new(false);
/// God mode as last asked, and the update it was last given to the title at: kept up (a ped made anew, after a
/// death or a switch of character, is not invincible).
static GOD: AtomicBool = AtomicBool::new(false);
static GOD_AT: AtomicU64 = AtomicU64::new(0);
static STAMINA: AtomicBool = AtomicBool::new(false);
static STAMINA_AT: AtomicU64 = AtomicU64::new(0);
static INVISIBLE: AtomicBool = AtomicBool::new(false);
static NO_RAGDOLL: AtomicBool = AtomicBool::new(false);
static FAST_RUN: AtomicBool = AtomicBool::new(false);
static FAST_SWIM: AtomicBool = AtomicBool::new(false);
static SUPER_JUMP: AtomicBool = AtomicBool::new(false);
static NOISELESS: AtomicBool = AtomicBool::new(false);
static VEH_GOD: AtomicBool = AtomicBool::new(false);
static VEH_BOOST: AtomicBool = AtomicBool::new(false);
static VEH_SEATBELT: AtomicBool = AtomicBool::new(false);
static SPAWN_INSIDE: AtomicBool = AtomicBool::new(false);
static INF_AMMO: AtomicBool = AtomicBool::new(false);
static NO_RELOAD: AtomicBool = AtomicBool::new(false);
static FIRE_AMMO: AtomicBool = AtomicBool::new(false);
static EXPLOSIVE_AMMO: AtomicBool = AtomicBool::new(false);
static EXPLOSIVE_MELEE: AtomicBool = AtomicBool::new(false);
static LAST_EXPLOSION_FRAME: AtomicU64 = AtomicU64::new(0);
static MOON_GRAVITY: AtomicBool = AtomicBool::new(false);
static NO_TRAFFIC: AtomicBool = AtomicBool::new(false);
static NO_PEDS: AtomicBool = AtomicBool::new(false);
static NO_POLICE: AtomicBool = AtomicBool::new(false);
static BLACKOUT: AtomicBool = AtomicBool::new(false);
static STRONG_WIND: AtomicBool = AtomicBool::new(false);
static RADIO_OFF: AtomicBool = AtomicBool::new(false);
static NOCLIP: AtomicBool = AtomicBool::new(false);
static NOCLIP_POS: Mutex<Option<[f32; 3]>> = Mutex::new(None);
static WARDROBE_PRESET: AtomicI32 = AtomicI32::new(0);
static WARDROBE_COMPONENT: AtomicI32 = AtomicI32::new(0);
static WARDROBE_WET: AtomicI32 = AtomicI32::new(0);
static WARDROBE_SWEAT: AtomicI32 = AtomicI32::new(0);
static WARDROBE_ALPHA: AtomicI32 = AtomicI32::new(255);
static LAST_JUMP_FRAME: AtomicU64 = AtomicU64::new(0);
static PAINT_CYCLE: AtomicU64 = AtomicU64::new(0);
/// Whether the natives that give the player's place in the world were found; that place, and the update it was read
/// at (on the title's thread, every [`WORLD_EVERY`] updates: the menu's thread may not call a native).
static WORLD_ON: AtomicBool = AtomicBool::new(false);
static WORLD: Mutex<Option<[f32; 3]>> = Mutex::new(None);
static WORLD_AT: AtomicU64 = AtomicU64::new(0);
const WORLD_EVERY: u64 = 15;
static CLOCK_SYNC: AtomicBool = AtomicBool::new(false);
/// The position a warp holds, and for how many more frames.
static WARP: Mutex<Option<([f32; 3], u32)>> = Mutex::new(None);
/// The deferred call copies four bytes of this; what they are does not matter.
static TICKET: AtomicU64 = AtomicU64::new(0);

/// Jenkins one-at-a-time of the lower-cased name: the title's hash of names (its weather types').
pub fn joaat(name: &str) -> u32 {
    let mut h = 0u32;
    for c in name.to_ascii_lowercase().bytes() {
        h = h.wrapping_add(u32::from(c));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// A model's key in the title: the low 64 bits of MurmurHash3_x64_128 (seed 0) of its ASCII-lower-cased name. The
/// title's vehicle cheats hand their models' keys so (one of them is a model name's key of this hash, checked against
/// the 1.0.2.1 executable); the form is kylepelham/El1xr's finding (`modmenu/names.rs`, GPL-3.0). The hash is
/// Austin Appleby's public-domain algorithm, written here from its definition ([`murmur3_x64_128_low`]).
pub fn model_key(name: &str) -> u64 {
    murmur3_x64_128_low(&name.to_ascii_lowercase().into_bytes())
}

/// The first 64 bits (h1) of MurmurHash3_x64_128 of `data` with seed 0.
fn murmur3_x64_128_low(data: &[u8]) -> u64 {
    const C1: u64 = 0x87c3_7b91_1142_53d5;
    const C2: u64 = 0x4cf5_ad43_2745_937f;
    fn fmix(mut k: u64) -> u64 {
        k ^= k >> 33;
        k = k.wrapping_mul(0xff51_afd7_ed55_8ccd);
        k ^= k >> 33;
        k = k.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        k ^ (k >> 33)
    }
    let mix1 = |k: u64| k.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
    let mix2 = |k: u64| k.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
    let (mut h1, mut h2) = (0u64, 0u64);
    let blocks = data.chunks_exact(16);
    let tail = blocks.remainder();
    for block in blocks {
        let k1 = u64::from_le_bytes(block[..8].try_into().unwrap());
        let k2 = u64::from_le_bytes(block[8..].try_into().unwrap());
        h1 ^= mix1(k1);
        h1 = h1.rotate_left(27).wrapping_add(h2).wrapping_mul(5).wrapping_add(0x52dc_e729);
        h2 ^= mix2(k2);
        h2 = h2.rotate_left(31).wrapping_add(h1).wrapping_mul(5).wrapping_add(0x3849_5ab5);
    }
    let word = |bytes: &[u8]| bytes.iter().rev().fold(0u64, |v, &b| v << 8 | u64::from(b));
    if tail.len() > 8 {
        h2 ^= mix2(word(&tail[8..]));
    }
    if !tail.is_empty() {
        h1 ^= mix1(word(&tail[..tail.len().min(8)]));
    }
    h1 ^= data.len() as u64;
    h2 ^= data.len() as u64;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    h1 = fmix(h1);
    h2 = fmix(h2);
    h1.wrapping_add(h2)
}

/// Natives by their hash in modpapi/scripthook-vi's native database (CC BY 4.0, build 1.0.2.1). PLAYER_PED_ID takes
/// nothing and gives the player's ped as a script reference of two slots; SET_ENTITY_INVINCIBLE takes an entity's
/// reference (two slots) and on or off.
const PLAYER_PED_ID: u64 = 0x6471_F11F_F69D_8A77;
const SET_ENTITY_INVINCIBLE: u64 = 0x3BD9_0347_5A3C_78C9;
const STAT_GET_INT: u64 = 0x767F_BC2A_C802_EF3D;
const STAT_SET_INT: u64 = 0xB327_1D7A_B655_B441;
/// SET_ENTITY_COORDS: an entity's reference (two slots), a place as four packed floats (two slots), three axis
/// flags, a flag to clear the area, and a float; the database has it go to the title's teleport. CLEAR_PLAYER_WANTED_LEVEL:
/// a ped's reference (two slots); it resets the ped's wanted state.
const SET_ENTITY_COORDS: u64 = 0xF9F5_FD94_F97B_C258;
const CLEAR_PLAYER_WANTED_LEVEL: u64 = 0x6D73_8559_B1B4_6693;
/// Found via IDA (`sub_7FF6A8471D20` -> `sub_7FF6A84752E0`): sets `CPlayerInfo + 0x56E4` (`0.0..1.0`).
const SET_PLAYER_STAMINA: u64 = 0x6A7E_CA88_BD12_56CE;
/// Verified in `game_scarlett_master.exe` (1.0.2.1) from `modpapi/scripthook-vi`.
const IS_WAYPOINT_ACTIVE: u64 = 0x3954_A11B_DFD4_E440;
const GET_WAYPOINT_COORDS: u64 = 0x3C08_78C4_D64C_F2F8;
const GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD: u64 = 0x9CE6_1954_D5D6_3565;
const SET_ENTITY_VISIBLE: u64 = 0x37B2_7ED0_E86B_4B03;
const SET_PED_CAN_RAGDOLL: u64 = 0xA95A_B1D5_4ED7_C88F;
const SET_PED_CAN_RAGDOLL_FROM_PLAYER_IMPACT: u64 = 0x16F5_45DA_2066_C11A;
const RESTORE_PED_STAMINA: u64 = 0x7640_5DE0_98A9_7F2F;
const SET_STAMINA_DEPLETION_MULTIPLIER: u64 = 0x7A27_6DB4_10A5_C2DD;
const GET_PED_MONEY: u64 = 0x4578_4518_C096_EBA4;
const SET_PED_MONEY: u64 = 0x797B_3E4A_5637_69F1;
/// GET_ENTITY_COORDS: an entity's reference (two slots) and a flag; its place in the world as four floats (two
/// slots). The title keeps an entity's place at +0x70 relative to an origin of its own, which this native turns into
/// the world's coordinates SET_ENTITY_COORDS takes: a place read at +0x70 and set through the native was elsewhere
/// (run d195, the player in the bay far from the deck the numbers were read on).
const GET_ENTITY_COORDS: u64 = 0x6C66_0BB2_5792_A0F9;

/// Verified build 1.0.2.1 natives from `modpapi/scripthook-vi` and `ragetools/vi-natives` (CC BY 4.0).
// Wardrobe / Clothing / Appearance (RAGE9 Outfit Kit & PERSCHAR system)
const REMOVE_OUTFIT_KIT_FROM_PED: u64 = 0xD91A_A37E_72B9_1618;
const REMOVE_PED_RESTRICTED_OUTFIT_ITEMS: u64 = 0x115D_54F1_C14F_DA93;
const SET_ACTIVE_PERSCHAR_OUTFIT_HASH: u64 = 0xD6F4_C201_E1AF_E58E;
const SET_PRESET_OUTFIT_FOR_PED: u64 = 0x047A_20AA_90AD_25A6;
const KNOCK_OFF_PED_PROP: u64 = 0xC99E_A0B7_9028_7E95;
const REQUEST_PED_ALL_PROPS_VISIBILITY: u64 = 0x4C1B_2FDA_9FA7_2AB4;
const RESET_ALL_PED_PROPS_VISIBILITY: u64 = 0xCAFC_7CEB_DD4B_ECF4;
const CLEAR_PED_BLOOD_DAMAGE: u64 = 0x5A5B_A7E8_701D_D98A;
const CLEAR_PED_WETNESS: u64 = 0x255B_C181_638D_F889;
const SET_OUTFIT_DIRT_LEVEL: u64 = 0x93CA_7214_A2F6_FBF2;
const SET_OUTFIT_WETNESS_LEVEL: u64 = 0xF035_1518_3149_9B64;
const SET_PED_SWEAT: u64 = 0xA69C_82E0_D84F_BFA0;
const SET_ENTITY_ALPHA: u64 = 0xE261_8458_F208_96D4;

// Player movement / stealth
const SET_PED_MOVE_RATE_OVERRIDE: u64 = 0x5AF5_C62E_F7A4_07F0;
const SET_ENTITY_VELOCITY: u64 = 0x9169_2E90_E366_4484;
// Fire / explosive ammo & melee natives (verified in 1.0.2.1).
const IS_PED_SHOOTING: u64 = 0x32F8_0E5E_CB9E_97D7;
const IS_PED_IN_MELEE_COMBAT: u64 = 0xE152_AEA6_B1DF_64D3;
const GET_MELEE_TARGET_FOR_PED: u64 = 0xED68_02C6_E75C_1611;
const GET_ENTITY_PLAYER_IS_FREE_AIMING_AT: u64 = 0xF47C_F152_597E_83EE;
const GET_PLAYER_TARGET_ENTITY: u64 = 0x6637_598F_5199_C222;
const START_ENTITY_FIRE: u64 = 0x5BB2_97DD_3B23_8BE7;
const ADD_OWNED_EXPLOSION: u64 = 0x9B2B_2FE9_27B5_6E85;
const SET_EVERYONE_IGNORE_PLAYER: u64 = 0x76DA_47AD_CB9C_F589;
const SET_POLICE_IGNORE_PLAYER: u64 = 0x3CDC_5451_252F_7504;
const SET_PED_GRAVITY: u64 = 0x4952_69F5_600B_B849;

// Vehicle
const GET_VEHICLE_PED_IS_USING: u64 = 0xE5D1_5782_9F6B_52FE;
const SET_VEHICLE_FIXED: u64 = 0x562E_51A9_867E_ED7D;
const SET_VEHICLE_ENGINE_HEALTH: u64 = 0x74B9_AB10_7423_A466;
const SET_VEHICLE_BODY_HEALTH: u64 = 0x0D73_985F_AA33_551B;
const SET_VEHICLE_PETROL_TANK_HEALTH: u64 = 0x1C41_36B3_954D_6E71;
const SET_VEHICLE_DIRT_LEVEL: u64 = 0x116E_A2F5_8A73_CB9F;
const SET_VEHICLE_ON_GROUND_PROPERLY: u64 = 0xFE1F_80AD_8D9C_CCDA;
const SET_VEHICLE_STRONG: u64 = 0x3607_7FC2_54CE_AAEA;
const SET_VEHICLE_TYRES_CAN_BURST: u64 = 0xCAEF_901A_142F_5B16;
const SET_VEHICLE_CAN_BE_VISIBLY_DAMAGED: u64 = 0x17EE_ABE3_B407_ECE5;
const MODIFY_VEHICLE_TOP_SPEED: u64 = 0x8B35_3295_CA52_6C73;
const SET_VEHICLE_FORWARD_SPEED: u64 = 0x60ED_0918_0606_D50B;
const SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE: u64 = 0xE4B8_83B7_859A_CA96;
const SET_VEHICLE_GRAVITY: u64 = 0x588A_DBCC_60B3_3179;
const APPLY_VEHICLE_PRESET_BY_HASH: u64 = 0x6641_A3E9_5C5A_9BCF;

// Weapons
const GIVE_WEAPON_COLLECTION_TO_PED: u64 = 0x338D_A2FB_7665_FB50;
const SET_PED_INFINITE_AMMO_CLIP: u64 = 0x4943_58BE_0455_E1F9;
const REFILL_AMMO_IN_CURRENT_PED_WEAPON: u64 = 0x543F_AA0B_F5D5_4848;
const SET_PED_AMMO_BY_TYPE: u64 = 0xEE18_9281_A02E_1E0F;
const REMOVE_ALL_PED_AMMO: u64 = 0x1434_4DEB_E47C_3F21;
const MAKE_PED_DROP_WEAPON: u64 = 0x1AFD_2C98_310B_39A2;
const HIDE_PED_WEAPONS: u64 = 0x21C3_9C13_0333_7791;

// World / Weather / Misc
const SET_GRAVITY_LEVEL: u64 = 0x469B_4D71_49A5_CD26;
const SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME: u64 = 0x03D8_4ECC_9F9C_8B14;
const SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME: u64 = 0x6F1E_15F3_E06E_2BBB;
const SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME: u64 = 0xC729_E2B5_0120_5689;
const SET_PED_DENSITY_MULTIPLIER_THIS_FRAME: u64 = 0x20E1_0293_D13A_DD21;
const SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME: u64 = 0x5E3F_C767_85AA_9EBC;
const SET_CREATE_RANDOM_COPS: u64 = 0xFDB2_AC92_EFD1_974D;
const DISABLE_FAR_ARTIFICIAL_LIGHTS: u64 = 0x953D_8116_32D7_B1D0;
const SET_WIND_SPEED: u64 = 0x23FB_5660_2FF3_D27D;
const SET_WEATHER_TYPE: u64 = 0x01F6_A4A5_A6E8_B0E5;
const SKIP_RADIO_FORWARD: u64 = 0x71D1_63DA_9224_4226;

/// Verified player outfit hashes for Jason & Lucia (1.0.2.1 `PERSCHAR` outfit slots).
const PLAYER_OUTFITS: [u32; 6] = [
    0x9D26_590D, // Default
    0xD7DC_BFC1, // Outfit 2
    0xEBB9_51C3, // Outfit 3
    0x1116_FCCB, // Outfit 4
    0x3DB5_F65A, // Outfit 5
    0x765D_2DBE, // Outfit 6
];
const PERSCHAR_JASON: u32 = 0x072B_3FF4;
const PERSCHAR_LUCIA: u32 = 0xD058_819F;
const WEAPON_LOADOUT_DEFAULT: u32 = 0xAFEF_2A99;
const WEAPON_LOADOUT_TAG: u32 = 0x0665_32DD;
const AMMO_TYPES: [u32; 7] = [
    0x743D_4F54, // AMMO_PISTOL
    0x0D05_319F, // AMMO_RIFLE
    0x6C7D_23B8, // AMMO_SMG
    0x9008_3D3B, // AMMO_SHOTGUN
    0x4C98_087B, // AMMO_SNIPER
    0x6AA1_343F, // AMMO_MG
    0x6435_6159, // AMMO_REVOLVER
];

/// The most argument slots a native call passes.
const NATIVE_SLOTS: usize = 32;

/// A native's call context as its handler reads it ([`natives`]): the argument slots, where the results go, and the
/// argument count (a negative one sends the handler down its error block); room after it for fields some handlers
/// may use. After kylepelham/El1xr's `modmenu/natives.rs` (GPL-3.0).
#[repr(C)]
struct CallContext {
    args: *mut u64,
    ret: *mut u64,
    count: i32,
    rest: [u32; 23],
}

/// Argument or result slots, 16-byte aligned: a vector is four packed floats in two slots, which a handler may move
/// with aligned loads and stores.
#[repr(C, align(16))]
struct Slots([u64; NATIVE_SLOTS]);

/// Calls the native handler at `entry` with `args` (at most [`NATIVE_SLOTS`]); its first four result slots.
///
/// # Safety
/// `entry` is a native handler of the title ([`natives::scan`]), called on a title thread with the arguments that
/// native takes.
unsafe fn call_native(entry: usize, args: &[u64]) -> [u64; 4] {
    let mut slots = Slots([0; NATIVE_SLOTS]);
    let n = args.len().min(NATIVE_SLOTS);
    slots.0[..n].copy_from_slice(&args[..n]);
    let mut ret = Slots([0; NATIVE_SLOTS]);
    let mut context = CallContext { args: slots.0.as_mut_ptr(), ret: ret.0.as_mut_ptr(), count: n as i32, rest: [0; 23] };
    // SAFETY: the caller's contract: a handler, which takes one call context.
    let handler: unsafe extern "win64" fn(*mut CallContext) = unsafe { std::mem::transmute(entry) };
    // SAFETY: as above; the context and its slots live through the call.
    unsafe { handler(&mut context) };
    [ret.0[0], ret.0[1], ret.0[2], ret.0[3]]
}

/// Where a vehicle cheat's handler at `at` calls, if it is one: `sub rsp, 28h; mov rcx, imm64` (the model's key),
/// then `call rel32` (`code` from `at` on, 19 bytes or more).
fn spawn_call_target(code: &[u8], at: usize) -> Option<usize> {
    let code = code.get(..19)?;
    if code[..6] != [0x48, 0x83, 0xEC, 0x28, 0x48, 0xB9] || code[14] != 0xE8 {
        return None;
    }
    let rel = i32::from_le_bytes(code[15..19].try_into().ok()?);
    (at + 19).checked_add_signed(rel as isize)
}

/// The names the menu's weather choices are looked up by in the title's table of weather types (which holds
/// the hashes of its types' names, loaded from the title's data), in the order of the menu's list.
pub const WEATHER_NAMES: [&str; 9] = [
    "EXTRASUNNY",
    "CLEAR",
    "CLOUDS",
    "OVERCAST",
    "FOGGY",
    "RAIN",
    "THUNDER",
    "SMOG",
    "WINDY",
];

/// The menu's vehicle items, in the order of the title's nine vehicle cheats (7 to 15). Which vehicle each
/// cheat holds is not known: the labels are the menu's, the order is the table's.
const SPAWNS: [&str; 9] = [
    "spawn.sports",
    "spawn.super",
    "spawn.muscle",
    "spawn.suv",
    "spawn.offroad",
    "spawn.bike",
    "spawn.boat",
    "spawn.heli",
    "spawn.plane",
];
/// The title's cheat for health and armour, and the first of its vehicle cheats.
const CHEAT_HEALTH: u32 = 2;
const CHEAT_VEHICLES: u32 = 7;

/// Where an index is in a list of hashes.
fn index_of(hashes: &[u32], hash: u32) -> Option<usize> {
    hashes.iter().position(|h| *h == hash)
}

/// One command of `LUCIAS_GAME_ACTIONS_RUN`. A weather name is given back as text: only the running title has
/// the table it is looked up in.
#[derive(Debug, PartialEq)]
enum Command {
    Do(Request),
    WeatherNamed(String),
}

fn parse_command(text: &str) -> Result<Command, String> {
    let mut words = text.split_whitespace();
    let name = words.next().ok_or("an empty command")?;
    let rest: Vec<&str> = words.collect();
    let int = |i: usize| -> Result<i32, String> {
        let word = rest.get(i).ok_or_else(|| format!("{name}: a number is missing"))?;
        word.parse::<i32>().map_err(|_| format!("{name}: {word} is not a number"))
    };
    let float = |i: usize| -> Result<f32, String> {
        let word = rest.get(i).ok_or_else(|| format!("{name}: a number is missing"))?;
        word.parse::<f32>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("{name}: {word} is not a number"))
    };
    Ok(Command::Do(match name {
        "info" => Request::Info,
        "steady" => Request::Steady(u32::try_from(int(0)?).map_err(|_| "steady: 0, 30 or 40")?),
        "cheat" => Request::Cheat(u32::try_from(int(0)?).map_err(|_| "cheat: a number from 0 on")?),
        "wanted" => Request::Wanted(int(0)?),
        "time" => Request::Time {
            hour: int(0)?,
            minute: if rest.len() > 1 { int(1)? } else { 0 },
            second: if rest.len() > 2 { int(2)? } else { 0 },
        },
        "hours" => Request::Hours(int(0)?),
        "pause" => Request::ClockPaused(int(0)? != 0),
        "weather" => match rest.first().copied() {
            Some("free") => Request::WeatherFree,
            Some("freeze") => Request::WeatherFreeze,
            Some(word) => match word.parse::<u32>() {
                Ok(index) => Request::Weather(index),
                Err(_) => return Ok(Command::WeatherNamed(word.to_owned())),
            },
            None => return Err("weather: a type's number or name, or free".into()),
        },
        "nudge" => Request::Warp {
            to: [float(0)?, float(1)?, float(2)?],
            relative: true,
            frames: if rest.len() > 3 { int(3)?.clamp(1, 600) as u32 } else { 30 },
        },
        "spawn" => {
            let word = rest.first().ok_or("spawn: a model's name or 0x key")?;
            Request::Spawn(match word.strip_prefix("0x") {
                Some(hex) => u64::from_str_radix(hex, 16).map_err(|_| format!("spawn: {word} is not a key"))?,
                None => model_key(word),
            })
        }
        "god" => Request::God(int(0)? != 0),
        "teleport" => Request::Teleport { to: [float(0)?, float(1)?, float(2)?] },
        "lift" => Request::Lift(float(0)?),
        "wardrobe" => match rest.first().copied() {
            Some("strip") => Request::WardrobeStrip,
            Some("reset") => Request::WardrobeReset,
            Some("clean") => Request::WardrobeClean,
            Some("props") => Request::WardrobeProps,
            Some("preset") => Request::WardrobePreset(int(1)?.clamp(0, (PLAYER_OUTFITS.len() - 1) as i32) as usize),
            Some("remove") => Request::WardrobeRemoveKit(int(1)?.clamp(0, 63) as usize),
            _ => return Err("wardrobe: preset <0..5> | strip | reset | clean | props | remove <idx>".into()),
        },
        "weapons" => Request::WeaponsAll,
        "repair" => Request::VehicleRepair,
        "native" => {
            let slot = |word: &str| -> Result<u64, String> {
                match word.strip_prefix("0x") {
                    Some(hex) => u64::from_str_radix(hex, 16).ok(),
                    None => word.parse::<i64>().ok().map(|v| v as u64),
                }
                .ok_or_else(|| format!("native: {word} is not a number"))
            };
            let hash = rest.first().ok_or("native: a hash (0x...) and its arguments")?;
            if !hash.starts_with("0x") {
                return Err(format!("native: {hash} is not a 0x hash"));
            }
            let args = rest[1..].iter().map(|w| slot(w)).collect::<Result<Vec<u64>, String>>()?;
            if args.len() > NATIVE_SLOTS {
                return Err(format!("native: at most {NATIVE_SLOTS} arguments"));
            }
            Request::Native { hash: slot(hash)?, args }
        }
        _ => return Err(format!("{name}: not a command")),
    }))
}

/// `LUCIAS_GAME_ACTIONS_RUN`: `<seconds>:<command>` parts between `;`, in the order given.
fn parse_script(text: &str) -> Result<Vec<(f32, Command)>, String> {
    text.split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (at, command) = part.split_once(':').ok_or_else(|| format!("{part}: expected <seconds>:<command>"))?;
            let at = at.trim().parse::<f32>().ok().filter(|s| s.is_finite() && *s >= 0.0);
            Ok((at.ok_or_else(|| format!("{part}: the seconds do not read"))?, parse_command(command)?))
        })
        .collect()
}

fn valid_time(hour: i32, minute: i32, second: i32) -> bool {
    (0..24).contains(&hour) && (0..60).contains(&minute) && (0..60).contains(&second)
}

fn out_dir() -> PathBuf {
    std::env::temp_dir().join("lucias-actions")
}

/// A line for the console and the log file.
fn log(line: &str) {
    use std::io::Write as _;
    eprintln!("Lucias: game actions: {line}");
    let dir = out_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("log.txt")) {
        let _ = writeln!(file, "{line}");
    }
}

fn thread_id() -> u64 {
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    // SAFETY: a call without arguments or conditions.
    u64::from(unsafe { GetCurrentThreadId() })
}

/// The PC's local hour, minute and second.
fn local_time() -> (i32, i32, i32) {
    unsafe extern "system" {
        fn GetLocalTime(time: *mut [u16; 8]);
    }
    let mut time = [0u16; 8];
    // SAFETY: fills the eight words of a SYSTEMTIME.
    unsafe { GetLocalTime(&mut time) };
    (i32::from(time[4]), i32::from(time[5]), i32::from(time[6]))
}

fn read_u32(address: usize) -> Option<u32> {
    let mut b = [0u8; 4];
    mem::read(address, &mut b).then(|| u32::from_le_bytes(b))
}

/// Three floats at `address`, when they are numbers of a place in a world.
fn read_vector(address: usize) -> Option<[f32; 3]> {
    let b = mem::read_vec(address, 12)?;
    let v: [f32; 3] = std::array::from_fn(|i| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()));
    v.iter().all(|c| c.is_finite() && c.abs() < 1.0e6).then_some(v)
}

/// What the weather state holds.
struct Weather {
    hashes: Vec<u32>,
    prev: u32,
    next: u32,
    forced: u32,
}

const CHEAT_SITES: &[Site] = &[Site::CheatDispatch, Site::CheatTable, Site::PlayerPed];
const WANTED_SITES: &[Site] = &[Site::WantedSet, Site::WantedGet, Site::WantedLevelAt, Site::PlayerPed];
const CLOCK_SITES: &[Site] = &[Site::ClockSet, Site::ClockTime];
const PAUSE_SITES: &[Site] = &[Site::ClockPaused];
const WEATHER_SITES: &[Site] = &[
    Site::WeatherForce,
    Site::WeatherClear,
    Site::Weather,
    Site::WeatherPrev,
    Site::WeatherNext,
    Site::WeatherForced,
    Site::WeatherTypes,
];

impl Game {
    /// The site's address in this run.
    fn at(&self, site: Site) -> Option<usize> {
        self.sites.get(site).map(|rva| self.base + rva)
    }

    /// The player's ped, when there is one.
    fn ped(&self) -> Option<usize> {
        let ped = mem::read_u64(self.at(Site::PlayerPed)?)? as usize;
        (ped > 0x10000).then_some(ped)
    }

    fn position(&self) -> Option<[f32; 3]> {
        read_vector(self.ped()? + places::ENTITY_POSITION_AT)
    }

    fn forward(&self) -> Option<[f32; 3]> {
        read_vector(self.ped()? + places::ENTITY_FORWARD_AT)
    }

    /// Hour, minute, second.
    fn clock(&self) -> Option<(i32, i32, i32)> {
        let b = mem::read_vec(self.at(Site::ClockTime)?, 12)?;
        let n = |i: usize| i32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        valid_time(n(0), n(1), n(2)).then(|| (n(0), n(1), n(2)))
    }

    fn weather(&self) -> Option<Weather> {
        let count = read_u32(self.at(Site::Weather)?)? as usize;
        let types = mem::read_u64(self.at(Site::WeatherTypes)?)? as usize;
        // A table that is not loaded yet, or is not one.
        if count == 0 || count > 256 || types < 0x10000 {
            return None;
        }
        let hashes = (0..count)
            .map(|i| read_u32(types + i * places::WEATHER_TYPE_STRIDE))
            .collect::<Option<Vec<u32>>>()?;
        Some(Weather {
            hashes,
            prev: read_u32(self.at(Site::WeatherPrev)?)?,
            next: read_u32(self.at(Site::WeatherNext)?)?,
            forced: read_u32(self.at(Site::WeatherForced)?)?,
        })
    }

    /// Whether what `sites` name was found and the title's update runs.
    fn ready(&self, sites: &[Site], needs_player: bool) -> Result<(), String> {
        if BROKEN.load(Ordering::Relaxed) {
            return Err("Stopped: the runtime's own work in the title failed once (see the log).".into());
        }
        if !self.sites.has(sites) {
            return Err("Not in this executable: the title's code for it was not found (another build).".into());
        }
        if FRAMES.load(Ordering::Relaxed) == 0 {
            return Err("Not yet: the title's update has not run (still loading).".into());
        }
        if needs_player && self.ped().is_none() {
            return Err("Not yet: there is no player in the world.".into());
        }
        Ok(())
    }

    /// The wanted level of the ped at `ped`.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn wanted_level(&self, ped: usize) -> Option<i32> {
        let get: unsafe extern "win64" fn(u32) -> usize =
            // SAFETY: the address of the title's function, found by its pattern.
            unsafe { std::mem::transmute(self.at(Site::WantedGet)?) };
        let id = read_u32(ped + places::ENTITY_ID_AT)?;
        // SAFETY: the title's own lookup, called as the title's wanted-level function calls it.
        let state = unsafe { get(id) };
        if state < 0x10000 {
            return None;
        }
        read_u32(state + self.sites.get(Site::WantedLevelAt)?).map(|level| level as i32)
    }

    /// Does one request.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn perform(&self, request: &Request, frame: u64) -> Result<String, String> {
        let missing = "the title's code for it was not found";
        match *request {
            Request::Cheat(number) => {
                if number >= places::CHEATS {
                    return Err(format!("cheat {number}: the title's table has {} cheats", places::CHEATS));
                }
                let (Some(dispatch), Some(table)) = (self.at(Site::CheatDispatch), self.at(Site::CheatTable)) else {
                    return Err(missing.into());
                };
                // The table's entry is a function of the title, or the table is not what it was taken for.
                let handler = mem::read_u64(table + number as usize * 8).unwrap_or(0) as usize;
                if !(self.base..self.base + self.size).contains(&handler) {
                    return Err(format!("cheat {number}: the table's entry is not code of the title"));
                }
                let dispatch: unsafe extern "win64" fn(*const u32) =
                    // SAFETY: the address of the title's dispatcher, found by its pattern.
                    unsafe { std::mem::transmute(dispatch) };
                // SAFETY: what the title does with a typed cheat: the dispatcher with the cheat's number.
                unsafe { dispatch(&number) };
                Ok(format!("cheat {number} run by the title"))
            }
            Request::Wanted(level) => {
                let level = level.clamp(0, 6);
                let ped = self.ped().ok_or("no player")?;
                let Some(set) = self.at(Site::WantedSet) else { return Err(missing.into()) };
                // SAFETY: forwarded from this function's contract.
                let now = unsafe { self.wanted_level(ped) }.ok_or("the player has no wanted state")?;
                if now == level {
                    return Ok(format!("wanted level already {level}"));
                }
                let set: unsafe extern "win64" fn(usize, i32, u32, u32, u32) =
                    // SAFETY: the address of the title's function, found by its pattern.
                    unsafe { std::mem::transmute(set) };
                // The flags the title's own two cheats pass: (0, 1, 1) to raise, (1, 1, 1) to lower.
                // SAFETY: the title's function with the player's ped, as its cheats call it.
                unsafe { set(ped, level, u32::from(level < now), 1, 1) };
                // Cleared, the HUD kept its stars (run d179): the native that resets the ped's wanted state too.
                if level == 0 && self.natives.find(CLEAR_PLAYER_WANTED_LEVEL).is_some() {
                    // SAFETY: forwarded from this function's contract; PLAYER_PED_ID takes no arguments, and
                    // CLEAR_PLAYER_WANTED_LEVEL the reference's two slots.
                    if let Ok(me) = unsafe { self.native(PLAYER_PED_ID, &[]) }
                        && me[0] != 0
                    {
                        let _ = unsafe { self.native(CLEAR_PLAYER_WANTED_LEVEL, &[me[0], me[1]]) };
                    }
                }
                // SAFETY: forwarded from this function's contract.
                let after = unsafe { self.wanted_level(ped) }.unwrap_or(-1);
                // A raise is a crime event the title's police take in a moment later (the setter
                // queues it, `sub_7FF6A6947480` in the 1.0.2.1 image): read at once it is still the
                // old level. Shown read so, the menu said 0 and players asked again and again
                // (2026-12-04). Shown as asked; the next looks ([`SAMPLE`]) read the title's.
                // Test of 2026-12-05 outdoors: asked 2, read 0 at once and 2 fifteen seconds later.
                // In a safehouse the title gives no wanted level at all, its own cheat neither.
                let pending = level > now && after < level;
                WANTED.store(if pending { level } else { after }, Ordering::Relaxed);
                WANTED_ASKED.store(level, Ordering::Relaxed);
                WANTED_PENDING_UNTIL.store(if pending { frame + WANTED_PENDING_UPDATES } else { 0 }, Ordering::Relaxed);
                SAMPLE.store(true, Ordering::Relaxed);
                if pending {
                    Ok(format!("wanted level {now} -> {level} asked; the title applies it in a moment (not inside a safehouse)"))
                } else {
                    Ok(format!("wanted level {now} -> {level} asked, now {after}"))
                }
            }
            Request::Time { hour, minute, second } => {
                if !valid_time(hour, minute, second) {
                    return Err(format!("{hour}:{minute}:{second} is not a time of day"));
                }
                let Some(set) = self.at(Site::ClockSet) else { return Err(missing.into()) };
                let before = self.clock();
                let set: unsafe extern "win64" fn(i32, i32, i32) =
                    // SAFETY: the address of the title's function, found by its pattern.
                    unsafe { std::mem::transmute(set) };
                // SAFETY: the title's own setter of the time of day, three numbers in range.
                unsafe { set(hour, minute, second) };
                Ok(format!("time {before:?} -> {:?}", self.clock()))
            }
            Request::Hour(hour) => {
                let (_, minute, _) = self.clock().ok_or("the clock does not read")?;
                // SAFETY: forwarded from this function's contract.
                unsafe { self.perform(&Request::Time { hour, minute, second: 0 }, frame) }
            }
            Request::Hours(by) => {
                let (hour, minute, second) = self.clock().ok_or("the clock does not read")?;
                let hour = (hour + by).rem_euclid(24);
                // SAFETY: forwarded from this function's contract.
                unsafe { self.perform(&Request::Time { hour, minute, second }, frame) }
            }
            Request::ClockPaused(paused) => {
                let at = self.at(Site::ClockPaused).ok_or(missing)?;
                // The title's own setter is this one store.
                if !mem::write(at, &[u8::from(paused)]) {
                    return Err("the clock's switch could not be written".into());
                }
                Ok(format!("clock {}", if paused { "stopped" } else { "running" }))
            }
            Request::Weather(index) => {
                let weather = self.weather().ok_or("the weather table does not read")?;
                if index as usize >= weather.hashes.len() {
                    return Err(format!("weather {index}: the title has {} types", weather.hashes.len()));
                }
                let Some(force) = self.at(Site::WeatherForce) else { return Err(missing.into()) };
                let force: unsafe extern "win64" fn(u32, u32) =
                    // SAFETY: the address of the title's function, found by its pattern.
                    unsafe { std::mem::transmute(force) };
                // SAFETY: the title's own function, with a type index below its count and no flag.
                unsafe { force(index, 0) };
                let after = self.weather().map(|w| (w.prev, w.next, w.forced as i32));
                Ok(format!("weather type {index} forced (was {} -> {}), now {after:?}", weather.prev, weather.next))
            }
            Request::WeatherFreeze => {
                let weather = self.weather().ok_or("the weather table does not read")?;
                // SAFETY: forwarded from this function's contract.
                unsafe { self.perform(&Request::Weather(weather.next), frame) }
            }
            Request::WeatherFree => {
                let Some(clear) = self.at(Site::WeatherClear) else { return Err(missing.into()) };
                let clear: unsafe extern "win64" fn() =
                    // SAFETY: the address of the title's function, found by its pattern.
                    unsafe { std::mem::transmute(clear) };
                // SAFETY: the title's own function, which takes nothing.
                unsafe { clear() };
                Ok("weather runs again".into())
            }
            Request::Warp { to, relative, frames } => {
                if !warp_allowed() {
                    return Err("moving the ped is an experiment: LUCIAS_GAME_ACTIONS_WARP=1 allows it".into());
                }
                let here = self.position().ok_or("no player")?;
                let to = if relative { [here[0] + to[0], here[1] + to[1], here[2] + to[2]] } else { to };
                *WARP.lock().unwrap_or_else(|e| e.into_inner()) = Some((to, frames.max(1)));
                Ok(format!("ped at {here:?}: its position is written as {to:?} for {frames} frames"))
            }
            Request::Spawn(key) => {
                self.ped().ok_or("no player")?;
                let spawn = self.spawn_function()?;
                let call: unsafe extern "win64" fn(u64) =
                    // SAFETY: the function the title's vehicle cheats call, taken from their code.
                    unsafe { std::mem::transmute(spawn) };
                // SAFETY: what the title's vehicle cheats do on this thread: the spawn with a model's key.
                unsafe { call(key) };
                Ok(format!("vehicle {key:#018x} asked of the title's spawn (+{:#x})", spawn - self.base))
            }
            Request::God(on) => {
                GOD.store(on, Ordering::Relaxed);
                GOD_AT.store(frame, Ordering::Relaxed);
                // SAFETY: forwarded from this function's contract; PLAYER_PED_ID takes no arguments.
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] == 0 {
                    return Err("no player reference".into());
                }
                // SAFETY: as above; SET_ENTITY_INVINCIBLE with the reference's two slots and on or off.
                unsafe { self.native(SET_ENTITY_INVINCIBLE, &[me[0], me[1], u64::from(on)]) }?;
                Ok(format!("god mode {} (the player's reference {:#x} {:#x})", if on { "on" } else { "off" }, me[0], me[1]))
            }
            Request::AddCash(delta) => {
                if self.natives.find(GET_PED_MONEY).is_some()
                    && self.natives.find(SET_PED_MONEY).is_some()
                    && let Ok(me) = unsafe { self.native(PLAYER_PED_ID, &[]) }
                    && me[0] != 0
                    && let Ok(out) = unsafe { self.native(GET_PED_MONEY, &[me[0], me[1]]) }
                {
                    let cur = out[0] as i32;
                    let next = cur.saturating_add(delta).max(0);
                    unsafe { self.native(SET_PED_MONEY, &[me[0], me[1], u64::from(next as u32)]) }?;
                    return Ok(format!("ped money {cur} -> {next} (+{delta})"));
                }
                let mut updated = 0usize;
                for stat in ["SP0_TOTAL_CASH", "SP1_TOTAL_CASH"] {
                    let hash = u64::from(joaat(stat));
                    let mut cur: i32 = 0;
                    // SAFETY: forwarded from contract; STAT_GET_INT(hash, &out, -1).
                    let ok = unsafe { self.native(STAT_GET_INT, &[hash, (&raw mut cur) as u64, u64::MAX]) };
                    if ok.is_ok() {
                        let next = cur.saturating_add(delta);
                        // SAFETY: as above; STAT_SET_INT(hash, value, true).
                        if unsafe { self.native(STAT_SET_INT, &[hash, u64::from(next as u32), 1]) }.is_ok() {
                            updated += 1;
                        }
                    }
                }
                if updated == 0 {
                    return Err("cash natives did not succeed".into());
                }
                Ok(Some(format!("Added ${delta} ({updated} character cash stats updated)."))
                    .unwrap())
            }
            Request::TeleportWaypoint => {
                // SAFETY: forwarded from this function's contract; IS_WAYPOINT_ACTIVE takes no args.
                let active = unsafe { self.native(IS_WAYPOINT_ACTIVE, &[]) }?;
                if (active[0] & 0xFF) == 0 {
                    return Err("no waypoint set on the map".into());
                }
                // SAFETY: _GET_WAYPOINT_COORDS takes no args and returns Vec3 in slots 0..2.
                let out = unsafe { self.native(GET_WAYPOINT_COORDS, &[]) }?;
                let mut to = [out[0] as u32, (out[0] >> 32) as u32, out[1] as u32].map(f32::from_bits);
                if to[2].abs() < 0.5 && self.natives.find(GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD).is_some() {
                    let [x, y, z] = [to[0], to[1], 500.0_f32].map(f32::to_bits);
                    let probe = [u64::from(x) | u64::from(y) << 32, u64::from(z)];
                    let mut ground = [0.0_f32; 4];
                    let mut normal = [0.0_f32; 4];
                    // SAFETY: ground and normal point to writable 16-byte Vec3 buffers.
                    if let Ok(found) = unsafe {
                        self.native(
                            GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD,
                            &[probe[0], probe[1], (&raw mut ground) as u64, (&raw mut normal) as u64],
                        )
                    } && (found[0] & 0xFF) != 0
                        && ground[0].is_finite()
                    {
                        to[2] = ground[0] + 1.5;
                    } else {
                        to[2] = 150.0;
                    }
                }
                // SAFETY: forwarded from this function's contract.
                unsafe { self.perform(&Request::Teleport { to }, frame) }
            }
            Request::Invisible(on) => {
                INVISIBLE.store(on, Ordering::Relaxed);
                // SAFETY: forwarded from this function's contract.
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] == 0 {
                    return Err("no player reference".into());
                }
                // SAFETY: SET_ENTITY_VISIBLE(entity[0], entity[1], visible).
                unsafe { self.native(SET_ENTITY_VISIBLE, &[me[0], me[1], u64::from(!on)]) }?;
                Ok(format!("invisible {}", if on { "on" } else { "off" }))
            }
            Request::NoRagdoll(on) => {
                NO_RAGDOLL.store(on, Ordering::Relaxed);
                // SAFETY: forwarded from this function's contract.
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] == 0 {
                    return Err("no player reference".into());
                }
                // SAFETY: SET_PED_CAN_RAGDOLL(ped[0], ped[1], can_ragdoll).
                unsafe { self.native(SET_PED_CAN_RAGDOLL, &[me[0], me[1], u64::from(!on)]) }?;
                if self.natives.find(SET_PED_CAN_RAGDOLL_FROM_PLAYER_IMPACT).is_some() {
                    let _ = unsafe {
                        self.native(SET_PED_CAN_RAGDOLL_FROM_PLAYER_IMPACT, &[me[0], me[1], u64::from(!on)])
                    };
                }
                Ok(format!("no ragdoll {}", if on { "on" } else { "off" }))
            }
            Request::DiscoverMap => {
                let Some(fow_ptr_addr) = self.at(Site::FogOfWar) else {
                    return Err(missing.into());
                };
                let mgr = mem::read_u64(fow_ptr_addr).unwrap_or(0) as usize;
                if mgr == 0 {
                    return Err("fog-of-war manager is not initialized yet".into());
                }
                let buckets = mem::read_u64(mgr + 0x120).unwrap_or(0) as usize;
                let count = read_u32(mgr + 0x128).unwrap_or(0) as usize;
                if buckets == 0 || count == 0 {
                    return Err("fog-of-war tile table is empty".into());
                }
                let mut revealed = 0usize;
                for i in 0..count.min(65_536) {
                    let mut node = mem::read_u64(buckets + i * 8).unwrap_or(0) as usize;
                    let mut steps = 0usize;
                    while node != 0 && steps < 1024 {
                        let tile = mem::read_u64(node + 8).unwrap_or(0) as usize;
                        if tile != 0 && mem::write(tile + 216, &[1u8, 1u8]) {
                            revealed += 1;
                        }
                        node = mem::read_u64(node + 16).unwrap_or(0) as usize;
                        steps += 1;
                    }
                }
                Ok(format!("discovered {revealed} map tiles across {count} buckets"))
            }
            Request::WardrobePreset(idx) => {
                let outfit = PLAYER_OUTFITS[idx.min(PLAYER_OUTFITS.len() - 1)];
                let mut applied = 0usize;
                if self.natives.find(SET_ACTIVE_PERSCHAR_OUTFIT_HASH).is_some() {
                    for pc in [PERSCHAR_JASON, PERSCHAR_LUCIA] {
                        // Scripts write both stored (true) and active (false) slots to refresh the ped.
                        let _ = unsafe {
                            self.native(SET_ACTIVE_PERSCHAR_OUTFIT_HASH, &[u64::from(pc), u64::from(outfit), 1])
                        };
                        let _ = unsafe {
                            self.native(SET_ACTIVE_PERSCHAR_OUTFIT_HASH, &[u64::from(pc), u64::from(outfit), 0])
                        };
                        applied += 1;
                    }
                }
                if self.natives.find(SET_PRESET_OUTFIT_FOR_PED).is_some()
                    && let Ok(me) = unsafe { self.native(PLAYER_PED_ID, &[]) }
                    && me[0] != 0
                {
                    let _ = unsafe { self.native(SET_PRESET_OUTFIT_FOR_PED, &[me[0], me[1], u64::from(outfit)]) };
                    applied += 1;
                }
                if applied == 0 {
                    return Err("outfit natives not found in this build".into());
                }
                Ok(format!("wardrobe: applied outfit preset #{} ({outfit:#010x})", idx + 1))
            }
            Request::WardrobeReset => {
                let outfit = PLAYER_OUTFITS[0];
                if self.natives.find(SET_ACTIVE_PERSCHAR_OUTFIT_HASH).is_some() {
                    for pc in [PERSCHAR_JASON, PERSCHAR_LUCIA] {
                        let _ = unsafe {
                            self.native(SET_ACTIVE_PERSCHAR_OUTFIT_HASH, &[u64::from(pc), u64::from(outfit), 1])
                        };
                        let _ = unsafe {
                            self.native(SET_ACTIVE_PERSCHAR_OUTFIT_HASH, &[u64::from(pc), u64::from(outfit), 0])
                        };
                    }
                }
                if let Ok(me) = unsafe { self.native(PLAYER_PED_ID, &[]) }
                    && me[0] != 0
                {
                    if self.natives.find(RESET_ALL_PED_PROPS_VISIBILITY).is_some() {
                        let _ = unsafe { self.native(RESET_ALL_PED_PROPS_VISIBILITY, &[me[0], me[1]]) };
                    }
                    if self.natives.find(SET_PRESET_OUTFIT_FOR_PED).is_some() {
                        let _ = unsafe { self.native(SET_PRESET_OUTFIT_FOR_PED, &[me[0], me[1], u64::from(outfit)]) };
                    }
                }
                Ok("wardrobe: restored default outfit & prop visibility".into())
            }
            Request::WardrobeStrip => {
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] == 0 {
                    return Err("no player reference".into());
                }
                // Note: GET_EQUIPPED_ITEM_KIT_DATA_FOR_PED allocates a managed C# array and faults
                // outside a script fiber. Use only pure C++ natives here.
                let mut actions = 0usize;
                if self.natives.find(REMOVE_PED_RESTRICTED_OUTFIT_ITEMS).is_some() {
                    let _ = unsafe { self.native(REMOVE_PED_RESTRICTED_OUTFIT_ITEMS, &[me[0], me[1]]) };
                    actions += 1;
                }
                if self.natives.find(KNOCK_OFF_PED_PROP).is_some() {
                    let _ = unsafe { self.native(KNOCK_OFF_PED_PROP, &[me[0], me[1], 1, 1, 1, 1]) };
                    actions += 1;
                }
                if self.natives.find(REQUEST_PED_ALL_PROPS_VISIBILITY).is_some() {
                    let _ = unsafe { self.native(REQUEST_PED_ALL_PROPS_VISIBILITY, &[me[0], me[1], 0]) };
                    actions += 1;
                }
                if actions == 0 {
                    return Err("wardrobe strip natives not found in this build".into());
                }
                Ok("wardrobe: removed restricted outfit items & cleared hats/props".into())
            }
            Request::WardrobeProps => {
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] == 0 {
                    return Err("no player reference".into());
                }
                if self.natives.find(KNOCK_OFF_PED_PROP).is_some() {
                    let _ = unsafe { self.native(KNOCK_OFF_PED_PROP, &[me[0], me[1], 1, 1, 1, 1]) };
                }
                if self.natives.find(REQUEST_PED_ALL_PROPS_VISIBILITY).is_some() {
                    let _ = unsafe { self.native(REQUEST_PED_ALL_PROPS_VISIBILITY, &[me[0], me[1], 0]) };
                }
                Ok("wardrobe: knocked off hat & props".into())
            }
            Request::WardrobeClean => {
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] == 0 {
                    return Err("no player reference".into());
                }
                if self.natives.find(CLEAR_PED_BLOOD_DAMAGE).is_some() {
                    let _ = unsafe { self.native(CLEAR_PED_BLOOD_DAMAGE, &[me[0], me[1]]) };
                }
                if self.natives.find(CLEAR_PED_WETNESS).is_some() {
                    let _ = unsafe { self.native(CLEAR_PED_WETNESS, &[me[0], me[1]]) };
                }
                if self.natives.find(SET_OUTFIT_DIRT_LEVEL).is_some() {
                    let _ = unsafe { self.native(SET_OUTFIT_DIRT_LEVEL, &[me[0], me[1], u64::from(0.0f32.to_bits())]) };
                }
                if self.natives.find(SET_OUTFIT_WETNESS_LEVEL).is_some() {
                    let _ = unsafe { self.native(SET_OUTFIT_WETNESS_LEVEL, &[me[0], me[1], u64::from(0.0f32.to_bits())]) };
                }
                Ok("wardrobe: cleaned blood, wetness and dirt".into())
            }
            Request::WardrobeWet(level) => {
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] == 0 {
                    return Err("no player reference".into());
                }
                unsafe { self.native(SET_OUTFIT_WETNESS_LEVEL, &[me[0], me[1], u64::from(level.clamp(0.0, 1.0).to_bits())]) }?;
                Ok(format!("wardrobe: outfit wetness set to {:.1}", level.clamp(0.0, 1.0)))
            }
            Request::WardrobeSweat(level) => {
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] == 0 {
                    return Err("no player reference".into());
                }
                unsafe { self.native(SET_PED_SWEAT, &[me[0], me[1], u64::from(level.clamp(0.0, 100.0).to_bits())]) }?;
                Ok(format!("wardrobe: sweat set to {:.0}", level.clamp(0.0, 100.0)))
            }
            Request::WardrobeAlpha(alpha) => {
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] == 0 {
                    return Err("no player reference".into());
                }
                let a = alpha.clamp(0, 255);
                unsafe { self.native(SET_ENTITY_ALPHA, &[me[0], me[1], u64::from(a as u32), 0]) }?;
                Ok(format!("wardrobe: opacity set to {a}"))
            }
            Request::WardrobeRemoveKit(idx) => {
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] == 0 {
                    return Err("no player reference".into());
                }
                // Safe native-only category/kit removal without managed script-array allocation.
                const KNOWN_CLOTHING_TAGS: [&str; 12] = [
                    "hats", "glasses", "shirts", "jackets", "pants", "shorts",
                    "shoes", "necklaces", "watches", "gloves", "bags", "masks",
                ];
                let tag = KNOWN_CLOTHING_TAGS[idx % KNOWN_CLOTHING_TAGS.len()];
                let hash = joaat(tag);
                if self.natives.find(REMOVE_OUTFIT_KIT_FROM_PED).is_some() {
                    let _ = unsafe { self.native(REMOVE_OUTFIT_KIT_FROM_PED, &[me[0], me[1], u64::from(hash)]) };
                }
                if self.natives.find(KNOCK_OFF_PED_PROP).is_some() && (tag == "hats" || tag == "glasses") {
                    let _ = unsafe { self.native(KNOCK_OFF_PED_PROP, &[me[0], me[1], 1, 1, 1, 1]) };
                }
                Ok(format!("wardrobe: requested removal of '{tag}' ({hash:#010x})"))
            }
            Request::VehicleRepair => {
                let veh = unsafe { self.current_vehicle() }.ok_or("not in a vehicle")?;
                if self.natives.find(SET_VEHICLE_FIXED).is_some() {
                    let _ = unsafe { self.native(SET_VEHICLE_FIXED, &[veh[0], veh[1]]) };
                }
                let full = u64::from(1.0f32.to_bits());
                for h in [SET_VEHICLE_ENGINE_HEALTH, SET_VEHICLE_BODY_HEALTH, SET_VEHICLE_PETROL_TANK_HEALTH] {
                    if self.natives.find(h).is_some() {
                        let _ = unsafe { self.native(h, &[veh[0], veh[1], full]) };
                    }
                }
                Ok("vehicle repaired".into())
            }
            Request::VehicleClean => {
                let veh = unsafe { self.current_vehicle() }.ok_or("not in a vehicle")?;
                unsafe { self.native(SET_VEHICLE_DIRT_LEVEL, &[veh[0], veh[1], u64::from(0.0f32.to_bits())]) }?;
                Ok("vehicle washed".into())
            }
            Request::VehicleFlip => {
                let veh = unsafe { self.current_vehicle() }.ok_or("not in a vehicle")?;
                unsafe { self.native(SET_VEHICLE_ON_GROUND_PROPERLY, &[veh[0], veh[1], 1, 0, 0]) }?;
                Ok("vehicle set upright".into())
            }
            Request::VehicleGod(on) => {
                VEH_GOD.store(on, Ordering::Relaxed);
                if let Some(veh) = unsafe { self.current_vehicle() } {
                    let _ = unsafe { self.native(SET_ENTITY_INVINCIBLE, &[veh[0], veh[1], u64::from(on)]) };
                    if self.natives.find(SET_VEHICLE_STRONG).is_some() {
                        let _ = unsafe { self.native(SET_VEHICLE_STRONG, &[veh[0], veh[1], u64::from(on)]) };
                    }
                    if self.natives.find(SET_VEHICLE_TYRES_CAN_BURST).is_some() {
                        let _ = unsafe { self.native(SET_VEHICLE_TYRES_CAN_BURST, &[veh[0], veh[1], u64::from(!on)]) };
                    }
                    if self.natives.find(SET_VEHICLE_CAN_BE_VISIBLY_DAMAGED).is_some() {
                        let _ = unsafe {
                            self.native(SET_VEHICLE_CAN_BE_VISIBLY_DAMAGED, &[veh[0], veh[1], u64::from(!on)])
                        };
                    }
                }
                Ok(format!("vehicle god {}", if on { "on" } else { "off" }))
            }
            Request::VehicleBoost(on) => {
                VEH_BOOST.store(on, Ordering::Relaxed);
                if let Some(veh) = unsafe { self.current_vehicle() } {
                    if self.natives.find(MODIFY_VEHICLE_TOP_SPEED).is_some() {
                        let boost = if on { 100.0f32 } else { 0.0f32 };
                        let _ = unsafe { self.native(MODIFY_VEHICLE_TOP_SPEED, &[veh[0], veh[1], u64::from(boost.to_bits())]) };
                    }
                    if on && self.natives.find(SET_VEHICLE_FORWARD_SPEED).is_some() {
                        let _ = unsafe {
                            self.native(SET_VEHICLE_FORWARD_SPEED, &[veh[0], veh[1], u64::from(40.0f32.to_bits()), 0])
                        };
                    }
                }
                Ok(format!("vehicle boost {}", if on { "on" } else { "off" }))
            }
            Request::VehicleSeatbelt(on) => {
                VEH_SEATBELT.store(on, Ordering::Relaxed);
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] != 0 && self.natives.find(SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE).is_some() {
                    let _ = unsafe {
                        self.native(SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE, &[me[0], me[1], u64::from(on)])
                    };
                }
                Ok(format!("seatbelt {}", if on { "on" } else { "off" }))
            }
            Request::VehiclePaint => {
                let veh = unsafe { self.current_vehicle() }.ok_or("not in a vehicle")?;
                let step = PAINT_CYCLE.fetch_add(1, Ordering::Relaxed);
                if self.natives.find(SET_VEHICLE_DIRT_LEVEL).is_some() {
                    let _ = unsafe { self.native(SET_VEHICLE_DIRT_LEVEL, &[veh[0], veh[1], u64::from(0.0f32.to_bits())]) };
                }
                if self.natives.find(APPLY_VEHICLE_PRESET_BY_HASH).is_some() {
                    let presets = [0x9D26_590Du32, 0xAFEF_2A99, 0xE4DF_46D5, 0x0665_32DD];
                    let p = presets[(step as usize) % presets.len()];
                    let _ = unsafe { self.native(APPLY_VEHICLE_PRESET_BY_HASH, &[veh[0], veh[1], u64::from(p)]) };
                }
                Ok("applied vehicle finish / wash".into())
            }
            Request::WeaponsAll => {
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] == 0 {
                    return Err("no player reference".into());
                }
                if self.natives.find(GIVE_WEAPON_COLLECTION_TO_PED).is_some() {
                    let _ = unsafe {
                        self.native(
                            GIVE_WEAPON_COLLECTION_TO_PED,
                            &[me[0], me[1], u64::from(WEAPON_LOADOUT_DEFAULT), u64::from(WEAPON_LOADOUT_TAG)],
                        )
                    };
                }
                if self.natives.find(SET_PED_AMMO_BY_TYPE).is_some() {
                    for ammo in AMMO_TYPES {
                        let _ = unsafe {
                            self.native(SET_PED_AMMO_BY_TYPE, &[me[0], me[1], u64::from(ammo), 9999, 0])
                        };
                    }
                }
                if self.natives.find(REFILL_AMMO_IN_CURRENT_PED_WEAPON).is_some() {
                    let _ = unsafe { self.native(REFILL_AMMO_IN_CURRENT_PED_WEAPON, &[me[0], me[1]]) };
                }
                Ok("gave weapon collection & refilled all ammo".into())
            }
            Request::WeaponsRemove => {
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] == 0 {
                    return Err("no player reference".into());
                }
                if self.natives.find(REMOVE_ALL_PED_AMMO).is_some() {
                    let _ = unsafe { self.native(REMOVE_ALL_PED_AMMO, &[me[0], me[1]]) };
                }
                if self.natives.find(MAKE_PED_DROP_WEAPON).is_some() {
                    let _ = unsafe { self.native(MAKE_PED_DROP_WEAPON, &[me[0], me[1], 1, 0, 0, 0]) };
                }
                if self.natives.find(HIDE_PED_WEAPONS).is_some() {
                    let _ = unsafe { self.native(HIDE_PED_WEAPONS, &[me[0], me[1], 2, 1]) };
                }
                Ok("cleared / holstered weapons".into())
            }
            Request::WeaponsNoReload(on) => {
                NO_RELOAD.store(on, Ordering::Relaxed);
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] != 0 && self.natives.find(SET_PED_INFINITE_AMMO_CLIP).is_some() {
                    let _ = unsafe { self.native(SET_PED_INFINITE_AMMO_CLIP, &[me[0], me[1], u64::from(on)]) };
                }
                Ok(format!("no reload {}", if on { "on" } else { "off" }))
            }
            Request::MoonGravity(on) => {
                MOON_GRAVITY.store(on, Ordering::Relaxed);
                if self.natives.find(SET_GRAVITY_LEVEL).is_some() {
                    let _ = unsafe { self.native(SET_GRAVITY_LEVEL, &[u64::from(on)]) };
                }
                if let Ok(me) = unsafe { self.native(PLAYER_PED_ID, &[]) }
                    && me[0] != 0
                    && self.natives.find(SET_PED_GRAVITY).is_some()
                {
                    let _ = unsafe { self.native(SET_PED_GRAVITY, &[me[0], me[1], u64::from(!on)]) };
                }
                if let Some(veh) = unsafe { self.current_vehicle() }
                    && self.natives.find(SET_VEHICLE_GRAVITY).is_some()
                {
                    let _ = unsafe { self.native(SET_VEHICLE_GRAVITY, &[veh[0], veh[1], u64::from(!on)]) };
                }
                Ok(format!("moon gravity {}", if on { "on" } else { "off" }))
            }
            Request::NoPolice(on) => {
                NO_POLICE.store(on, Ordering::Relaxed);
                if self.natives.find(SET_CREATE_RANDOM_COPS).is_some() {
                    let _ = unsafe { self.native(SET_CREATE_RANDOM_COPS, &[u64::from(!on)]) };
                }
                Ok(format!("no random police {}", if on { "on" } else { "off" }))
            }
            Request::Blackout(on) => {
                BLACKOUT.store(on, Ordering::Relaxed);
                if self.natives.find(DISABLE_FAR_ARTIFICIAL_LIGHTS).is_some() {
                    let _ = unsafe { self.native(DISABLE_FAR_ARTIFICIAL_LIGHTS, &[u64::from(on)]) };
                }
                Ok(format!("blackout {}", if on { "on" } else { "off" }))
            }
            Request::StrongWind(on) => {
                STRONG_WIND.store(on, Ordering::Relaxed);
                if self.natives.find(SET_WIND_SPEED).is_some() {
                    let spd = if on { 30.0f32 } else { 1.0f32 };
                    let _ = unsafe { self.native(SET_WIND_SPEED, &[u64::from(spd.to_bits())]) };
                }
                if self.natives.find(SET_WEATHER_TYPE).is_some() {
                    let wh = if on { 0x320D_0951u32 } else { 0x614A_1F91u32 }; // HURRICANE / SUNNY
                    let _ = unsafe { self.native(SET_WEATHER_TYPE, &[u64::from(wh), 1, 1, 0, 0, 0, 1]) };
                }
                Ok(format!("strong wind {}", if on { "on" } else { "off" }))
            }
            Request::Noiseless(on) => {
                NOISELESS.store(on, Ordering::Relaxed);
                if let Ok(me) = unsafe { self.native(PLAYER_PED_ID, &[]) }
                    && me[0] != 0
                {
                    if self.natives.find(SET_EVERYONE_IGNORE_PLAYER).is_some() {
                        let _ = unsafe { self.native(SET_EVERYONE_IGNORE_PLAYER, &[me[0], me[1], u64::from(on)]) };
                    }
                    if self.natives.find(SET_POLICE_IGNORE_PLAYER).is_some() {
                        let _ = unsafe { self.native(SET_POLICE_IGNORE_PLAYER, &[me[0], me[1], u64::from(on)]) };
                    }
                }
                Ok(format!("noiseless / ignored {}", if on { "on" } else { "off" }))
            }
            Request::RadioOff(on) => {
                RADIO_OFF.store(on, Ordering::Relaxed);
                if on && self.natives.find(SKIP_RADIO_FORWARD).is_some() {
                    let _ = unsafe { self.native(SKIP_RADIO_FORWARD, &[]) };
                }
                Ok(format!("mobile radio off: {}", if on { "on" } else { "off" }))
            }
            Request::Teleport { to } => {
                // SAFETY: forwarded from this function's contract; PLAYER_PED_ID takes no arguments.
                let me = unsafe { self.native(PLAYER_PED_ID, &[]) }?;
                if me[0] == 0 {
                    return Err("no player reference".into());
                }
                let [x, y, z] = to.map(f32::to_bits);
                let place = [u64::from(x) | u64::from(y) << 32, u64::from(z)];
                // The three axis flags off and the area cleared, as the studio's earlier games' trainers call it
                // (what the flags do here is not checked); the last float 0.
                // SAFETY: as above; SET_ENTITY_COORDS with its nine slots.
                unsafe { self.native(SET_ENTITY_COORDS, &[me[0], me[1], place[0], place[1], 0, 0, 0, 1, 0]) }?;
                // SAFETY: forwarded from this function's contract.
                let world = unsafe { self.world_position() };
                Ok(format!(
                    "the player set at ({:.1}, {:.1}, {:.1}); now at {world:?} in the world ({:?} as the ped keeps it)",
                    to[0],
                    to[1],
                    to[2],
                    self.position()
                ))
            }
            Request::Lift(by) => {
                // SAFETY: forwarded from this function's contract.
                let [x, y, z] = unsafe { self.world_position() }.ok_or("the player's place in the world does not read")?;
                // SAFETY: as above.
                unsafe { self.perform(&Request::Teleport { to: [x, y, z + by] }, frame) }
            }
            Request::Native { hash, ref args } => {
                // SAFETY: forwarded from this function's contract; the arguments are the asker's.
                let out = unsafe { self.native(hash, args) }?;
                Ok(format!("native {hash:#018x} {args:x?}: {out:x?}"))
            }
            // SAFETY: forwarded from this function's contract.
            Request::Info => Ok(unsafe { self.info(frame) }),
            Request::Steady(rate) => {
                use lucias_menu::knobs::{STEADY_30, STEADY_40};
                let done = match rate {
                    30 => STEADY_30.set(true),
                    40 => STEADY_40.set(true),
                    _ => STEADY_30.set(false).and(STEADY_40.set(false)),
                };
                done.map(|()| format!("steady {rate} set as the F4 menu sets it"))
            }
        }
    }

    /// The player's current vehicle reference, if seated in one.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn current_vehicle(&self) -> Option<[u64; 2]> {
        if self.natives.find(GET_VEHICLE_PED_IS_USING).is_none() {
            return None;
        }
        let me = unsafe { self.native(PLAYER_PED_ID, &[]) }.ok()?;
        if me[0] == 0 {
            return None;
        }
        let veh = unsafe { self.native(GET_VEHICLE_PED_IS_USING, &[me[0], me[1], 0]) }.ok()?;
        (veh[0] != 0).then_some([veh[0], veh[1]])
    }

    /// The player's place in the world ([`GET_ENTITY_COORDS`] on PLAYER_PED_ID's reference).
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn world_position(&self) -> Option<[f32; 3]> {
        // SAFETY: forwarded from this function's contract; PLAYER_PED_ID takes no arguments.
        let me = unsafe { self.native(PLAYER_PED_ID, &[]) }.ok()?;
        if me[0] == 0 {
            return None;
        }
        // SAFETY: as above; GET_ENTITY_COORDS with the reference's two slots and its flag.
        let out = unsafe { self.native(GET_ENTITY_COORDS, &[me[0], me[1], 1]) }.ok()?;
        let place = [out[0] as u32, (out[0] >> 32) as u32, out[1] as u32].map(f32::from_bits);
        place.iter().all(|c| c.is_finite() && c.abs() < 1.0e6).then_some(place)
    }

    /// Calls the native with `hash` ([`call_native`]); its first four result slots.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call, with the arguments that native takes.
    unsafe fn native(&self, hash: u64, args: &[u64]) -> Result<[u64; 4], String> {
        let rva = self.natives.find(hash).ok_or_else(|| format!("native {hash:#018x}: not found in this executable"))?;
        if args.len() > NATIVE_SLOTS {
            return Err(format!("native {hash:#018x}: at most {NATIVE_SLOTS} arguments"));
        }
        // SAFETY: a handler the scan found in the image; the rest is the caller's contract.
        Ok(unsafe { call_native(self.base + rva as usize, args) })
    }

    /// The title's vehicle spawn: the function its vehicle cheats call with their model's key, read from their
    /// code through the cheat table ([`spawn_call_target`]). Every handler of that form must call the same function,
    /// inside the image, and there must be two or more of them, or the table is not what it was taken for.
    fn spawn_function(&self) -> Result<usize, String> {
        let table = self.at(Site::CheatTable).ok_or("the title's cheat table was not found")?;
        let mut target = None;
        let mut seen = 0;
        for slot in 0..places::CHEATS as usize {
            let Some(handler) = mem::read_u64(table + slot * 8).map(|v| v as usize) else { continue };
            if !(self.base..self.base + self.size).contains(&handler) {
                continue;
            }
            let Some(code) = mem::read_vec(handler, 19) else { continue };
            let Some(to) = spawn_call_target(&code, handler) else { continue };
            if target.is_some_and(|t| t != to) {
                return Err("the vehicle cheats call different functions".into());
            }
            target = Some(to);
            seen += 1;
        }
        match target {
            Some(to) if seen >= 2 && (self.base..self.base + self.size).contains(&to) => Ok(to),
            _ => Err(format!("the title's vehicle spawn was not found ({seen} cheats of its form)")),
        }
    }

    /// What the runtime sees of the title now.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn info(&self, frame: u64) -> String {
        use std::fmt::Write as _;
        let mut s = format!(
            "info at update {frame}: hook thread {}, work thread {}, work ran at once {} times and later {} times\n",
            HOOK_THREAD.load(Ordering::Relaxed),
            WORK_THREAD.load(Ordering::Relaxed),
            RAN_AT_ONCE.load(Ordering::Relaxed),
            RAN_LATER.load(Ordering::Relaxed),
        );
        let ped = self.ped();
        // SAFETY: forwarded from this function's contract.
        let world = unsafe { self.world_position() };
        let _ = writeln!(
            s,
            "  player ped {ped:x?}, in the world {world:?}, position as the ped keeps it {:?}, forward {:?}",
            self.position(),
            self.forward()
        );
        // The global `player_context` reads: the vehicle the player is in, null on foot.
        let vehicle = self.at(Site::PlayerVehicle).and_then(mem::read_u64);
        let _ = writeln!(s, "  player's vehicle {vehicle:x?}");
        // SAFETY: forwarded from this function's contract.
        let wanted = ped.and_then(|ped| unsafe { self.wanted_level(ped) });
        let _ = writeln!(s, "  wanted level {wanted:?}, clock {:?}", self.clock());
        match self.weather() {
            Some(w) => {
                let names: Vec<String> = w
                    .hashes
                    .iter()
                    .map(|h| match WEATHER_NAMES.iter().find(|n| joaat(n) == *h) {
                        Some(name) => (*name).to_owned(),
                        None => format!("{h:08x}"),
                    })
                    .collect();
                let _ = writeln!(
                    s,
                    "  weather: {} types {names:?}, previous {}, next {}, forced {}",
                    w.hashes.len(),
                    w.prev,
                    w.next,
                    w.forced as i32
                );
            }
            None => s.push_str("  weather: the table does not read\n"),
        }
        if let Some(table) = self.at(Site::CheatTable) {
            let entries: Vec<String> = (0..places::CHEATS as usize)
                .map(|i| match mem::read_u64(table + i * 8) {
                    Some(v) if (self.base..self.base + self.size).contains(&(v as usize)) => {
                        format!("{:x}", v as usize - self.base)
                    }
                    Some(v) => format!("?{v:x}"),
                    None => "unreadable".into(),
                })
                .collect();
            let _ = writeln!(s, "  cheat handlers (offsets in the image): {entries:?}");
        }
        s.push_str(&format!("  not found: {:?}", self.sites.missing));
        s
    }

    /// Our work on the title's thread: what was asked, then what is kept up.
    ///
    /// # Safety
    /// On the title's thread, from the deferred call.
    unsafe fn work(&self) {
        let frame = FRAMES.load(Ordering::Relaxed);
        let asked: Vec<Request> = QUEUE.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
        for request in asked {
            // SAFETY: forwarded from this function's contract.
            match unsafe { self.perform(&request, frame) } {
                Ok(line) => log(&format!("update {frame}: {line}")),
                Err(why) => log(&format!("update {frame}: {request:?} not done: {why}")),
            }
        }
        let never = NEVER_WANTED.load(Ordering::Relaxed);
        if (SAMPLE.swap(false, Ordering::Relaxed) || never)
            && self.sites.has(WANTED_SITES)
            && let Some(ped) = self.ped()
        {
            // SAFETY: forwarded from this function's contract.
            let level = unsafe { self.wanted_level(ped) }.unwrap_or(-1);
            // A raise asked a moment ago is shown as asked until the title has taken it, or for
            // [`WANTED_PENDING_UPDATES`] at most (it may refuse it: a safehouse).
            let asked = WANTED_ASKED.load(Ordering::Relaxed);
            let pending = asked > level && frame < WANTED_PENDING_UNTIL.load(Ordering::Relaxed);
            if !pending {
                WANTED.store(level, Ordering::Relaxed);
            }
            if never && level > 0 {
                // SAFETY: forwarded from this function's contract.
                if let Err(why) = unsafe { self.perform(&Request::Wanted(0), frame) } {
                    log(&format!("update {frame}: never wanted: {why}"));
                }
            }
        }
        if WORLD_ON.load(Ordering::Relaxed) && frame >= WORLD_AT.load(Ordering::Relaxed) + WORLD_EVERY {
            WORLD_AT.store(frame, Ordering::Relaxed);
            // SAFETY: forwarded from this function's contract.
            if let Some(place) = unsafe { self.world_position() } {
                *WORLD.lock().unwrap_or_else(|e| e.into_inner()) = Some(place);
            }
        }
        if GOD.load(Ordering::Relaxed) && frame >= GOD_AT.load(Ordering::Relaxed) + GOD_EVERY {
            // SAFETY: forwarded from this function's contract.
            if let Err(why) = unsafe { self.perform(&Request::God(true), frame) } {
                log(&format!("update {frame}: god mode kept up: {why}"));
            }
        }
        if STAMINA.load(Ordering::Relaxed) && frame >= STAMINA_AT.load(Ordering::Relaxed) + 30 {
            STAMINA_AT.store(frame, Ordering::Relaxed);
            // SAFETY: forwarded from this function's contract; PLAYER_PED_ID and stamina natives.
            if let Ok(me) = unsafe { self.native(PLAYER_PED_ID, &[]) }
                && me[0] != 0
            {
                let _ = unsafe {
                    self.native(SET_PLAYER_STAMINA, &[me[0], me[1], u64::from(1.0f32.to_bits())])
                };
                if self.natives.find(RESTORE_PED_STAMINA).is_some() {
                    let _ = unsafe {
                        self.native(RESTORE_PED_STAMINA, &[me[0], me[1], u64::from(100.0f32.to_bits())])
                    };
                }
                if self.natives.find(SET_STAMINA_DEPLETION_MULTIPLIER).is_some() {
                    let _ = unsafe {
                        self.native(SET_STAMINA_DEPLETION_MULTIPLIER, &[me[0], me[1], u64::from(0.0f32.to_bits())])
                    };
                }
            }
        }
        if (FAST_RUN.load(Ordering::Relaxed) || FAST_SWIM.load(Ordering::Relaxed))
            && self.natives.find(SET_PED_MOVE_RATE_OVERRIDE).is_some()
            && let Ok(me) = unsafe { self.native(PLAYER_PED_ID, &[]) }
            && me[0] != 0
        {
            // Engine accepts up to 1.15 and ignores larger values (verified on 1.0.2.1).
            let _ = unsafe {
                self.native(SET_PED_MOVE_RATE_OVERRIDE, &[me[0], me[1], u64::from(1.15f32.to_bits())])
            };
        }
        if SUPER_JUMP.load(Ordering::Relaxed)
            && !lucias_menu::knobs::keyboard_elsewhere()
            && mem::key_down(0x20)
            && frame >= LAST_JUMP_FRAME.load(Ordering::Relaxed) + 25
            && self.natives.find(SET_ENTITY_VELOCITY).is_some()
            && unsafe { self.current_vehicle() }.is_none()
            && let Ok(me) = unsafe { self.native(PLAYER_PED_ID, &[]) }
            && me[0] != 0
        {
            LAST_JUMP_FRAME.store(frame, Ordering::Relaxed);
            let [vx, vy, vz] = [0.0f32, 0.0f32, 10.5f32].map(f32::to_bits);
            let _ = unsafe {
                self.native(SET_ENTITY_VELOCITY, &[me[0], me[1], u64::from(vx) | (u64::from(vy) << 32), u64::from(vz)])
            };
        }
        if NO_TRAFFIC.load(Ordering::Relaxed) {
            let zero = u64::from(0.0f32.to_bits());
            for h in [
                SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
                SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
                SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME,
            ] {
                if self.natives.find(h).is_some() {
                    let _ = unsafe { self.native(h, &[zero]) };
                }
            }
        }
        if NO_PEDS.load(Ordering::Relaxed) {
            let zero = u64::from(0.0f32.to_bits());
            for h in [SET_PED_DENSITY_MULTIPLIER_THIS_FRAME, SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME] {
                if self.natives.find(h).is_some() {
                    let _ = unsafe { self.native(h, &[zero]) };
                }
            }
        }
        if frame.is_multiple_of(30) {
            if INF_AMMO.load(Ordering::Relaxed)
                && let Ok(me) = unsafe { self.native(PLAYER_PED_ID, &[]) }
                && me[0] != 0
            {
                if self.natives.find(SET_PED_INFINITE_AMMO_CLIP).is_some() {
                    let _ = unsafe { self.native(SET_PED_INFINITE_AMMO_CLIP, &[me[0], me[1], 1]) };
                }
                if self.natives.find(REFILL_AMMO_IN_CURRENT_PED_WEAPON).is_some() {
                    let _ = unsafe { self.native(REFILL_AMMO_IN_CURRENT_PED_WEAPON, &[me[0], me[1]]) };
                }
                if self.natives.find(SET_PED_AMMO_BY_TYPE).is_some() {
                    for ammo in AMMO_TYPES {
                        let _ = unsafe {
                            self.native(SET_PED_AMMO_BY_TYPE, &[me[0], me[1], u64::from(ammo), 9999, 0])
                        };
                    }
                }
            } else if NO_RELOAD.load(Ordering::Relaxed)
                && self.natives.find(SET_PED_INFINITE_AMMO_CLIP).is_some()
                && let Ok(me) = unsafe { self.native(PLAYER_PED_ID, &[]) }
                && me[0] != 0
            {
                let _ = unsafe { self.native(SET_PED_INFINITE_AMMO_CLIP, &[me[0], me[1], 1]) };
            }
            if VEH_GOD.load(Ordering::Relaxed)
                && let Some(veh) = unsafe { self.current_vehicle() }
            {
                let _ = unsafe { self.native(SET_ENTITY_INVINCIBLE, &[veh[0], veh[1], 1]) };
                if self.natives.find(SET_VEHICLE_STRONG).is_some() {
                    let _ = unsafe { self.native(SET_VEHICLE_STRONG, &[veh[0], veh[1], 1]) };
                }
                if self.natives.find(SET_VEHICLE_TYRES_CAN_BURST).is_some() {
                    let _ = unsafe { self.native(SET_VEHICLE_TYRES_CAN_BURST, &[veh[0], veh[1], 0]) };
                }
            }
            if VEH_SEATBELT.load(Ordering::Relaxed)
                && self.natives.find(SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE).is_some()
                && let Ok(me) = unsafe { self.native(PLAYER_PED_ID, &[]) }
                && me[0] != 0
            {
                let _ = unsafe { self.native(SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE, &[me[0], me[1], 1]) };
            }
            if NOISELESS.load(Ordering::Relaxed)
                && let Ok(me) = unsafe { self.native(PLAYER_PED_ID, &[]) }
                && me[0] != 0
            {
                if self.natives.find(SET_EVERYONE_IGNORE_PLAYER).is_some() {
                    let _ = unsafe { self.native(SET_EVERYONE_IGNORE_PLAYER, &[me[0], me[1], 1]) };
                }
                if self.natives.find(SET_POLICE_IGNORE_PLAYER).is_some() {
                    let _ = unsafe { self.native(SET_POLICE_IGNORE_PLAYER, &[me[0], me[1], 1]) };
                }
            }
            if NO_POLICE.load(Ordering::Relaxed) && self.natives.find(SET_CREATE_RANDOM_COPS).is_some() {
                let _ = unsafe { self.native(SET_CREATE_RANDOM_COPS, &[0]) };
            }
        }
        if (FIRE_AMMO.load(Ordering::Relaxed) || EXPLOSIVE_AMMO.load(Ordering::Relaxed))
            && frame >= LAST_EXPLOSION_FRAME.load(Ordering::Relaxed) + 6
            && self.natives.find(IS_PED_SHOOTING).is_some()
            && let Ok(me) = unsafe { self.native(PLAYER_PED_ID, &[]) }
            && me[0] != 0
            && unsafe { self.native(IS_PED_SHOOTING, &[me[0], me[1]]) }.is_ok_and(|r| r[0] != 0)
        {
            let mut target = [0u64; 2];
            let got_target = (self.natives.find(GET_ENTITY_PLAYER_IS_FREE_AIMING_AT).is_some()
                && unsafe {
                    self.native(GET_ENTITY_PLAYER_IS_FREE_AIMING_AT, &[0, (&raw mut target) as u64])
                }
                .is_ok_and(|r| r[0] != 0 && target[0] != 0))
                || (self.natives.find(GET_PLAYER_TARGET_ENTITY).is_some()
                    && unsafe {
                        self.native(GET_PLAYER_TARGET_ENTITY, &[0, (&raw mut target) as u64])
                    }
                    .is_ok_and(|r| r[0] != 0 && target[0] != 0));
            if got_target {
                LAST_EXPLOSION_FRAME.store(frame, Ordering::Relaxed);
                if FIRE_AMMO.load(Ordering::Relaxed) && self.natives.find(START_ENTITY_FIRE).is_some() {
                    let _ = unsafe {
                        self.native(START_ENTITY_FIRE, &[target[0], target[1], u64::from(1.0f32.to_bits()), 0, 0])
                    };
                }
                if EXPLOSIVE_AMMO.load(Ordering::Relaxed)
                    && self.natives.find(GET_ENTITY_COORDS).is_some()
                    && self.natives.find(ADD_OWNED_EXPLOSION).is_some()
                    && let Ok(pos) = unsafe { self.native(GET_ENTITY_COORDS, &[target[0], target[1], 1]) }
                {
                    let _ = unsafe {
                        self.native(
                            ADD_OWNED_EXPLOSION,
                            &[me[0], me[1], pos[0], pos[1], 2, u64::from(1.0f32.to_bits()), 1, 0, u64::from(0.25f32.to_bits())],
                        )
                    };
                }
            }
        }
        if EXPLOSIVE_MELEE.load(Ordering::Relaxed)
            && frame >= LAST_EXPLOSION_FRAME.load(Ordering::Relaxed) + 18
            && self.natives.find(IS_PED_IN_MELEE_COMBAT).is_some()
            && self.natives.find(GET_MELEE_TARGET_FOR_PED).is_some()
            && self.natives.find(GET_ENTITY_COORDS).is_some()
            && self.natives.find(ADD_OWNED_EXPLOSION).is_some()
            && let Ok(me) = unsafe { self.native(PLAYER_PED_ID, &[]) }
            && me[0] != 0
            && unsafe { self.native(IS_PED_IN_MELEE_COMBAT, &[me[0], me[1]]) }.is_ok_and(|r| r[0] != 0)
            && let Ok(target) = unsafe { self.native(GET_MELEE_TARGET_FOR_PED, &[me[0], me[1]]) }
            && target[0] != 0
            && let Ok(pos) = unsafe { self.native(GET_ENTITY_COORDS, &[target[0], target[1], 1]) }
        {
            LAST_EXPLOSION_FRAME.store(frame, Ordering::Relaxed);
            let _ = unsafe {
                self.native(
                    ADD_OWNED_EXPLOSION,
                    &[me[0], me[1], pos[0], pos[1], 2, u64::from(1.0f32.to_bits()), 1, 0, u64::from(0.3f32.to_bits())],
                )
            };
        }
        if NOCLIP.load(Ordering::Relaxed) {
            let mut pos_guard = NOCLIP_POS.lock().unwrap_or_else(|e| e.into_inner());
            let current = (*pos_guard).or_else(|| {
                // SAFETY: forwarded from this function's contract.
                unsafe { self.world_position() }.or_else(|| self.position())
            });
            if let Some(mut p) = current {
                if !lucias_menu::knobs::keyboard_elsewhere() {
                    let speed = if mem::key_down(0x10) { 1.8_f32 } else { 0.55_f32 };
                    let (fx, fy) = self
                        .forward()
                        .and_then(|v| {
                            let len = (v[0] * v[0] + v[1] * v[1]).sqrt();
                            (len > 1.0e-3).then_some((v[0] / len, v[1] / len))
                        })
                        .unwrap_or((0.0, 1.0));
                    let (rx, ry) = (fy, -fx);
                    if mem::key_down(0x57) {
                        p[0] += fx * speed;
                        p[1] += fy * speed;
                    }
                    if mem::key_down(0x53) {
                        p[0] -= fx * speed;
                        p[1] -= fy * speed;
                    }
                    if mem::key_down(0x44) {
                        p[0] += rx * speed;
                        p[1] += ry * speed;
                    }
                    if mem::key_down(0x41) {
                        p[0] -= rx * speed;
                        p[1] -= ry * speed;
                    }
                    if mem::key_down(0x20) {
                        p[2] += speed;
                    }
                    if mem::key_down(0x11) {
                        p[2] -= speed;
                    }
                }
                *pos_guard = Some(p);
                // SAFETY: forwarded from this function's contract.
                if self.natives.find(PLAYER_PED_ID).is_some()
                    && self.natives.find(SET_ENTITY_COORDS).is_some()
                {
                    let _ = unsafe { self.perform(&Request::Teleport { to: p }, frame) };
                } else if let Some(ped) = self.ped() {
                    let mut bytes = [0u8; 12];
                    for (i, v) in p.iter().enumerate() {
                        bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
                    }
                    mem::write(ped + places::ENTITY_POSITION_AT, &bytes);
                }
            }
        }
        if CLOCK_SYNC.load(Ordering::Relaxed) && self.sites.has(CLOCK_SITES) {
            let (hour, minute, second) = local_time();
            if self.clock().is_some_and(|(h, m, _)| (h, m) != (hour, minute)) {
                // SAFETY: forwarded from this function's contract.
                let _ = unsafe { self.perform(&Request::Time { hour, minute, second }, frame) };
            }
        }
        let mut warp = WARP.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((to, left)) = *warp {
            let mut bytes = [0u8; 12];
            for (i, v) in to.iter().enumerate() {
                bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
            }
            let written = self.ped().is_some_and(|ped| mem::write(ped + places::ENTITY_POSITION_AT, &bytes));
            if left <= 1 || !written {
                log(&format!("update {frame}: position write ended (written {written}); the ped is at {:?}", self.position()));
                *warp = None;
            } else {
                *warp = Some((to, left - 1));
            }
        }
    }
}

fn warp_allowed() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LUCIAS_GAME_ACTIONS_WARP").is_some_and(|v| v == "1"))
}

/// Whether the title's thread has something of ours to do this frame.
fn work_waits(frame: u64) -> bool {
    // Never waits for the menu's thread: a queue it holds now is looked at next frame.
    let asked = QUEUE.try_lock().is_ok_and(|q| !q.is_empty());
    asked
        || SAMPLE.load(Ordering::Relaxed)
        || NOCLIP.load(Ordering::Relaxed)
        || FAST_RUN.load(Ordering::Relaxed)
        || FAST_SWIM.load(Ordering::Relaxed)
        || SUPER_JUMP.load(Ordering::Relaxed)
        || NO_TRAFFIC.load(Ordering::Relaxed)
        || NO_PEDS.load(Ordering::Relaxed)
        || WARP.try_lock().is_ok_and(|w| w.is_some())
        // What is kept up is looked at twice a second or so.
        || (frame.is_multiple_of(30)
            && (NEVER_WANTED.load(Ordering::Relaxed)
                || CLOCK_SYNC.load(Ordering::Relaxed)
                || INF_AMMO.load(Ordering::Relaxed)
                || NO_RELOAD.load(Ordering::Relaxed)
                || VEH_GOD.load(Ordering::Relaxed)
                || VEH_SEATBELT.load(Ordering::Relaxed)
                || NOISELESS.load(Ordering::Relaxed)
                || NO_POLICE.load(Ordering::Relaxed)))
        || (GOD.load(Ordering::Relaxed) && frame >= GOD_AT.load(Ordering::Relaxed) + GOD_EVERY)
        || (STAMINA.load(Ordering::Relaxed) && frame >= STAMINA_AT.load(Ordering::Relaxed) + 30)
        || (WORLD_ON.load(Ordering::Relaxed) && frame >= WORLD_AT.load(Ordering::Relaxed) + WORLD_EVERY)
}

/// How many of the title's updates apart god mode is given to the player again while it is on.
const GOD_EVERY: u64 = 60;

/// The title's update step calls this in place of its cheat input function.
extern "win64" fn frame_hook() {
    let Some(game) = GAME.get() else { return };
    // SAFETY: the title's own function, called where the title called it, with what it takes: nothing.
    unsafe { (game.cheats_update)() };
    let frame = FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
    if BROKEN.load(Ordering::Relaxed) || !work_waits(frame) {
        return;
    }
    HOOK_THREAD.store(thread_id(), Ordering::Relaxed);
    let closure = Closure {
        data: TICKET.as_ptr().cast(),
        call: deferred,
        copy: copy_ticket,
        drop: drop_ticket,
    };
    IN_HOOK.store(true, Ordering::Relaxed);
    // SAFETY: the title's deferred call, as its cheat input function calls it for a typed cheat: the cheats'
    // queue and a closure of four words, which it copies before it returns.
    unsafe { (game.defer)(places::CHEAT_QUEUE, &closure) };
    IN_HOOK.store(false, Ordering::Relaxed);
}

/// What the title's queue calls: at once when the thread is not inside a parallel update, else at the queue's
/// next point of rest.
unsafe extern "win64" fn deferred(_ticket: *mut u32) {
    let Some(game) = GAME.get() else { return };
    if IN_HOOK.load(Ordering::Relaxed) {
        RAN_AT_ONCE.fetch_add(1, Ordering::Relaxed);
    } else {
        RAN_LATER.fetch_add(1, Ordering::Relaxed);
    }
    WORK_THREAD.store(thread_id(), Ordering::Relaxed);
    // SAFETY: this is the deferred call, on the title's thread.
    if catch_unwind(AssertUnwindSafe(|| unsafe { game.work() })).is_err() {
        BROKEN.store(true, Ordering::Relaxed);
        eprintln!("Lucias: game actions: the runtime's work in the title failed; nothing more is done there");
    }
}

/// Copies the closure's argument into the title's queue.
unsafe extern "win64" fn copy_ticket(to: *mut u32, from: *const u32) {
    if !to.is_null() && !from.is_null() {
        // SAFETY: the queue's storage for one entry and our ticket: four bytes each.
        unsafe { to.write_unaligned(from.read_unaligned()) };
    }
}

unsafe extern "win64" fn drop_ticket(_ticket: *mut u32) {}

fn ask(request: Request) {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push_back(request);
}

/// Where the player's ped is, when the game actions are on and there is one: its place in the world when the natives
/// for it were found (read on the title's thread, the last one read; `None` until then), as the teleport takes it;
/// else the place as the ped keeps it (the title's own global, which its own position function reads). Never one of
/// them for the other.
pub fn position() -> Option<[f32; 3]> {
    let game = GAME.get()?;
    if WORLD_ON.load(Ordering::Relaxed) {
        return *WORLD.lock().unwrap_or_else(|e| e.into_inner());
    }
    game.position()
}

/// The horizontal direction the ped faces, as a unit vector.
pub fn heading() -> Option<[f32; 2]> {
    let v = GAME.get()?.forward()?;
    let len = (v[0] * v[0] + v[1] * v[1]).sqrt();
    (len > 1.0e-3).then(|| [v[0] / len, v[1] / len])
}

/// A teleport through the game actions: the title's own (SET_ENTITY_COORDS) when its natives were found, else the
/// experiment of writing the ped's position (`LUCIAS_GAME_ACTIONS_WARP=1`); `None` when neither can be done.
pub fn warp(to: [f32; 3], hold_ms: u32) -> Option<Result<String, String>> {
    let game = GAME.get()?;
    if [PLAYER_PED_ID, SET_ENTITY_COORDS].iter().all(|&hash| game.natives.find(hash).is_some()) {
        return Some(game.ready(&[], true).map(|()| {
            ask(Request::Teleport { to });
            format!("asked the title to set the player at ({:.1}, {:.1}, {:.1})", to[0], to[1], to[2])
        }));
    }
    if !warp_allowed() {
        return None;
    }
    Some(game.ready(&[Site::PlayerPed], true).map(|()| {
        // About 30 updates a second.
        ask(Request::Warp { to, relative: false, frames: (hold_ms / 33).clamp(1, 600) });
        format!("asked the title's thread to write the ped's position ({:.1}, {:.1}, {:.1}); an experiment", to[0], to[1], to[2])
    }))
}

/// Whether the game actions run in this process (the title's code was found and its update step hooked).
#[allow(dead_code)]
pub fn on() -> bool {
    GAME.get().is_some()
}

fn available(id: &str) -> Option<Result<(), String>> {
    let game = GAME.get()?;
    Some(match id {
        "player.heal" => game.ready(CHEAT_SITES, true),
        "player.god" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, SET_ENTITY_INVINCIBLE]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: the title's natives for it were not found.".to_owned())
        }),
        "player.cash_100k" | "player.cash_1m" => game.ready(&[], true).and_then(|()| {
            let ped_money = [PLAYER_PED_ID, GET_PED_MONEY, SET_PED_MONEY]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some());
            let stat_money = [STAT_GET_INT, STAT_SET_INT]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some());
            (ped_money || stat_money)
                .then_some(())
                .ok_or_else(|| "Not in this executable: cash natives not found.".to_owned())
        }),
        "teleport.waypoint" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, SET_ENTITY_COORDS, IS_WAYPOINT_ACTIVE, GET_WAYPOINT_COORDS]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: waypoint natives not found.".to_owned())
        }),
        "player.invisible" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, SET_ENTITY_VISIBLE]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: SET_ENTITY_VISIBLE not found.".to_owned())
        }),
        "player.no_ragdoll" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, SET_PED_CAN_RAGDOLL]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: SET_PED_CAN_RAGDOLL not found.".to_owned())
        }),
        id if SPAWNS.contains(&id) || id.starts_with("spawn.model.") => game.ready(CHEAT_SITES, true),
        "player.stamina" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, SET_PLAYER_STAMINA]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: stamina native not found.".to_owned())
        }),
        "world.discover_map" => game.ready(&[Site::FogOfWar], false),
        "teleport.noclip" => {
            if [PLAYER_PED_ID, SET_ENTITY_COORDS].iter().all(|&hash| game.natives.find(hash).is_some()) {
                game.ready(&[], true)
            } else {
                game.ready(&[Site::PlayerPed], true)
            }
        }
        "wardrobe.preset" | "wardrobe.component" => Ok(()),
        "wardrobe.apply" | "wardrobe.reset" => game.ready(&[], true).and_then(|()| {
            [SET_ACTIVE_PERSCHAR_OUTFIT_HASH, SET_PRESET_OUTFIT_FOR_PED]
                .iter()
                .any(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: outfit natives not found.".to_owned())
        }),
        "wardrobe.strip" | "wardrobe.remove_kit" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, REMOVE_PED_RESTRICTED_OUTFIT_ITEMS, KNOCK_OFF_PED_PROP]
                .iter()
                .any(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: outfit strip natives not found.".to_owned())
        }),
        "wardrobe.props" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, KNOCK_OFF_PED_PROP]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: prop natives not found.".to_owned())
        }),
        "wardrobe.clean" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, CLEAR_PED_BLOOD_DAMAGE]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: clean natives not found.".to_owned())
        }),
        "wardrobe.wet" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, SET_OUTFIT_WETNESS_LEVEL]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: wetness native not found.".to_owned())
        }),
        "wardrobe.sweat" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, SET_PED_SWEAT]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: sweat native not found.".to_owned())
        }),
        "wardrobe.alpha" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, SET_ENTITY_ALPHA]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: alpha native not found.".to_owned())
        }),
        "player.fast_run" | "player.fast_swim" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, SET_PED_MOVE_RATE_OVERRIDE]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: move rate native not found.".to_owned())
        }),
        "player.super_jump" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, SET_ENTITY_VELOCITY]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: velocity native not found.".to_owned())
        }),
        "player.noiseless" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, SET_EVERYONE_IGNORE_PLAYER]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: ignore-player native not found.".to_owned())
        }),
        "vehicle.repair" | "vehicle.clean" | "vehicle.flip" | "vehicle.god" | "vehicle.boost" | "vehicle.paint" => {
            game.ready(&[], true).and_then(|()| {
                [PLAYER_PED_ID, GET_VEHICLE_PED_IS_USING]
                    .iter()
                    .all(|&hash| game.natives.find(hash).is_some())
                    .then_some(())
                    .ok_or_else(|| "Not in this executable: vehicle natives not found.".to_owned())
            })
        }
        "vehicle.seatbelt" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: seatbelt native not found.".to_owned())
        }),
        "vehicle.spawn_inside" => Ok(()),
        "weapons.all" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, GIVE_WEAPON_COLLECTION_TO_PED]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: weapon collection native not found.".to_owned())
        }),
        "weapons.infinite_ammo" | "weapons.no_reload" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, SET_PED_INFINITE_AMMO_CLIP]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: ammo clip native not found.".to_owned())
        }),
        "weapons.remove" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, REMOVE_ALL_PED_AMMO]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: remove-ammo native not found.".to_owned())
        }),
        "world.moon_gravity" | "world.no_traffic" | "world.no_peds" | "world.no_police" | "world.blackout"
        | "weather.wind" | "misc.radio_off" => game.ready(&[], true),
        "player.wanted" | "player.clear_wanted" | "player.never_wanted" => game.ready(WANTED_SITES, true),
        "time.hour" | "time.forward" | "time.back" | "time.system" => game.ready(CLOCK_SITES, false),
        "time.paused" => game.ready(PAUSE_SITES, false),
        "weather.type" | "weather.freeze" => game.ready(WEATHER_SITES, false).and_then(|()| {
            game.weather().map(|_| ()).ok_or_else(|| "Not yet: the title's weather types are not loaded.".to_owned())
        }),
        "weapons.fire" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, IS_PED_SHOOTING, START_ENTITY_FIRE]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: fire ammo natives not found.".to_owned())
        }),
        "weapons.explosive" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, IS_PED_SHOOTING, GET_ENTITY_COORDS, ADD_OWNED_EXPLOSION]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: explosive ammo natives not found.".to_owned())
        }),
        "weapons.explosive_melee" => game.ready(&[], true).and_then(|()| {
            [PLAYER_PED_ID, IS_PED_IN_MELEE_COMBAT, GET_MELEE_TARGET_FOR_PED, GET_ENTITY_COORDS, ADD_OWNED_EXPLOSION]
                .iter()
                .all(|&hash| game.natives.find(hash).is_some())
                .then_some(())
                .ok_or_else(|| "Not in this executable: explosive melee natives not found.".to_owned())
        }),
        _ => return None,
    })
}

fn value(id: &str) -> Option<Value> {
    let game = GAME.get()?;
    Some(match id {
        "player.wanted" => {
            // Read on the title's thread at its next update; shown from then on.
            SAMPLE.store(true, Ordering::Relaxed);
            Value::Number(f64::from(WANTED.load(Ordering::Relaxed).max(0)))
        }
        "player.never_wanted" => Value::Bool(NEVER_WANTED.load(Ordering::Relaxed)),
        "player.god" => Value::Bool(GOD.load(Ordering::Relaxed)),
        "player.stamina" => Value::Bool(STAMINA.load(Ordering::Relaxed)),
        "player.invisible" => Value::Bool(INVISIBLE.load(Ordering::Relaxed)),
        "player.no_ragdoll" => Value::Bool(NO_RAGDOLL.load(Ordering::Relaxed)),
        "player.fast_run" => Value::Bool(FAST_RUN.load(Ordering::Relaxed)),
        "player.fast_swim" => Value::Bool(FAST_SWIM.load(Ordering::Relaxed)),
        "player.super_jump" => Value::Bool(SUPER_JUMP.load(Ordering::Relaxed)),
        "player.noiseless" => Value::Bool(NOISELESS.load(Ordering::Relaxed)),
        "vehicle.god" => Value::Bool(VEH_GOD.load(Ordering::Relaxed)),
        "vehicle.boost" => Value::Bool(VEH_BOOST.load(Ordering::Relaxed)),
        "vehicle.seatbelt" => Value::Bool(VEH_SEATBELT.load(Ordering::Relaxed)),
        "vehicle.spawn_inside" => Value::Bool(SPAWN_INSIDE.load(Ordering::Relaxed)),
        "weapons.infinite_ammo" => Value::Bool(INF_AMMO.load(Ordering::Relaxed)),
        "weapons.no_reload" => Value::Bool(NO_RELOAD.load(Ordering::Relaxed)),
        "weapons.fire" => Value::Bool(FIRE_AMMO.load(Ordering::Relaxed)),
        "weapons.explosive" => Value::Bool(EXPLOSIVE_AMMO.load(Ordering::Relaxed)),
        "weapons.explosive_melee" => Value::Bool(EXPLOSIVE_MELEE.load(Ordering::Relaxed)),
        "world.moon_gravity" => Value::Bool(MOON_GRAVITY.load(Ordering::Relaxed)),
        "world.no_traffic" => Value::Bool(NO_TRAFFIC.load(Ordering::Relaxed)),
        "world.no_peds" => Value::Bool(NO_PEDS.load(Ordering::Relaxed)),
        "world.no_police" => Value::Bool(NO_POLICE.load(Ordering::Relaxed)),
        "world.blackout" => Value::Bool(BLACKOUT.load(Ordering::Relaxed)),
        "weather.wind" => Value::Bool(STRONG_WIND.load(Ordering::Relaxed)),
        "misc.radio_off" => Value::Bool(RADIO_OFF.load(Ordering::Relaxed)),
        "teleport.noclip" => Value::Bool(NOCLIP.load(Ordering::Relaxed)),
        "wardrobe.preset" => Value::Index(WARDROBE_PRESET.load(Ordering::Relaxed).clamp(0, (PLAYER_OUTFITS.len() - 1) as i32) as usize),
        "wardrobe.component" => Value::Number(f64::from(WARDROBE_COMPONENT.load(Ordering::Relaxed))),
        "wardrobe.wet" => Value::Number(f64::from(WARDROBE_WET.load(Ordering::Relaxed)) / 10.0),
        "wardrobe.sweat" => Value::Number(f64::from(WARDROBE_SWEAT.load(Ordering::Relaxed))),
        "wardrobe.alpha" => Value::Number(f64::from(WARDROBE_ALPHA.load(Ordering::Relaxed))),
        "time.hour" => Value::Number(f64::from(game.clock().map_or(0, |(hour, _, _)| hour))),
        "time.paused" => {
            let paused = game.at(Site::ClockPaused).and_then(|at| mem::read_vec(at, 1));
            Value::Bool(paused.is_some_and(|b| b[0] != 0))
        }
        "time.system" => Value::Bool(CLOCK_SYNC.load(Ordering::Relaxed)),
        "weather.type" => {
            let shown = game.weather().and_then(|w| {
                let hash = *w.hashes.get(w.next as usize)?;
                WEATHER_NAMES.iter().position(|name| joaat(name) == hash)
            });
            Value::Index(shown.unwrap_or(0))
        }
        "weather.freeze" => Value::Bool(game.weather().is_some_and(|w| w.forced != u32::MAX)),
        _ => return None,
    })
}

fn apply(id: &str, value: Value) -> Option<Result<Option<String>, String>> {
    let game = GAME.get()?;
    let asked = |request: Request, line: String| -> Result<Option<String>, String> {
        ask(request);
        Ok(Some(line))
    };
    Some(match (id, value) {
        ("player.heal", _) => asked(
            Request::Cheat(CHEAT_HEALTH),
            "Asked the title for its own health cheat.".into(),
        ),
        ("player.cash_100k", _) => asked(
            Request::AddCash(100_000),
            "Asked to add $100,000.".into(),
        ),
        ("player.cash_1m", _) => asked(
            Request::AddCash(1_000_000),
            "Asked to add $1,000,000.".into(),
        ),
        (id, _) if SPAWNS.contains(&id) => {
            let number = CHEAT_VEHICLES + SPAWNS.iter().position(|s| *s == id).unwrap_or(0) as u32;
            asked(
                Request::Cheat(number),
                format!("Asked the title for its vehicle cheat {number}. Which vehicle each of the nine holds is not known yet."),
            )
        }
        (id, _) if id.starts_with("spawn.model.") => {
            let name = id.strip_prefix("spawn.model.").unwrap_or("");
            asked(
                Request::Spawn(model_key(name)),
                format!("Asked the title to spawn '{name}'."),
            )
        }
        ("world.discover_map", _) => asked(
            Request::DiscoverMap,
            "Asked to reveal all fog-of-war map tiles.".into(),
        ),
        ("teleport.noclip", Value::Bool(on)) => {
            NOCLIP.store(on, Ordering::Relaxed);
            *NOCLIP_POS.lock().unwrap_or_else(|e| e.into_inner()) = None;
            Ok(Some(if on { "Noclip on: WASD, Space/Ctrl, Shift." } else { "Noclip off." }.into()))
        }
        ("teleport.waypoint", _) => asked(
            Request::TeleportWaypoint,
            "Asked to teleport to the active waypoint.".into(),
        ),
        ("player.invisible", Value::Bool(on)) => {
            INVISIBLE.store(on, Ordering::Relaxed);
            asked(
                Request::Invisible(on),
                if on { "Invisible on." } else { "Invisible off." }.into(),
            )
        }
        ("player.no_ragdoll", Value::Bool(on)) => {
            NO_RAGDOLL.store(on, Ordering::Relaxed);
            asked(
                Request::NoRagdoll(on),
                if on { "No ragdoll on." } else { "No ragdoll off." }.into(),
            )
        }
        ("player.stamina", Value::Bool(on)) => {
            STAMINA.store(on, Ordering::Relaxed);
            Ok(Some(if on { "Unlimited stamina on." } else { "Unlimited stamina off." }.into()))
        }
        ("player.fast_run", Value::Bool(on)) => {
            FAST_RUN.store(on, Ordering::Relaxed);
            Ok(Some(if on { "Fast run on (1.15x)." } else { "Fast run off." }.into()))
        }
        ("player.fast_swim", Value::Bool(on)) => {
            FAST_SWIM.store(on, Ordering::Relaxed);
            Ok(Some(if on { "Fast swim on (1.15x)." } else { "Fast swim off." }.into()))
        }
        ("player.super_jump", Value::Bool(on)) => {
            SUPER_JUMP.store(on, Ordering::Relaxed);
            Ok(Some(if on { "Super jump on (press Space on foot)." } else { "Super jump off." }.into()))
        }
        ("player.noiseless", Value::Bool(on)) => {
            NOISELESS.store(on, Ordering::Relaxed);
            asked(
                Request::Noiseless(on),
                if on { "Noiseless / ignored on." } else { "Noiseless off." }.into(),
            )
        }
        ("wardrobe.preset", Value::Index(idx)) => {
            let idx = idx.min(PLAYER_OUTFITS.len() - 1);
            WARDROBE_PRESET.store(idx as i32, Ordering::Relaxed);
            asked(Request::WardrobePreset(idx), format!("Applied outfit preset #{}.", idx + 1))
        }
        ("wardrobe.apply", _) => {
            let idx = WARDROBE_PRESET.load(Ordering::Relaxed).clamp(0, (PLAYER_OUTFITS.len() - 1) as i32) as usize;
            asked(Request::WardrobePreset(idx), format!("Applying outfit preset #{}.", idx + 1))
        }
        ("wardrobe.reset", _) => asked(Request::WardrobeReset, "Restoring default outfit.".into()),
        ("wardrobe.strip", _) => asked(Request::WardrobeStrip, "Stripping worn clothing kits & props.".into()),
        ("wardrobe.props", _) => asked(Request::WardrobeProps, "Knocking off hat & props.".into()),
        ("wardrobe.clean", _) => {
            WARDROBE_WET.store(0, Ordering::Relaxed);
            asked(Request::WardrobeClean, "Cleaning blood, wetness & dirt.".into())
        }
        ("wardrobe.wet", Value::Number(v)) => {
            let clamped = (v as f32).clamp(0.0, 1.0);
            WARDROBE_WET.store((clamped * 10.0).round() as i32, Ordering::Relaxed);
            asked(Request::WardrobeWet(clamped), format!("Outfit wetness: {clamped:.1}"))
        }
        ("wardrobe.sweat", Value::Number(v)) => {
            let clamped = (v as f32).clamp(0.0, 100.0);
            WARDROBE_SWEAT.store(clamped.round() as i32, Ordering::Relaxed);
            asked(Request::WardrobeSweat(clamped), format!("Sweat level: {clamped:.0}"))
        }
        ("wardrobe.alpha", Value::Number(v)) => {
            let a = v.round().clamp(0.0, 255.0) as i32;
            WARDROBE_ALPHA.store(a, Ordering::Relaxed);
            asked(Request::WardrobeAlpha(a), format!("Player opacity: {a}"))
        }
        ("wardrobe.component", Value::Number(v)) => {
            WARDROBE_COMPONENT.store(v.round().clamp(0.0, 63.0) as i32, Ordering::Relaxed);
            Ok(None)
        }
        ("wardrobe.remove_kit", _) => {
            let idx = WARDROBE_COMPONENT.load(Ordering::Relaxed).clamp(0, 63) as usize;
            asked(Request::WardrobeRemoveKit(idx), format!("Removing equipped kit #{idx}."))
        }
        ("vehicle.repair", _) => asked(Request::VehicleRepair, "Repairing current vehicle.".into()),
        ("vehicle.clean", _) => asked(Request::VehicleClean, "Washing current vehicle.".into()),
        ("vehicle.flip", _) => asked(Request::VehicleFlip, "Flipping vehicle upright.".into()),
        ("vehicle.god", Value::Bool(on)) => {
            VEH_GOD.store(on, Ordering::Relaxed);
            asked(
                Request::VehicleGod(on),
                if on { "Vehicle indestructible on." } else { "Vehicle indestructible off." }.into(),
            )
        }
        ("vehicle.boost", Value::Bool(on)) => {
            VEH_BOOST.store(on, Ordering::Relaxed);
            asked(
                Request::VehicleBoost(on),
                if on { "Vehicle speed boost on." } else { "Vehicle speed boost off." }.into(),
            )
        }
        ("vehicle.seatbelt", Value::Bool(on)) => {
            VEH_SEATBELT.store(on, Ordering::Relaxed);
            asked(
                Request::VehicleSeatbelt(on),
                if on { "Seatbelt on." } else { "Seatbelt off." }.into(),
            )
        }
        ("vehicle.paint", _) => asked(Request::VehiclePaint, "Applying vehicle finish / wash.".into()),
        ("vehicle.spawn_inside", Value::Bool(on)) => {
            SPAWN_INSIDE.store(on, Ordering::Relaxed);
            Ok(Some(if on { "Spawn inside on." } else { "Spawn inside off." }.into()))
        }
        ("weapons.all", _) => asked(Request::WeaponsAll, "Giving weapon collection & full ammo.".into()),
        ("weapons.infinite_ammo", Value::Bool(on)) => {
            INF_AMMO.store(on, Ordering::Relaxed);
            asked(
                Request::WeaponsNoReload(on || NO_RELOAD.load(Ordering::Relaxed)),
                if on { "Infinite ammo on." } else { "Infinite ammo off." }.into(),
            )
        }
        ("weapons.no_reload", Value::Bool(on)) => {
            NO_RELOAD.store(on, Ordering::Relaxed);
            asked(
                Request::WeaponsNoReload(on),
                if on { "No reload on." } else { "No reload off." }.into(),
            )
        }
        ("weapons.remove", _) => asked(Request::WeaponsRemove, "Clearing / holstering weapons.".into()),
        ("world.moon_gravity", Value::Bool(on)) => {
            MOON_GRAVITY.store(on, Ordering::Relaxed);
            asked(
                Request::MoonGravity(on),
                if on { "Moon gravity on." } else { "Moon gravity off." }.into(),
            )
        }
        ("weapons.fire", Value::Bool(on)) => {
            FIRE_AMMO.store(on, Ordering::Relaxed);
            Ok(Some(if on { "Fire ammo on (aimed targets ignite when shot)." } else { "Fire ammo off." }.into()))
        }
        ("weapons.explosive", Value::Bool(on)) => {
            EXPLOSIVE_AMMO.store(on, Ordering::Relaxed);
            Ok(Some(if on { "Explosive ammo on (aimed targets explode when shot)." } else { "Explosive ammo off." }.into()))
        }
        ("weapons.explosive_melee", Value::Bool(on)) => {
            EXPLOSIVE_MELEE.store(on, Ordering::Relaxed);
            Ok(Some(if on { "Explosive melee on." } else { "Explosive melee off." }.into()))
        }
        ("world.no_traffic", Value::Bool(on)) => {
            NO_TRAFFIC.store(on, Ordering::Relaxed);
            Ok(Some(if on { "No traffic on." } else { "Traffic restored." }.into()))
        }
        ("world.no_peds", Value::Bool(on)) => {
            NO_PEDS.store(on, Ordering::Relaxed);
            Ok(Some(if on { "No pedestrians on." } else { "Pedestrians restored." }.into()))
        }
        ("world.no_police", Value::Bool(on)) => {
            NO_POLICE.store(on, Ordering::Relaxed);
            asked(
                Request::NoPolice(on),
                if on { "No random police on." } else { "Random police restored." }.into(),
            )
        }
        ("world.blackout", Value::Bool(on)) => {
            BLACKOUT.store(on, Ordering::Relaxed);
            asked(
                Request::Blackout(on),
                if on { "Blackout on." } else { "Blackout off." }.into(),
            )
        }
        ("weather.wind", Value::Bool(on)) => {
            STRONG_WIND.store(on, Ordering::Relaxed);
            asked(
                Request::StrongWind(on),
                if on { "Strong wind on." } else { "Strong wind off." }.into(),
            )
        }
        ("misc.radio_off", Value::Bool(on)) => {
            RADIO_OFF.store(on, Ordering::Relaxed);
            asked(
                Request::RadioOff(on),
                if on { "Mobile radio off." } else { "Mobile radio on." }.into(),
            )
        }
        ("player.wanted", Value::Number(level)) => {
            let level = level.round().clamp(0.0, 6.0) as i32;
            // Shown at once; the title's answer replaces it at its next update.
            WANTED.store(level, Ordering::Relaxed);
            asked(Request::Wanted(level), format!("Asked for wanted level {level}."))
        }
        ("player.clear_wanted", _) => asked(Request::Wanted(0), "Asked for the wanted level to be cleared.".into()),
        ("player.god", Value::Bool(on)) => {
            // Shown at once; kept up on the title's thread while on.
            GOD.store(on, Ordering::Relaxed);
            asked(
                Request::God(on),
                if on { "God mode: the title is asked to make the player invincible." } else { "God mode off." }.into(),
            )
        }
        ("player.never_wanted", Value::Bool(on)) => {
            NEVER_WANTED.store(on, Ordering::Relaxed);
            Ok(Some(if on { "The wanted level is cleared whenever it rises." } else { "The wanted level is the title's again." }.into()))
        }
        ("time.hour", Value::Number(hour)) => {
            let hour = (hour.round() as i32).rem_euclid(24);
            asked(Request::Hour(hour), format!("Asked for {hour}:00."))
        }
        ("time.forward", _) => asked(Request::Hours(1), "Asked for an hour on.".into()),
        ("time.back", _) => asked(Request::Hours(-1), "Asked for an hour back.".into()),
        ("time.paused", Value::Bool(on)) => asked(
            Request::ClockPaused(on),
            if on { "Asked for the clock to stop." } else { "Asked for the clock to run." }.into(),
        ),
        ("time.system", Value::Bool(on)) => {
            CLOCK_SYNC.store(on, Ordering::Relaxed);
            Ok(Some(if on { "The time of day follows the PC's clock." } else { "The time of day is the title's again." }.into()))
        }
        ("weather.type", Value::Index(choice)) => {
            let Some(name) = WEATHER_NAMES.get(choice) else { return Some(Err("No such weather.".into())) };
            match game.weather().map(|w| (index_of(&w.hashes, joaat(name)), w.hashes.len())) {
                Some((Some(index), _)) => asked(Request::Weather(index as u32), format!("Asked for {name}.")),
                Some((None, count)) => Err(format!("The title has no weather type named {name} (it has {count} types).")),
                None => Err("The title's weather types are not loaded.".into()),
            }
        }
        ("weather.freeze", Value::Bool(on)) => asked(
            if on { Request::WeatherFreeze } else { Request::WeatherFree },
            if on { "Asked for the weather to stay as it is." } else { "Asked for the weather to run again." }.into(),
        ),
        _ => return None,
    })
}

/// Runs `LUCIAS_GAME_ACTIONS_RUN` on a thread of its own, which only queues.
fn run_script(script: Vec<(f32, Command)>) {
    let spawned = std::thread::Builder::new().name("lucias-game-actions".into()).spawn(move || {
        let start = std::time::Instant::now();
        for (at, command) in script {
            let wait = Duration::from_secs_f32(at).saturating_sub(start.elapsed());
            std::thread::sleep(wait);
            let request = match command {
                Command::Do(request) => request,
                Command::WeatherNamed(name) => {
                    let found = GAME.get().and_then(Game::weather).and_then(|w| index_of(&w.hashes, joaat(&name)));
                    match found {
                        Some(index) => Request::Weather(index as u32),
                        None => {
                            log(&format!("at {at} s: the title has no weather type named {name}"));
                            continue;
                        }
                    }
                }
            };
            log(&format!("at {at} s: asking {request:?} (updates so far: {})", FRAMES.load(Ordering::Relaxed)));
            ask(request);
        }
    });
    if spawned.is_err() {
        log("the script's thread could not be started");
    }
}

/// With `LUCIAS_GAME_ACTIONS=1`: finds the title's code in the image just mapped, hooks its cheat update and
/// lends the menu the actions. Nothing is changed in the title otherwise. Gives what it found of the title (for
/// who else reads it: `player_context`), `None` when it did not look.
///
/// # Safety
/// `base` is the title's executable `info` describes, mapped, and none of its code runs yet.
pub unsafe fn install(base: usize, info: &lucias_pe::ImageInfo) -> Option<Sites> {
    if !places::wanted() {
        return None;
    }
    // SAFETY: forwarded from this function's contract; the hook is a function of this program.
    let (sites, hooked) = unsafe { places::install(base, info, frame_hook as extern "win64" fn() as usize) };
    let found = sites.clone();
    start(base, info, sites, hooked);
    Some(found)
}

/// The rest of [`install`]: the actions, when the hook is in.
fn start(base: usize, info: &lucias_pe::ImageInfo, sites: Sites, hooked: Result<(), String>) {
    for line in &sites.missing {
        println!("game actions   not found: {line}");
    }
    if let Err(why) = hooked {
        println!("game actions   off: {why}");
        return;
    }
    let (Some(update), Some(defer)) = (sites.get(Site::CheatsUpdate), sites.get(Site::Defer)) else {
        return;
    };
    let game = Game {
        base,
        size: info.size_of_image as usize,
        // SAFETY: the addresses of the title's functions, found by their patterns.
        cheats_update: unsafe { std::mem::transmute::<usize, unsafe extern "win64" fn()>(base + update) },
        // SAFETY: as above.
        defer: unsafe {
            std::mem::transmute::<usize, unsafe extern "win64" fn(u32, *const Closure)>(base + defer)
        },
        sites,
        // SAFETY: `install`'s contract (the only caller): the mapped image, none of its code running yet.
        natives: unsafe { natives::find(base, info) },
    };
    println!(
        "game actions   natives: {} found by their handlers ({} hashes at two handlers, {} shapes outside a function)",
        game.natives.len(),
        game.natives.repeated,
        game.natives.unplaced
    );
    WORLD_ON.store(
        [PLAYER_PED_ID, GET_ENTITY_COORDS].iter().all(|&hash| game.natives.find(hash).is_some()),
        Ordering::Relaxed,
    );
    println!(
        "game actions   on ({}=1): the title's cheat update is hooked; {} of {} things found; log in {}",
        places::ENV,
        game.sites.count(),
        places::SITES,
        out_dir().display()
    );
    if GAME.set(game).is_err() {
        return;
    }
    lucias_menu::knobs::provide_game(lucias_menu::knobs::GameHook { available, value, apply });
    lucias_menu::knobs::provide_player(lucias_menu::knobs::PlayerHook {
        ready: || {
            let Some(game) = GAME.get() else {
                return Err("Game actions are not ready.".to_owned());
            };
            if [PLAYER_PED_ID, SET_ENTITY_COORDS].iter().all(|&hash| game.natives.find(hash).is_some()) {
                return game.ready(&[], true);
            }
            game.ready(&[Site::PlayerPed], true)
        },
        position: || position().ok_or_else(|| "Player position is not available yet.".to_owned()),
        heading,
        teleport: |to, hold_ms| {
            warp(to, hold_ms).unwrap_or_else(|| Err("Teleport is not available.".to_owned()))
        },
        place: |name| {
            if name != "vice" {
                return None;
            }
            let raw = std::env::var("LUCIAS_VICE_CITY").ok()?;
            let mut parts = raw.split(',').map(|s| s.trim().parse::<f32>().ok());
            Some([parts.next()??, parts.next()??, parts.next()??])
        },
    });
    if let Ok(text) = std::env::var("LUCIAS_GAME_ACTIONS_RUN") {
        match parse_script(&text) {
            Ok(script) => run_script(script),
            Err(why) => println!("game actions   LUCIAS_GAME_ACTIONS_RUN not used: {why}"),
        }
    }
}

#[cfg(test)]
mod spawn_tests {
    use super::{CallContext, call_native, model_key, murmur3_x64_128_low, spawn_call_target};

    /// Writes the sum of its arguments, their count and whether both slot arrays are 16-byte aligned (0) into
    /// its first three result slots, as a native handler writes its results.
    unsafe extern "win64" fn adder(context: *mut CallContext) {
        // SAFETY: `call_native`'s context and slots, alive through the call.
        unsafe {
            let c = &*context;
            let args = std::slice::from_raw_parts(c.args, c.count as usize);
            *c.ret = args.iter().sum();
            *c.ret.add(1) = c.count as u64;
            *c.ret.add(2) = (c.args as usize % 16 + c.ret as usize % 16) as u64;
        }
    }

    #[test]
    fn a_native_call_hands_its_handler_the_slots_and_the_count() {
        // SAFETY: a handler of this test's, which takes one call context.
        let out = unsafe { call_native(adder as unsafe extern "win64" fn(*mut CallContext) as usize, &[1, 2, 3]) };
        assert_eq!(out, [6, 3, 0, 0]);
        // SAFETY: as above.
        let none = unsafe { call_native(adder as unsafe extern "win64" fn(*mut CallContext) as usize, &[]) };
        assert_eq!(none, [0, 0, 0, 0]);
    }

    #[test]
    fn model_keys_are_murmur3_x64_128_of_the_lower_cased_name() {
        // The algorithm's published vectors (seed 0, h1): no tail, a tail of five, two blocks and a tail of 11.
        assert_eq!(murmur3_x64_128_low(b""), 0);
        assert_eq!(murmur3_x64_128_low(b"hello"), 0xcbd8_a7b3_41bd_9b02);
        assert_eq!(murmur3_x64_128_low(b"The quick brown fox jumps over the lazy dog"), 0xe34b_bc7b_bc07_1b6c);
        // A block and a tail of three.
        assert_eq!(murmur3_x64_128_low(b"0123456789abcdefXYZ"), 0x99d3_7502_6c4a_901d);
        assert_eq!(model_key("The quick brown fox jumps over the lazy dog"), 0xbce4_e9fe_e2ad_86b3);
        assert_eq!(model_key("SANCHEZ"), model_key("sanchez"));
    }

    #[test]
    fn a_vehicle_cheat_gives_the_spawn_it_calls() {
        // sub rsp, 28h; mov rcx, imm64; call rel32 (+0x40), from a handler at 0x1000.
        let mut code = vec![0x48, 0x83, 0xEC, 0x28, 0x48, 0xB9, 1, 2, 3, 4, 5, 6, 7, 8, 0xE8];
        code.extend_from_slice(&0x40i32.to_le_bytes());
        assert_eq!(spawn_call_target(&code, 0x1000), Some(0x1000 + 19 + 0x40));
        // A call backwards.
        code[15..19].copy_from_slice(&(-0x200i32).to_le_bytes());
        assert_eq!(spawn_call_target(&code, 0x1000), Some(0x1000 + 19 - 0x200));
        // Not the form: another register, a jump in place of the call, or too few bytes.
        let mut other = code.clone();
        other[5] = 0xBA;
        assert_eq!(spawn_call_target(&other, 0x1000), None);
        let mut jump = code.clone();
        jump[14] = 0xE9;
        assert_eq!(spawn_call_target(&jump, 0x1000), None);
        assert_eq!(spawn_call_target(&code[..18], 0x1000), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_hash_as_the_title_hashes_them() {
        assert_eq!(joaat("a"), 0xca2e9442);
        // The two weather names the title's own code asks for by hash.
        assert_eq!(joaat("RAIN"), 0x54a69840);
        assert_eq!(joaat("rain"), joaat("RAIN"));
        assert_eq!(joaat("SNOW"), 0xefb6eff6);
        // The menu's nine choices have nine different names.
        let mut hashes: Vec<u32> = WEATHER_NAMES.iter().map(|n| joaat(n)).collect();
        hashes.sort_unstable();
        hashes.dedup();
        assert_eq!(hashes.len(), WEATHER_NAMES.len());
    }

    #[test]
    fn a_weather_choice_is_found_by_its_name_in_the_titles_table() {
        let table = [joaat("CLEAR"), 0x1234_5678, joaat("RAIN"), joaat("THUNDER")];
        assert_eq!(index_of(&table, joaat("RAIN")), Some(2));
        assert_eq!(index_of(&table, joaat("Thunder")), Some(3));
        assert_eq!(index_of(&table, joaat("SMOG")), None);
        assert_eq!(index_of(&[], joaat("RAIN")), None);
    }

    #[test]
    fn the_spawn_items_are_the_nine_vehicle_cheats() {
        assert_eq!(SPAWNS.len() as u32, places::CHEATS - CHEAT_VEHICLES);
        const { assert!(CHEAT_HEALTH < CHEAT_VEHICLES) };
        // The menu's own ids, each once.
        let pages = lucias_menu::tree::pages();
        let ids: Vec<&str> = pages.iter().flat_map(|p| p.items.iter().map(|i| i.id)).collect();
        for id in SPAWNS {
            assert_eq!(ids.iter().filter(|i| **i == id).count(), 1, "{id}");
        }
        for id in [
            "player.heal",
            "player.wanted",
            "player.clear_wanted",
            "player.never_wanted",
            "time.hour",
            "time.forward",
            "time.back",
            "time.paused",
            "time.system",
            "weather.type",
            "weather.freeze",
        ] {
            assert!(ids.contains(&id), "{id}");
        }
    }

    #[test]
    fn script_commands_read() {
        let d = |r| Ok(Command::Do(r));
        assert_eq!(parse_command("info"), d(Request::Info));
        assert_eq!(parse_command(" cheat 2 "), d(Request::Cheat(2)));
        assert_eq!(parse_command("wanted 3"), d(Request::Wanted(3)));
        assert_eq!(parse_command("time 12"), d(Request::Time { hour: 12, minute: 0, second: 0 }));
        assert_eq!(parse_command("time 7 30 15"), d(Request::Time { hour: 7, minute: 30, second: 15 }));
        assert_eq!(parse_command("hours -2"), d(Request::Hours(-2)));
        assert_eq!(parse_command("pause 1"), d(Request::ClockPaused(true)));
        assert_eq!(parse_command("pause 0"), d(Request::ClockPaused(false)));
        assert_eq!(parse_command("weather 4"), d(Request::Weather(4)));
        assert_eq!(parse_command("weather free"), d(Request::WeatherFree));
        assert_eq!(parse_command("weather freeze"), d(Request::WeatherFreeze));
        assert_eq!(parse_command("weather RAIN"), Ok(Command::WeatherNamed("RAIN".into())));
        assert_eq!(
            parse_command("nudge 0 0 1.5"),
            d(Request::Warp { to: [0.0, 0.0, 1.5], relative: true, frames: 30 })
        );
        assert_eq!(
            parse_command("nudge 1 2 3 5000"),
            d(Request::Warp { to: [1.0, 2.0, 3.0], relative: true, frames: 600 })
        );
        assert_eq!(parse_command("spawn Sanchez"), d(Request::Spawn(model_key("sanchez"))));
        assert_eq!(parse_command("spawn 0x10d3"), d(Request::Spawn(0x10d3)));
        assert_eq!(parse_command("god 1"), d(Request::God(true)));
        assert_eq!(parse_command("god 0"), d(Request::God(false)));
        assert_eq!(parse_command("teleport 1 2.5 -3"), d(Request::Teleport { to: [1.0, 2.5, -3.0] }));
        assert_eq!(parse_command("lift 4"), d(Request::Lift(4.0)));
        assert_eq!(parse_command("native 0x6471F11FF69D8A77"), d(Request::Native { hash: 0x6471_F11F_F69D_8A77, args: vec![] }));
        assert_eq!(
            parse_command("native 0x10 1 -1 0xff"),
            d(Request::Native { hash: 0x10, args: vec![1, u64::MAX, 0xff] })
        );
        for wrong in [
            "", "fly", "cheat", "cheat x", "cheat -1", "wanted", "time", "weather", "nudge 1 2", "nudge 1 2 nan", "spawn",
            "spawn 0xzz", "god", "native", "native 10", "native 0x10 x", "teleport 1 2", "teleport 1 2 inf",
        ] {
            assert!(parse_command(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn a_script_is_times_and_commands() {
        let script = parse_script("90:info; 95.5: time 12 0 0 ;100:weather RAIN;").unwrap();
        assert_eq!(script.len(), 3);
        assert_eq!(script[0], (90.0, Command::Do(Request::Info)));
        assert_eq!(script[1].0, 95.5);
        assert_eq!(script[2].1, Command::WeatherNamed("RAIN".into()));
        assert!(parse_script("").unwrap().is_empty());
        for wrong in ["info", "x:info", "-1:info", "5:fly", "5"] {
            assert!(parse_script(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn times_of_day_are_checked() {
        assert!(valid_time(0, 0, 0) && valid_time(23, 59, 59));
        assert!(!valid_time(24, 0, 0) && !valid_time(-1, 0, 0) && !valid_time(0, 60, 0) && !valid_time(0, 0, 60));
        let (hour, minute, second) = local_time();
        assert!(valid_time(hour, minute, second));
    }

    /// The deferred call's three functions as the title's queue uses them: the argument copied into storage
    /// of the queue's, and the work a no-op while no title is there.
    #[test]
    fn the_closure_copies_its_ticket_and_does_nothing_without_a_title() {
        let closure = Closure {
            data: TICKET.as_ptr().cast(),
            call: deferred,
            copy: copy_ticket,
            drop: drop_ticket,
        };
        assert_eq!(std::mem::size_of::<Closure>(), 32);
        TICKET.store(0x1122_3344, Ordering::Relaxed);
        let mut storage = [0u32; 4];
        // SAFETY: our own functions on our own memory, as the queue calls them.
        unsafe {
            (closure.copy)(storage.as_mut_ptr(), closure.data);
            (closure.copy)(std::ptr::null_mut(), closure.data);
            if GAME.get().is_none() {
                (closure.call)(storage.as_mut_ptr());
            }
            (closure.drop)(storage.as_mut_ptr());
        }
        assert_eq!(storage[0], 0x1122_3344);
        assert!(available("player.wanted").is_none() || on());
    }
}
