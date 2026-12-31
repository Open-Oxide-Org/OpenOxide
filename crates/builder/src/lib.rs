//! Builds and deploys applications and Compose projects on a host.
//!
//! [`utils::builder`] holds the deployment builders; the host application supplies their data
//! through the traits in [`utils::builder::repository`]. [`Build`] is the smaller
//! image-only planner.

#[cfg(feature = "full")]
pub mod utils;

mod plan;

pub use os::lines::LineSplitter;

pub use plan::{Build, BuildStrategy, Command, Plan, PlanError, Tool};
#[cfg(feature = "full")]
pub use utils::builder::application::adapter;
