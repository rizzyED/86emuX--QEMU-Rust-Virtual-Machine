//! 86emuX core. Everything that parses untrusted data or controls the engine lives here.
#![deny(unsafe_op_in_unsafe_fn)]

pub mod config;
pub mod engine;
pub mod error;
pub mod iso;
mod jni_bridge;
pub mod keys;
pub mod memory;
pub mod qmp;
pub mod rfb;
pub mod session;
pub mod store;

pub use error::{Error, Result};
