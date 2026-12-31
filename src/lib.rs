#![recursion_limit = "256"]

#[cfg(all(feature = "devtools", not(debug_assertions)))]
compile_error!("the `devtools` feature is for debug builds only");

pub mod actions;
mod app;
pub mod config;
pub mod console;
pub mod events;
pub mod http;
pub mod jobs;
pub mod listeners;
pub mod mail;
pub mod models;
pub mod routes;
#[path = "../database/seeders/mod.rs"]
pub mod seeders;
pub mod services;
pub mod testing;

#[doc(hidden)]
pub mod utils {
    pub use os::*;
}

pub use app::{configure, create, runs_panel_ticks};
