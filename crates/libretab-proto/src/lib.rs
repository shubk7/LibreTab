//! LibreTab wire protocol.
//!
//! This crate is the single implementation of the LibreTab protocol, shared by
//! the Rust host and (through UniFFI) the Android client. See
//! `docs/PROTOCOL.md` for the specification and `docs/DECISIONS.md` for the
//! decisions behind it.
//!
//! Layers, from the bottom up:
//!
//! 1. [`noise`] authenticates and encrypts a reliable byte stream.
//! 2. [`framing`] multiplexes logical channels into Noise records.
//! 3. [`messages`] defines the control-channel payloads; [`input`] the
//!    input-channel payloads.

#![forbid(unsafe_code)]

pub mod error;
pub mod framing;
pub mod input;
pub mod messages;
pub mod noise;

pub use error::{Error, Result};
