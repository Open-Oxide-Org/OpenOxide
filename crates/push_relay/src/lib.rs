//! A stateless relay: panels post a message with a device token, the relay signs it for FCM or
//! APNs. Nothing is stored, and device tokens and message text are never logged.

pub mod apns;
pub mod config;
pub mod fcm;
mod limit;
mod message;
mod sender;
mod server;

pub use limit::RateLimiter;
pub use message::{Message, MessageData, Outcome, OutcomeStatus, Platform, SendResponse};
pub use sender::{SendError, Sender};
pub use server::{MAX_BATCH, Relay, router};
