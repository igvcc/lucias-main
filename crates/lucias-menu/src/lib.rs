//! Lucias's in-game Apple Glass minimal trainer menu (`lucias_menu=0` turns
//! it off; F4 or RB + d-pad Left opens and closes it).

pub mod actions;
mod app;
pub mod font;
#[cfg(windows)]
pub mod gdi;
pub mod input;
pub mod knobs;
pub mod model;
pub mod paint;
#[cfg(windows)]
mod poll;
pub mod tree;

pub use app::{
    App, Frame, VISIBLE, enabled, frame, is_open, preview, scale_for, set_height, start,
    system_fonts, withheld_key, withheld_pad,
};
pub use knobs::{DRAW, SETTINGS_DRAW, SHOT, work};
