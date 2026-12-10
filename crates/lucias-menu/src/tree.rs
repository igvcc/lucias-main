//! Lucias's pages, grouped as classic single-player trainers group them,
//! and the backend behind them: the runtime's own settings for what the
//! runtime can do itself (DLSS's sharpness, the numbers panel, screenshots,
//! recording, the frame-rate cap, the title's clock rate), [`GameActions`]
//! for what needs the title's scripts.

use std::sync::atomic::Ordering;

use crate::actions::GameActions;
use crate::knobs::{self, Cap};
use crate::model::{Backend, Id, Item, Kind, Page, Value};

const MAIN: usize = 0;
const PLAYER: usize = 1;
const VEHICLE: usize = 2;
const SPAWN: usize = 3;
const WEAPONS: usize = 4;
const WORLD: usize = 5;
const TIME: usize = 6;
const WEATHER: usize = 7;
const TELEPORT: usize = 8;
const MISC: usize = 9;
const SETTINGS: usize = 10;
const DISPLAY: usize = 11;
const MENU: usize = 12;
const WARDROBE: usize = 13;
const TUNING: usize = 14;

// (The Lua mods' page, when the mods run, was the first page after Lucias's
// own, and the mods' pages followed it: `crate::mods` is not in this tree.)

/// Frame-rate caps offered: the title's own pace, frames a second, none.
const CAPS: [&str; 8] = ["Game", "30", "40", "60", "90", "120", "144", "None"];
const WEATHERS: [&str; 9] = [
    "Extra sunny",
    "Clear",
    "Clouds",
    "Overcast",
    "Foggy",
    "Rain",
    "Thunder",
    "Smog",
    "Windy",
];
const OUTFITS: [&str; 6] = [
    "Default",
    "Outfit 2",
    "Outfit 3",
    "Outfit 4",
    "Outfit 5",
    "Outfit 6",
];

const fn toggle(id: Id, label: &'static str, help: &'static str) -> Item {
    Item::new(id, label, help, Kind::Toggle)
}
const fn action(id: Id, label: &'static str, help: &'static str) -> Item {
    Item::new(id, label, help, Kind::Action)
}
const fn page(id: Id, label: &'static str, help: &'static str, to: usize) -> Item {
    Item::new(id, label, help, Kind::Submenu(to))
}

