//! Rust-kant van het modulesysteem. Elke module is een Tauri-plugin met eigen commands.
//!
//! Nieuwe module:
//! 1. Maak `src/modules/<naam>.rs` met een `pub fn init<R: Runtime>() -> TauriPlugin<R>`.
//! 2. Voeg hem toe in `register` hieronder.
//! 3. Meld de commands aan in `build.rs` en de permissie in `capabilities/default.json`.

use tauri::{Builder, Runtime};

pub mod core;

pub fn register<R: Runtime>(builder: Builder<R>) -> Builder<R> {
    builder.plugin(core::init())
}
