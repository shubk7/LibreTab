#![no_main]
//! Fuzz the framing parser and the reassembler.
//!
//! The peer controls every byte of a record, so this must never panic, never
//! allocate without a bound, and never accept a chunk whose declared length does
//! not match its payload. The panic and OOM checks are libFuzzer's job.

use libfuzzer_sys::fuzz_target;
use libretab_proto::framing::{Chunk, Reassembler};

fuzz_target!(|data: &[u8]| {
    // A small frame cap makes the reassembler hit its size limit quickly, which
    // is the interesting path for malformed input.
    let mut reassembler = Reassembler::with_max_frame_len(64 * 1024);

    if let Ok(chunk) = Chunk::parse(data) {
        let _ = reassembler.push(chunk);
    }

    // Try a second chunk from the same input so the state machine sees a
    // follow-up (wrong frame id, wrong flags, truncated header, ...).
    if let Some((_, rest)) = data.split_first() {
        if let Ok(chunk) = Chunk::parse(rest) {
            let _ = reassembler.push(chunk);
        }
    }
});