/// The pages; the first is the main menu.
pub fn pages() -> Vec<Page> {
    let mut pages = vec![
        Page {
            title: "",
            items: Vec::new()
        };
        TUNING + 1
    ];
    pages[MAIN] = Page {
        title: "Main menu",
        items: vec![
            page(
                "go.player",
                "Player",
                "Health, wanted level and abilities.",
                PLAYER,
            ),
            page(
                "go.vehicle",
                "Vehicle",
                "Spawn, repair and tune vehicles.",
                VEHICLE,
            ),
            page("go.weapons", "Weapons", "Weapons and ammunition.", WEAPONS),
            page(
                "go.world",
                "World",
                "The game's speed, gravity and traffic.",
                WORLD,
            ),
            page("go.time", "Time", "The time of day.", TIME),
            page("go.weather", "Weather", "The weather.", WEATHER),
            page("go.teleport", "Teleport", "Move the player.", TELEPORT),
            page(
                "go.misc",
                "Misc",
                "Screenshots, frame recording and the frame-rate cap.",
                MISC,
            ),
            page(
                "go.settings",
                "Settings",
                "Display settings and the menu itself.",
                SETTINGS,
            ),
        ],
    };
    pages[PLAYER] = Page {
        title: "Player",
        items: vec![
            toggle("player.god", "God mode", "The player takes no damage."),
            toggle(
                "player.never_wanted",
                "Never wanted",
                "The police never come after the player.",
            ),
            Item::new(
                "player.wanted",
                "Wanted level",
                "Set the wanted level.",
                Kind::Number {
                    min: 0.0,
                    max: 5.0,
                    step: 1.0,
                    decimals: 0,
                    suffix: "",
                },
            ),
            action(
                "player.clear_wanted",
                "Clear wanted level",
                "Lose the police at once.",
            ),
            action("player.heal", "Heal and armour", "Full health and armour."),
            action("player.cash_100k", "Add $100,000", "Add $100,000 cash to the player."),
            action("player.cash_1m", "Add $1,000,000", "Add $1,000,000 cash to the player."),
            toggle(
                "player.stamina",
                "Unlimited stamina",
                "Run and swim without tiring.",
            ),
            toggle("player.fast_run", "Fast run", "Run faster."),
            toggle("player.fast_swim", "Fast swim", "Swim faster."),
            toggle("player.super_jump", "Super jump", "Jump far higher."),
            toggle(
                "player.invisible",
                "Invisible",
                "Others cannot see the player.",
            ),
            toggle(
                "player.noiseless",
                "Noiseless",
                "The player makes no noise.",
            ),
            toggle(
                "player.no_ragdoll",
                "No ragdoll",
                "The player does not fall over.",
            ),
            page(
                "go.wardrobe",
                "Wardrobe",
                "Change clothing by numbers and strip.",
                WARDROBE,
            ),
        ],
    };
    pages[VEHICLE] = Page {
        title: "Vehicle",
        items: vec![
            page(
                "go.spawn",
                "Spawn vehicle",
                "Pick a kind of vehicle to spawn.",
                SPAWN,
            ),
            action("vehicle.repair", "Repair", "Fix the current vehicle."),
            action("vehicle.clean", "Clean", "Wash the current vehicle."),
            action(
                "vehicle.flip",
                "Flip upright",
                "Put the current vehicle back on its wheels.",
            ),
            toggle(
                "vehicle.god",
                "Indestructible",
                "The current vehicle takes no damage.",
            ),
            toggle("vehicle.boost", "Speed boost", "Faster acceleration."),
            toggle(
                "vehicle.seatbelt",
                "Seatbelt",
                "Never thrown through the windscreen.",
            ),
            action(
                "vehicle.paint",
                "Random paint",
                "A new colour for the current vehicle.",
            ),
            toggle(
                "vehicle.spawn_inside",
                "Spawn inside",
                "Spawned vehicles are entered at once.",
            ),
        ],
    };
    pages[SPAWN] = Page {
        title: "Spawn vehicle",
        items: vec![
            action(
                "spawn.sports",
                "Sports car",
                "A sports car beside the player.",
            ),
            action("spawn.super", "Super car", "A super car beside the player."),
            action(
                "spawn.muscle",
                "Muscle car",
                "A muscle car beside the player.",
            ),
            action("spawn.suv", "SUV", "An SUV beside the player."),
            action(
                "spawn.offroad",
                "Off-road",
                "An off-road vehicle beside the player.",
            ),
            action(
                "spawn.bike",
                "Motorcycle",
                "A motorcycle beside the player.",
            ),
            action("spawn.boat", "Boat", "A boat, on water."),
            action(
                "spawn.heli",
                "Helicopter",
                "A helicopter beside the player.",
            ),
            action("spawn.plane", "Plane", "A small plane beside the player."),
            action("spawn.model.banshee", "Model: Banshee", "Bravado Banshee."),
            action("spawn.model.sultan", "Model: Sultan", "Karin Sultan."),
            action("spawn.model.dominator", "Model: Dominator", "Vapid Dominator."),
            action("spawn.model.buffalo", "Model: Buffalo", "Bravado Buffalo."),
            action("spawn.model.astron", "Model: Astron", "Pfister Astron."),
            action("spawn.model.baller8", "Model: Baller ST-D", "Gallivanter Baller ST-D."),
            action("spawn.model.bison", "Model: Bison", "Bravado Bison."),
            action("spawn.model.rebel", "Model: Rebel", "Karin Rebel."),
            action("spawn.model.bandito", "Model: Bandito", "'77 BF Bandito."),
            action("spawn.model.avarus", "Model: Avarus", "LCC Avarus motorcycle."),
            action("spawn.model.apc", "Model: APC", "Hauners APC."),
            action("spawn.model.azure", "Model: Seashark Azure", "Seashark Azure."),
            action("spawn.model.airgator", "Model: Airgator", "Airgator Airboat 09."),
            action("spawn.model.buzzard", "Model: Buzzard", "Buzzard helicopter."),
            action("spawn.model.maverick", "Model: Maverick", "Maverick helicopter."),
            action("spawn.model.216cstreamer", "Model: Streamer 216-C", "Streamer 216-C plane."),
        ],
    };
    pages[WEAPONS] = Page {
        title: "Weapons",
        items: vec![
            action(
                "weapons.all",
                "Get all weapons",
                "Every weapon, with ammunition.",
            ),
            toggle(
                "weapons.infinite_ammo",
                "Infinite ammo",
                "Ammunition never runs out.",
            ),
            toggle("weapons.no_reload", "No reload", "The clip never empties."),
            toggle(
                "weapons.fire",
                "Fire ammo",
                "Bullets set what they hit alight.",
            ),
            toggle("weapons.explosive", "Explosive ammo", "Bullets explode."),
            toggle(
                "weapons.explosive_melee",
                "Explosive melee",
                "Punches explode.",
            ),
            action("weapons.remove", "Remove all weapons", "Empty hands."),
        ],
    };
    pages[WORLD] = Page {
        title: "World",
        items: vec![
            Item::new(
                "world.speed",
                "Game speed",
                "Rate of the title's clock (QueryPerformanceCounter). Experimental: what the title times with other clocks keeps its pace.",
                Kind::Number {
                    min: 0.1,
                    max: 2.0,
                    step: 0.1,
                    decimals: 1,
                    suffix: "x",
                },
            ),
            toggle(
                "world.slow_motion",
                "Slow motion",
                "The title's clock at a third of its rate (experimental, as Game speed).",
            ),
            toggle("world.moon_gravity", "Moon gravity", "Low gravity."),
            toggle("world.no_traffic", "No traffic", "Empty roads."),
            toggle("world.no_peds", "No pedestrians", "Empty pavements."),
            toggle("world.no_police", "No random police", "No police patrols."),
            toggle("world.blackout", "Blackout", "City lights off."),
            action(
                "world.discover_map",
                "Discover all map",
                "Reveal the entire map (fog of war).",
            ),
        ],
    };
    pages[TIME] = Page {
        title: "Time",
        items: vec![
            Item::new(
                "time.hour",
                "Hour",
                "Set the time of day.",
                Kind::Number {
                    min: 0.0,
                    max: 23.0,
                    step: 1.0,
                    decimals: 0,
                    suffix: ":00",
                },
            ),
            action("time.forward", "Hour forward", "One hour on."),
            action("time.back", "Hour back", "One hour back."),
            toggle(
                "time.paused",
                "Clock paused",
                "The time of day stands still.",
            ),
            toggle(
                "time.system",
                "Sync with system",
                "The time of day follows the PC's clock.",
            ),
        ],
    };
    pages[WEATHER] = Page {
        title: "Weather",
        items: vec![
            Item::new(
                "weather.type",
                "Weather",
                "Pick the weather.",
                Kind::Choice(&WEATHERS),
            ),
            toggle(
                "weather.freeze",
                "Freeze weather",
                "The weather does not change.",
            ),
            toggle("weather.wind", "Strong wind", "Wind at its strongest."),
        ],
    };
    pages[TELEPORT] = Page {
        title: "Teleport",
        items: vec![
            toggle(
                "teleport.noclip",
                "Noclip",
                "Fly through walls (WASD, Space/Ctrl, Shift).",
            ),
            action(
                "teleport.waypoint",
                "To waypoint",
                "To the waypoint set on the map.",
            ),
            action(
                "teleport.save",
                "Save position (Slot 1)",
                "Remember where the player is (persisted across restarts).",
            ),
            action(
                "teleport.load",
                "Load position (Slot 1)",
                "Back to Slot 1.",
            ),
            action(
                "teleport.save2",
                "Save position (Slot 2)",
                "Remember where the player is in Slot 2.",
            ),
            action(
                "teleport.load2",
                "Load position (Slot 2)",
                "Back to Slot 2.",
            ),
            action(
                "teleport.save3",
                "Save position (Slot 3)",
                "Remember where the player is in Slot 3.",
            ),
            action(
                "teleport.load3",
                "Load position (Slot 3)",
                "Back to Slot 3.",
            ),
            action("teleport.forward", "Forward 10 m", "A short hop forward."),
            action(
                "teleport.vice",
                "To Vice City",
                "To the position in LUCIAS_VICE_CITY (x,y,z in metres), held in place for a few seconds while the ground loads.",
            ),
        ],
    };
    pages[WARDROBE] = Page {
        title: "Wardrobe",
        items: vec![
            Item::new(
                "wardrobe.preset",
                "Outfit preset",
                "Pick one of the character's stored outfits (Jason / Lucia).",
                Kind::Choice(&OUTFITS),
            ),
            action(
                "wardrobe.apply",
                "Apply outfit",
                "Applies the selected outfit preset to the player.",
            ),
            action(
                "wardrobe.reset",
                "Reset default outfit",
                "Restores the character's default outfit and prop visibility.",
            ),
            action(
                "wardrobe.strip",
                "Remove clothing (strip)",
                "Removes worn clothing kits and knocks off hats/props (keeps body/head).",
            ),
            action(
                "wardrobe.props",
                "Knock off hat & props",
                "Knocks off the player's hat, glasses and accessories.",
            ),
            action(
                "wardrobe.clean",
                "Clean clothes",
                "Clears blood, wetness and dirt from the player's outfit.",
            ),
            Item::new(
                "wardrobe.wet",
                "Outfit wetness",
                "Sets outfit wetness level (0.0 dry to 1.0 soaked).",
                Kind::Number {
                    min: 0.0,
                    max: 1.0,
                    step: 0.1,
                    decimals: 1,
                    suffix: "",
                },
            ),
            Item::new(
                "wardrobe.sweat",
                "Sweat level",
                "Sets ped sweat intensity (0 to 100).",
                Kind::Number {
                    min: 0.0,
                    max: 100.0,
                    step: 10.0,
                    decimals: 0,
                    suffix: "",
                },
            ),
            Item::new(
                "wardrobe.alpha",
                "Player opacity",
                "Sets player opacity (0 invisible to 255 solid).",
                Kind::Number {
                    min: 0.0,
                    max: 255.0,
                    step: 15.0,
                    decimals: 0,
                    suffix: "",
                },
            ),
            Item::new(
                "wardrobe.component",
                "Kit index (remove)",
                "Index of an equipped clothing kit to remove individually (0..63).",
                Kind::Number {
                    min: 0.0,
                    max: 63.0,
                    step: 1.0,
                    decimals: 0,
                    suffix: "",
                },
            ),
            action(
                "wardrobe.remove_kit",
                "Remove selected kit",
                "Removes the single equipped clothing kit at the index above.",
            ),
        ],
    };
    pages[MISC] = Page {
        title: "Misc",
        items: vec![
            action(
                "misc.screenshot",
                "Save screenshot",
                "Saves the next frame, without the menu, as a PNG (LUCIAS_SCREENSHOTS, else screenshots beside the runtime).",
            ),
            toggle(
                "misc.record",
                "Frame recording",
                "Saves every presented frame into LUCIAS_CAPTURE while on (as a file named rec there does).",
            ),
            Item::new(
                "misc.fps_cap",
                "Frame-rate cap",
                "Frames a second at most (LUCIAS_FPS_CAP; the F1 menu's FRAME RATE CAP is the same setting). Game: the title's own pace. None: as fast as it renders.",
                Kind::Choice(&CAPS),
            ),
            toggle(
                "misc.radio_off",
                "Mobile radio off",
                "No radio outside vehicles.",
            ),
        ],
    };
    pages[SETTINGS] = Page {
        title: "Settings",
        items: vec![
            page(
                "go.display",
                "Display",
                "The FPS panel and Steady 30.",
                DISPLAY,
            ),
            page("go.menu", "Menu", "The menu's size.", MENU),
            page(
                "go.tuning",
                "Tuning",
                "Speed and memory settings that take effect at once, to try what helps on this PC.",
                TUNING,
            ),
            action("settings.about", "About", "What this menu is."),
        ],
    };
    pages[DISPLAY] = Page {
        title: "Display",
        items: vec![
            Item::new(
                "display.sharpen",
                "Sharpen strength",
                "DLSS's sharpening of the game's picture, 0 to 1 (LUCIAS_DLSS_SHARPNESS; the F1 menu's DLSS SHARPNESS is the same setting).",
                Kind::Number {
                    min: 0.0,
                    max: 1.0,
                    step: 0.05,
                    decimals: 2,
                    suffix: "",
                },
            ),
            toggle(
                "display.panel",
                "FPS panel",
                "The frame-rate and memory panel in the corner (F3 too).",
            ),
            toggle(
                "display.steady_30",
                "Steady 30 (frame gen)",
                "A frame every 33 ms: the game renders 15 a second and frame generation (2x) makes the rest. Measured on an RTX 3070: 0 hitches a minute (7 without), half the card's load. The time left over loads textures sooner.",
            ),
            toggle(
                "display.steady_40",
                "EXP: Steady 40 (frame gen)",
                "A frame every 25 ms: the game renders 20 a second, frame generation (2x) the rest. Holds where the game renders 20 or more most of the time.",
            ),
        ],
    };
    pages[TUNING] = Page {
        title: "Tuning",
        items: vec![
            Item::new(
                "tune.room",
                "Texture room on the card",
                "How much of the card's memory budget textures may fill. Lower: less spills into the PC's memory (8 GB cards with frame generation), textures sharp a little later.",
                Kind::Number { min: 50.0, max: 95.0, step: 5.0, decimals: 0, suffix: " %" },
            ),
            Item::new(
                "tune.soft",
                "Texture copies kept in RAM",
                "Past this, copies of textures idle for 5 s are let go. Lower: less RAM used on 16 GB PCs.",
                Kind::Number { min: 1000.0, max: 6000.0, step: 250.0, decimals: 0, suffix: " MB" },
            ),
            Item::new(
                "tune.pass",
                "Texture time a frame",
                "How long a frame may spend bringing textures in. Higher: textures sooner, frames may take longer.",
                Kind::Number { min: 2.0, max: 40.0, step: 2.0, decimals: 0, suffix: " ms" },
            ),
            Item::new(
                "tune.compile",
                "Compiles at once (low RAM)",
                "Shader compiles that may run together while free memory is low. Higher: shorter stalls on new effects, more RAM for a moment.",
                Kind::Number { min: 1.0, max: 4.0, step: 1.0, decimals: 0, suffix: "" },
            ),
            Item::new(
                "tune.screen_wait",
                "Max wait for new screen effects",
                "How long the game stands still for a new full-screen effect's shader (start: 10000 ms). Shorter: no freeze, the frame may show without that effect for a moment.",
                Kind::Number { min: 50.0, max: 10000.0, step: 250.0, decimals: 0, suffix: " ms" },
            ),
            toggle(
                "tune.spare",
                "Spare frame time to textures",
                "Under a frame cap (Steady 30, FPS cap), the time a frame has left over brings textures in.",
            ),
            toggle(
                "tune.submit_core",
                "EXP: Submit thread on its own core",
                "The thread every frame waits for gets one physical core to itself (no second thread on it). For 6+ core CPUs with SMT, as a Ryzen 5900X.",
            ),
            Item::new(
                "tune.audio",
                "Audio decoder priority",
                "0 normal, 1 above normal, 2 highest (default), 3 time critical. Higher: sound stays smooth while the processor is busy.",
                Kind::Number { min: 0.0, max: 3.0, step: 1.0, decimals: 0, suffix: "" },
            ),
            toggle(
                "tune.coalesce",
                "EXP: Skip repeated state calls",
                "A list call that sets the same state again right after itself is not translated twice. Less work for the translating threads.",
            ),
            toggle(
                "tune.exp_late_fence",
                "EXP: Don't hold work behind sent fences",
                "Experimental (from VIctory-xmem, not measured there). Work waiting for a fence whose signal is already sent to the card goes on without the CPU waiting. Off if anything looks wrong.",
            ),
            toggle(
                "tune.exp_due_index",
                "EXP: Texture due index (next start)",
                "Experimental, from the next start. The texture queue looks only at textures due now instead of all of them. Measured on an RTX 3060: frames 82.9 -> 77.8 ms.",
            ),
            toggle(
                "tune.next_pack_small",
                "EXP (next start): Pack small card buffers",
                "The card-side hashes of copies share one buffer: about 190 MB less video memory. Was off while a rainbow-texture fault was looked for; watch textures.",
            ),
            toggle(
                "tune.next_off_line",
                "EXP (next start): Slots off the line thread",
                "Texture slots written by the sending thread, not the preparing one: about 1.7 ms shorter frames where measured. Was off while a rainbow-texture fault was looked for.",
            ),
            toggle(
                "tune.next_no_mirror",
                "EXP (next start): Release idle CPU mirrors",
                "Copies no shader wrote for 1,800 frames (about 90 s) give their system-memory mirror back. Against memory growing in long sessions.",
            ),
            toggle(
                "tune.next_lazy_back",
                "EXP (next start): Lazy copy-back",
                "What shaders write stays on the card until the CPU touches it: less copied back each frame.",
            ),
            toggle(
                "tune.next_present_queue",
                "EXP (next start): Present queue",
                "Presents go through a queue of their own. Measured on an RTX 3070 / Ryzen 9 5900X: same fps, but frame-to-frame variability 4.5 -> 38 ms and 1 % low 17.7 -> 12.1 fps; distant trees flickered too. Leave off.",
            ),
            Item::new(
                "tune.next_land_threads",
                "EXP (next start): Landing threads",
                "Threads that bring the card's results back and run the heap-view pass (start: a quarter of the processor's threads, at most 4). 8 on a Ryzen 9 5900X: lists waited 70 -> 28 ms for that pass in 3 frames, fps the same.",
                Kind::Number { min: 1.0, max: 16.0, step: 1.0, decimals: 0, suffix: "" },
            ),
            Item::new(
                "tune.next_frames_ahead",
                "EXP (next start): Frames ahead",
                "How many frames the game may run ahead of what is sent to the card (start: 1). 2: steadier frame times, one frame more latency; 0: least latency.",
                Kind::Number { min: 0.0, max: 3.0, step: 1.0, decimals: 0, suffix: "" },
            ),
            Item::new(
                "tune.next_window_kb",
                "EXP (next start): Memory window size",
                "Copies of the game's memory outside buffers are cut in windows of this size (KB). 4096 held ~4 GB of the card in a 2 h session, about half of it never read; 1024 or 256 may hold less.",
                Kind::Number { min: 256.0, max: 4096.0, step: 768.0, decimals: 0, suffix: " KB" },
            ),
            Item::new(
                "tune.next_list_threads",
                "EXP (next start): List threads",
                "Threads translating the game's command lists (now half the processor's threads, at most 16). Fewer leave cores to the game and its sound; more translate faster.",
                Kind::Number { min: 2.0, max: 16.0, step: 1.0, decimals: 0, suffix: "" },
            ),
            toggle(
                "tune.fg_rearm",
                "Restart frame gen after stalls",
                "Frame generation that shows no generated frames after a stall is switched off and on again.",
            ),
        ],
    };
    pages[MENU] = Page {
        title: "Menu",
        items: vec![Item::new(
            "menu.scale",
            "Menu size",
            "The menu's size against the picture's height.",
            Kind::Number {
                min: 0.6,
                max: 1.6,
                step: 0.05,
                decimals: 2,
                suffix: "x",
            },
        )],
    };
    pages
}


