#![no_main]
//! Fuzz postcard decoding and validation of control messages and `Hello`.
//!
//! `postcard` is memory-safe, but our validation layer (dimensions, list
//! lengths, UTF-8 sizes) is what protects the rest of the program from a hostile
//! or buggy peer. A panic here is a real bug.

use libfuzzer_sys::fuzz_target;
use libretab_proto::messages::{Hello, Message};

fuzz_target!(|data: &[u8]| {
    let _ = Message::decode(data);
    let _ = Hello::decode(data);
});
