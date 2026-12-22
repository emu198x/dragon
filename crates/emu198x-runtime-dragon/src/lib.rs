//! Dragon family runtime.
//!
//! This crate is the host-boundary wrapper for the Dragon family. It owns
//! profile metadata and bridges the fixed boards, `emu198x-machine-dragon-32`
//! and `emu198x-machine-dragon-64`, to the shared `emu198x-shell`
//! `MachineCore` trait. It runs bounded MC6809 cycles and emits
//! the current MC6847 framebuffer as RGBA8888.

mod cassette_recording;
mod known_firmware;
mod machine;
mod media_serde;
pub use machine::DragonMachine;
mod profiles;
mod runtime;

pub use profiles::{Model, profile_for, profiles};
pub use runtime::{DragonRuntime, DragonSessionQueryProvider};