/// Why a runtime feature is missing.
const NO_TUNE: &str = "Not available: the renderer of this run does not offer it.";
const NO_STEADY: &str = "Not available: the renderer of this run does not offer it.";
const NO_PANEL: &str =
    "Not in this build: the FPS panel is part of diagnostics builds (--features diagnostics).";
const NO_RECORD: &str =
    "Not available: frame recording needs a diagnostics build and LUCIAS_CAPTURE set to a folder.";
const NO_CLOCK: &str = "Not available: the title's clock is not the runtime's in this run (lucias_menu=0, or no title loaded).";
const NO_SHARPNESS: &str = "Not available: DLSS sharpening cannot be changed in this build (nothing reads LUCIAS_DLSS_SHARPNESS).";
const NO_CAP: &str = "Not available: nothing is presented by this runtime yet.";
const NO_SHOT: &str = "Not in this build: screenshots are read back by the diagnostics builds' frame capture (--features diagnostics).";

/// The backend: runtime settings, else the game's scripts.
pub struct Lucias {
    pub game: Box<dyn GameActions>,
    /// The rate before slow motion went on.
    before_slow: f64,
}

impl Lucias {
    pub fn new(game: Box<dyn GameActions>) -> Lucias {
        Lucias {
            game,
            before_slow: 1.0,
        }
    }
}

