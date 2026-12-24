//! GBA runtime linked into every recompiled game.
#![allow(clippy::too_many_arguments)]
mod apu;
pub mod backup;
mod bios;
pub mod cpu;
mod field;
mod flow;
pub mod frontend;
mod cart;
mod gba;
mod halves;
pub mod gift;
pub mod group;
pub mod link;
pub mod lobby;
mod mouse;
pub mod net;
pub mod patches;
mod pokemon;
mod ppu;
pub mod roms;
mod screen;
mod settings;
mod smooth;
pub mod text;
mod stage;
mod vulkan;
pub use cpu::{a, t};
pub use gba::Gba;
pub use settings::print;

/// Recompiled entry point; bit 0 of the address is set for Thumb.
pub type Entry = (u32, fn(&mut Gba));

// SDL2 needs it on Windows and does not say so
#[cfg(windows)]
#[link(name = "advapi32")]
extern "system" {}
