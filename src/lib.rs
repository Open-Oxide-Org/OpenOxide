#![recursion_limit = "256"]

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

pub use app::{configure, create};