/// The cap of `CAPS[index]`.
fn cap_of(index: usize) -> Cap {
    match CAPS.get(index) {
        Some(&"None") => Cap::Unlimited,
        Some(c) => c.parse().map_or(Cap::Title, Cap::Fps),
        None => Cap::Title,
    }
}

/// Where `cap` is among `CAPS`; a rate that is not offered (set with
/// `LUCIAS_FPS_CAP` or in the F1 menu) shows as the nearest that is.
fn cap_index(cap: Cap) -> usize {
    match cap {
        Cap::Title => 0,
        Cap::Unlimited => CAPS.len() - 1,
        Cap::Fps(n) => CAPS
            .iter()
            .enumerate()
            .filter_map(|(i, c)| Some((i, c.parse::<u32>().ok()?)))
            .min_by_key(|(_, c)| c.abs_diff(n))
            .map_or(0, |(i, _)| i),
    }
}

impl Backend for Lucias {
    fn value(&self, id: Id) -> Value {
        match id {
            "display.sharpen" => {
                // Rounded to the item's two decimals: the owner keeps it as
                // a text read as an f32.
                let v = f64::from(knobs::SHARPNESS.get().unwrap_or(0.0));
                Value::Number((v.clamp(0.0, 1.0) * 100.0).round() / 100.0)
            }
            "display.panel" => Value::Bool(knobs::PANEL.get().unwrap_or(false)),
            "display.steady_30" => Value::Bool(knobs::STEADY_30.get().unwrap_or(false)),
            "display.steady_40" => Value::Bool(knobs::STEADY_40.get().unwrap_or(false)),
            "tune.spare" | "tune.fg_rearm" | "tune.submit_core" | "tune.coalesce" | "tune.exp_late_fence"
            | "tune.exp_due_index" | "tune.next_pack_small" | "tune.next_off_line" | "tune.next_no_mirror"
            | "tune.next_lazy_back" | "tune.next_present_queue" => {
                Value::Bool(knobs::tune().and_then(|t| (t.get)(id)).is_some_and(|v| v >= 0.5))
            }
            "tune.audio" => knobs::AUDIO_PRIORITY.get().map_or(Value::None, |v| Value::Number(f64::from(v))),
            id if id.starts_with("tune.") => {
                knobs::tune().and_then(|t| (t.get)(id)).map_or(Value::None, Value::Number)
            }
            "misc.record" => Value::Bool(knobs::RECORD.get().unwrap_or(false)),
            "misc.fps_cap" => Value::Index(cap_index(knobs::FPS_CAP.get().unwrap_or(Cap::Title))),
            "menu.scale" => Value::Number(f64::from(knobs::MENU_SCALE.get())),
            "world.speed" => Value::Number(knobs::clock::rate()),
            "world.slow_motion" => Value::Bool((knobs::clock::rate() - 1.0 / 3.0).abs() < 1e-6),
            id if id.starts_with("go.") || id == "misc.screenshot" || id == "settings.about" => {
                Value::None
            }
            id => self.game.value(id),
        }
    }

