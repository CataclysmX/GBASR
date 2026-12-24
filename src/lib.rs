//! GBA runtime linked into every recompiled game.
#![allow(clippy::too_many_arguments)]
mod apu;
mod bios;
pub mod cpu;
mod field;
mod flow;
pub mod frontend;
mod cart;
mod gba;
mod mouse;
mod patches;
mod ppu;
mod screen;
mod settings;
mod smooth;
mod stage;
mod vulkan;
pub use cpu::{a, t};
pub use gba::Gba;

/// Recompiled entry point; bit 0 of the address is set for Thumb.
pub type Entry = (u32, fn(&mut Gba));
