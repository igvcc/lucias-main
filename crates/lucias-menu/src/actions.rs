//! Actions requested from the trainer menu: script/native features go
//! through [`knobs::game`], and teleports fall back to [`knobs::player`].

use crate::knobs::{self, NO_PLAYER};
use crate::model::{Id, Value};

/// The features that act on the game world. Single player only.
pub trait GameActions: Send {
    fn available(&self, id: Id) -> Result<(), String>;
    fn value(&self, id: Id) -> Value;
    fn apply(&mut self, id: Id, value: Value) -> Result<Option<String>, String>;
}

pub const NOT_YET: &str = "Not available: game actions hook is not active (LUCIAS_GAME_ACTIONS=1).";

pub struct NotYet;

/// For an item the game actions do not do (yet) while they run: the old answer,
/// [`NOT_YET`], told the player to turn on a hook that was on.
pub const NOT_DONE: &str = "Not available yet: this build has no way to do it in the game.";

/// [`NOT_YET`] while the game actions are off, else [`NOT_DONE`].
fn not_done() -> String {
    if knobs::game().is_some() { NOT_DONE.into() } else { NOT_YET.into() }
}

impl GameActions for NotYet {
    fn available(&self, _: Id) -> Result<(), String> {
        Err(NOT_YET.into())
    }
    fn value(&self, _: Id) -> Value {
        Value::None
    }
    fn apply(&mut self, _: Id, _: Value) -> Result<Option<String>, String> {
        Err(NOT_YET.into())
    }
}

const HOLD_MS: u32 = 3000;
const HOP_M: f32 = 10.0;

fn waypoint_path(slot: usize) -> Option<std::path::PathBuf> {
    let name = match slot {
        0 => "saved_waypoint.txt",
        1 => "saved_waypoint_2.txt",
        _ => "saved_waypoint_3.txt",
    };
    std::env::var_os("LOCALAPPDATA")
        .map(|b| std::path::PathBuf::from(b).join("Lucias").join(name))
}

fn parse_waypoint(raw: &str) -> Option<[f32; 3]> {
    let mut parts = raw.trim().split(',');
    let x = parts.next()?.trim().parse::<f32>().ok()?;
    let y = parts.next()?.trim().parse::<f32>().ok()?;
    let z = parts.next()?.trim().parse::<f32>().ok()?;
    if parts.next().is_some() || !x.is_finite() || !y.is_finite() || !z.is_finite() {
        return None;
    }
    Some([x, y, z])
}

fn load_persisted_waypoint(slot: usize) -> Option<[f32; 3]> {
    let raw = std::fs::read_to_string(waypoint_path(slot)?).ok()?;
    parse_waypoint(&raw)
}

fn save_persisted_waypoint(slot: usize, p: [f32; 3]) {
    if let Some(path) = waypoint_path(slot) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, format!("{},{},{}", p[0], p[1], p[2]));
    }
}

pub struct Player {
    saved: [Option<[f32; 3]>; 3],
}

impl Default for Player {
    fn default() -> Self {
        Self {
            saved: [
                load_persisted_waypoint(0),
                load_persisted_waypoint(1),
                load_persisted_waypoint(2),
            ],
        }
    }
}

fn hook() -> Result<&'static knobs::PlayerHook, String> {
    knobs::player().ok_or_else(|| NO_PLAYER.to_string())
}

fn at(p: [f32; 3]) -> String {
    format!("({:.1}, {:.1}, {:.1})", p[0], p[1], p[2])
}

impl GameActions for Player {
    fn available(&self, id: Id) -> Result<(), String> {
        if let Some(answer) = knobs::game().and_then(|game| (game.available)(id)) {
            return answer;
        }
        match id {
            "teleport.save" | "teleport.save2" | "teleport.save3" | "teleport.forward" => (hook()?.ready)(),
            "teleport.load" | "teleport.load2" | "teleport.load3" => {
                (hook()?.ready)()?;
                let slot = match id {
                    "teleport.load2" => 1,
                    "teleport.load3" => 2,
                    _ => 0,
                };
                self.saved[slot]
                    .map(|_| ())
                    .ok_or_else(|| format!("Slot {} empty: use Save position first.", slot + 1))
            }
            "teleport.vice" => {
                let hook = hook()?;
                (hook.ready)()?;
                (hook.place)("vice").map(|_| ()).ok_or_else(|| {
                    "No Vice City position: set LUCIAS_VICE_CITY=x,y,z.".into()
                })
            }
            _ => Err(not_done()),
        }
    }

    fn value(&self, id: Id) -> Value {
        knobs::game()
            .and_then(|game| (game.value)(id))
            .unwrap_or(Value::None)
    }

    fn apply(&mut self, id: Id, value: Value) -> Result<Option<String>, String> {
        self.available(id)?;
        if let Some(answer) = knobs::game().and_then(|game| (game.apply)(id, value)) {
            return answer;
        }
        let hook = hook()?;
        match id {
            "teleport.save" | "teleport.save2" | "teleport.save3" => {
                let slot = match id {
                    "teleport.save2" => 1,
                    "teleport.save3" => 2,
                    _ => 0,
                };
                let here = (hook.position)()?;
                self.saved[slot] = Some(here);
                save_persisted_waypoint(slot, here);
                Ok(Some(format!("Saved Slot {} at {} (persisted).", slot + 1, at(here))))
            }
            "teleport.load" | "teleport.load2" | "teleport.load3" => {
                let slot = match id {
                    "teleport.load2" => 1,
                    "teleport.load3" => 2,
                    _ => 0,
                };
                let to = self.saved[slot].ok_or("Nothing saved in this slot yet.")?;
                (hook.teleport)(to, HOLD_MS).map(Some)
            }
            "teleport.forward" => {
                let here = (hook.position)()?;
                let [hx, hy] = (hook.heading)().ok_or("The player's heading is not known.")?;
                let to = [here[0] + hx * HOP_M, here[1] + hy * HOP_M, here[2]];
                (hook.teleport)(to, HOLD_MS / 3).map(Some)
            }
            "teleport.vice" => {
                let to = (hook.place)("vice").ok_or("No Vice City position.")?;
                (hook.teleport)(to, HOLD_MS * 2).map(Some)
            }
            _ => {
                let _ = value;
                Err(not_done())
            }
        }
    }
}

#[cfg(test)]
mod waypoint_tests {
    use super::parse_waypoint;

    #[test]
    fn parses_valid_waypoint_and_rejects_corrupt_or_non_finite() {
        assert_eq!(parse_waypoint("123.5, -45.25, 10.0\n"), Some([123.5, -45.25, 10.0]));
        assert_eq!(parse_waypoint(""), None);
        assert_eq!(parse_waypoint("1.0,2.0"), None);
        assert_eq!(parse_waypoint("1.0,2.0,3.0,4.0"), None);
        assert_eq!(parse_waypoint("NaN,0.0,0.0"), None);
        assert_eq!(parse_waypoint("inf,0.0,0.0"), None);
        assert_eq!(parse_waypoint("not,a,coord"), None);
    }
}