    fn set(&mut self, id: Id, value: Value) -> Result<Option<String>, String> {
        match (id, value) {
            ("display.sharpen", Value::Number(v)) => {
                knobs::SHARPNESS.set((v as f32).clamp(0.0, 1.0))?
            }
            ("display.panel", Value::Bool(on)) => knobs::PANEL.set(on)?,
            ("display.steady_30", Value::Bool(on)) => knobs::STEADY_30.set(on)?,
            ("display.steady_40", Value::Bool(on)) => knobs::STEADY_40.set(on)?,
            (id, Value::Bool(on)) if id.starts_with("tune.") => {
                let hook = knobs::tune().ok_or(NO_TUNE)?;
                return (hook.set)(id, f64::from(u8::from(on))).map(Some);
            }
            ("tune.audio", Value::Number(v)) => {
                knobs::AUDIO_PRIORITY.set(v as f32)?;
                return Ok(Some(format!("Audio decoder priority {}.", v.round())));
            }
            (id, Value::Number(v)) if id.starts_with("tune.") => {
                let hook = knobs::tune().ok_or(NO_TUNE)?;
                return (hook.set)(id, v).map(Some);
            }
            ("misc.record", Value::Bool(on)) => {
                knobs::RECORD.set(on)?;
                return Ok(Some(
                    if on {
                        "Recording every frame."
                    } else {
                        "Recording stopped."
                    }
                    .into(),
                ));
            }
            ("misc.fps_cap", Value::Index(i)) => knobs::FPS_CAP.set(cap_of(i))?,
            ("menu.scale", Value::Number(v)) => knobs::MENU_SCALE.set(v as f32),
            ("world.speed", Value::Number(v)) => {
                knobs::clock::set_rate(v, knobs::clock::host_now())
            }
            ("world.slow_motion", Value::Bool(on)) => {
                let rate = if on {
                    self.before_slow = knobs::clock::rate();
                    1.0 / 3.0
                } else {
                    self.before_slow
                };
                knobs::clock::set_rate(rate, knobs::clock::host_now());
            }
            ("misc.screenshot", _) => {
                let folder = knobs::screenshot_folder();
                let path = folder.join(format!("Lucias-{}.png", stamp()));
                knobs::ask_screenshot(path.clone());
                return Ok(Some(format!("Saving {}", path.display())));
            }
            ("settings.about", _) => {
                return Ok(Some(format!(
                    "Lucias {} trainer menu. F4 opens and closes it; arrows or the number pad move, Enter or 5 selects, Backspace or 0 goes back. Single player only.",
                    env!("CARGO_PKG_VERSION")
                )));
            }
            (id, value) if !id.starts_with("go.") => return self.game.apply(id, value),
            _ => {}
        }
        Ok(None)
    }

    fn available(&self, id: Id) -> Result<(), String> {
        match id {
            id if id.starts_with("go.") => Ok(()),
            "menu.scale" | "settings.about" => Ok(()),
            "display.sharpen" if !knobs::SHARPNESS.there() => Err(NO_SHARPNESS.into()),
            "misc.fps_cap" if !knobs::FPS_CAP.there() => Err(NO_CAP.into()),
            "misc.screenshot" if !knobs::screenshots_there() => Err(NO_SHOT.into()),
            "display.panel" if !knobs::PANEL.there() => Err(NO_PANEL.into()),
            "misc.record" if !knobs::RECORD.there() => Err(NO_RECORD.into()),
            "display.steady_30" if !knobs::STEADY_30.there() => Err(NO_STEADY.into()),
            "display.steady_40" if !knobs::STEADY_40.there() => Err(NO_STEADY.into()),
            "tune.audio" if !knobs::AUDIO_PRIORITY.there() => Err("Not available: no audio decoded yet in this run.".into()),
            "tune.audio" => Ok(()),
            id if id.starts_with("tune.") => knobs::tune().map(|_| ()).ok_or_else(|| NO_TUNE.into()),
            "display.sharpen" | "misc.fps_cap" | "misc.screenshot" | "display.panel"
            | "misc.record" | "display.steady_30" | "display.steady_40" => Ok(()),
            "world.speed" | "world.slow_motion"
                if !knobs::clock::HOOKED.load(Ordering::Relaxed) =>
            {
                Err(NO_CLOCK.into())
            }
            "world.speed" | "world.slow_motion" => Ok(()),
            id => self.game.available(id),
        }
    }
}

/// The local time as `YYYYMMDD-HHMMSS-mmm`, from the system clock (UTC: the
/// standard library has no time zones; good enough to order files).
fn stamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}-{:03}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        now.subsec_millis()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::NotYet;
    use crate::model::{Input, Menu, Right};

    #[test]
    fn every_submenu_points_at_a_page_and_ids_are_unique() {
        let pages = pages();
        let mut ids = std::collections::HashSet::new();
        for p in &pages {
            assert!(!p.title.is_empty() && !p.items.is_empty(), "{}", p.title);
            for item in &p.items {
                assert!(ids.insert(item.id), "{} twice", item.id);
                if let Kind::Submenu(to) = item.kind {
                    assert!(to < pages.len() && to != 0);
                }
            }
        }
        let main: Vec<_> = pages[MAIN].items.iter().map(|i| i.label).collect();
        assert_eq!(
            main,
            [
                "Player", "Vehicle", "Weapons", "World", "Time", "Weather", "Teleport", "Misc",
                "Settings"
            ]
        );
    }

    #[test]
    fn script_features_say_why_they_are_not_there() {
        let mut b = Lucias::new(Box::new(NotYet));
        let mut m = Menu::new(pages(), 11);
        m.handle(Input::Toggle, &mut b);
        m.handle(Input::Select, &mut b); // Player
        let v = m.view(&b);
        assert_eq!(v.caption, "PLAYER");
        assert!(!v.rows[0].enabled);
        assert!(v.footer_warns && v.footer.contains("LUCIAS_GAME_ACTIONS"));
        m.handle(Input::Select, &mut b);
        assert!(m.view(&b).footer.starts_with("Not available"));
    }

    /// Stand-ins for the renderer's settings: the owned settings are
    /// provided once a process, so every test that needs them asks here.
    mod owner {
        use super::*;
        use std::sync::Mutex;

        pub static SHARPNESS: knobs::F32 = knobs::F32::new(0.0);
        pub static CAP: Mutex<Cap> = Mutex::new(Cap::Title);

        pub fn provide() {
            knobs::SHARPNESS.provide(
                || SHARPNESS.get(),
                |v| {
                    SHARPNESS.set(v);
                    Ok(())
                },
            );
            knobs::FPS_CAP.provide(
                || *CAP.lock().unwrap_or_else(|e| e.into_inner()),
                |cap| {
                    *CAP.lock().unwrap_or_else(|e| e.into_inner()) = cap;
                    Ok(())
                },
            );
        }
    }

    #[test]
    fn runtime_settings_change_for_real() {
        let _one = knobs::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        owner::provide();
        let mut b = Lucias::new(Box::new(NotYet));
        let mut m = Menu::new(pages(), 11);
        m.handle(Input::Toggle, &mut b);
        // Settings > Display > Sharpen.
        for _ in 0..8 {
            m.handle(Input::Down, &mut b);
        }
        m.handle(Input::Select, &mut b);
        m.handle(Input::Select, &mut b);
        owner::SHARPNESS.set(0.4);
        m.handle(Input::Right, &mut b);
        assert!((owner::SHARPNESS.get() - 0.45).abs() < 1e-6);
        m.handle(Input::Left, &mut b);
        m.handle(Input::Left, &mut b);
        assert!((owner::SHARPNESS.get() - 0.35).abs() < 1e-6);
        assert_eq!(m.view(&b).rows[0].right, Right::Value("0.35".into()));
        // The panel is not there in a test: dimmed.
        assert!(!m.view(&b).rows[1].enabled);
    }

    #[test]
    fn the_frame_rate_cap_is_the_renderers() {
        let _one = knobs::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        owner::provide();
        let cap = || *owner::CAP.lock().unwrap_or_else(|e| e.into_inner());
        let mut b = Lucias::new(Box::new(NotYet));
        assert!(b.available("misc.fps_cap").is_ok());
        b.set("misc.fps_cap", Value::Index(3)).unwrap();
        assert_eq!(cap(), Cap::Fps(60));
        assert_eq!(b.value("misc.fps_cap"), Value::Index(3));
        b.set("misc.fps_cap", Value::Index(CAPS.len() - 1)).unwrap();
        assert_eq!(cap(), Cap::Unlimited);
        assert_eq!(b.value("misc.fps_cap"), Value::Index(CAPS.len() - 1));
        b.set("misc.fps_cap", Value::Index(0)).unwrap();
        assert_eq!(cap(), Cap::Title);
        // A rate set elsewhere that is not offered shows as the nearest.
        *owner::CAP.lock().unwrap_or_else(|e| e.into_inner()) = Cap::Fps(80);
        assert_eq!(b.value("misc.fps_cap"), Value::Index(4));
        *owner::CAP.lock().unwrap_or_else(|e| e.into_inner()) = Cap::Title;
    }

    #[test]
    fn caps_map_both_ways() {
        for (i, name) in CAPS.iter().enumerate() {
            assert_eq!(cap_index(cap_of(i)), i, "{name}");
        }
        assert_eq!(cap_of(0), Cap::Title);
        assert_eq!(cap_of(1), Cap::Fps(30));
        assert_eq!(cap_of(7), Cap::Unlimited);
        assert_eq!(cap_index(Cap::Fps(1000)), 6);
    }

    #[test]
    fn what_no_one_provides_says_why() {
        let _one = knobs::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Nothing provides the panel, the recorder or screenshots in a test.
        let mut b = Lucias::new(Box::new(NotYet));
        for id in ["display.panel", "misc.record", "misc.screenshot"] {
            assert!(b.available(id).is_err(), "{id}");
        }
        let mut m = Menu::new(pages(), 11);
        m.handle(Input::Toggle, &mut b);
        for _ in 0..7 {
            m.handle(Input::Down, &mut b);
        }
        m.handle(Input::Select, &mut b); // Misc
        assert_eq!(m.view(&b).caption, "MISC");
        m.handle(Input::Select, &mut b); // Save screenshot
        assert!(m.view(&b).footer_warns);
        assert_eq!(knobs::work() & knobs::SHOT, 0, "nothing was asked for");
    }

    #[test]
    fn stamps_look_like_dates() {
        let s = stamp();
        assert_eq!(s.len(), 19);
        assert!(s.starts_with("20"));
    }

    #[test]
    fn all_mod_menu_items_have_no_unimplemented_stubs() {
        let all = pages();
        let mut count = 0usize;
        for p in &all {
            for item in &p.items {
                count += 1;
                let lower = item.label.to_ascii_lowercase();
                assert!(!lower.contains("not in this build"), "stub label: {}", item.id);
                assert!(!lower.contains("coming soon"), "stub label: {}", item.id);
                assert_ne!(item.id, "misc.hide_hud", "dead hide_hud stub must stay removed");
            }
        }
        assert!(count >= 100, "expected >=100 F4 menu items, got {count}");
    }
}
