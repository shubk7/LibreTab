//! Error types shared by the protocol layers.

use crate::messages::ProtocolVersion;

/// Result alias for the protocol crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Everything that can go wrong inside the protocol crate.
///
/// Errors are deliberately coarse: a peer that sends a malformed record gets its
/// connection closed, so callers mostly need to know *that* the peer misbehaved
/// (and why, for logs) rather than a fine-grained taxonomy.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A frame chunk was malformed or arrived out of order.
    #[error("framing error: {0}")]
    Framing(#[from] FramingError),

    /// A control message could not be serialized or deserialized.
    #[error("message encoding error: {0}")]
    Message(#[from] MessageError),

    /// The Noise handshake failed.
    #[error("handshake failed: {0}")]
    Handshake(String),

    /// The peer speaks an incompatible protocol version.
    #[error("protocol version mismatch: local {local}, peer {peer}")]
    VersionMismatch {
        /// The version this implementation speaks.
        local: ProtocolVersion,
        /// The version the peer announced.
        peer: ProtocolVersion,
    },

    /// A Noise cipher operation failed (tampering, truncation or a nonce reuse).
    #[error("cryptographic operation failed: {0}")]
    Crypto(String),

    /// A buffer was too small for the requested operation.
    #[error("buffer too small: need {need} bytes, have {have}")]
    BufferTooSmall {
        /// Required size in bytes.
        need: usize,
        /// Provided size in bytes.
        have: usize,
    },

    /// A peer-supplied value exceeded a protocol limit.
    #[error("value too large: {what} is {len} bytes, limit is {max}")]
    TooLarge {
        /// What was too large.
        what: &'static str,
        /// Observed size.
        len: usize,
        /// Maximum accepted size.
        max: usize,
    },
}

/// Why a frame chunk was rejected.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum FramingError {
    /// The record was shorter than the fixed 16-byte chunk header.
    #[error("chunk shorter than the 16-byte header")]
    TruncatedHeader,

    /// The header's `chunk_len` disagreed with the number of payload bytes present.
    #[error("chunk length mismatch: header says {declared}, got {actual}")]
    LengthMismatch {
        /// Length advertised in the header.
        declared: usize,
        /// Payload bytes actually present.
        actual: usize,
    },

    /// The payload of one chunk exceeded the protocol limit.
    #[error("chunk payload is {len} bytes, limit is {max}")]
    ChunkTooLarge {
        /// Observed payload size.
        len: usize,
        /// Maximum accepted payload size.
        max: usize,
    },

    /// A reassembled frame exceeded the configured limit.
    #[error("frame is {len} bytes, limit is {max}")]
    FrameTooLarge {
        /// Observed frame size.
        len: usize,
        /// Maximum accepted frame size.
        max: usize,
    },

    /// The channel number is not defined by protocol v0.
    #[error("unknown channel {0}")]
    UnknownChannel(u8),

    /// A non-first chunk arrived without a frame in progress.
    #[error("chunk without a preceding FIRST chunk")]
    MissingFirstChunk,

    /// Chunks from another frame arrived while a frame was being reassembled.
    #[error("frame id changed mid-frame: expected {expected}, got {actual}")]
    FrameIdChanged {
        /// Frame id the partial frame started with.
        expected: u32,
        /// Frame id of the offending chunk.
        actual: u32,
    },

    /// The configured chunk size was zero or above the protocol maximum.
    #[error("invalid chunk size {0}")]
    InvalidChunkSize(usize),
}

/// Why a control message was rejected.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum MessageError {
    /// Postcard could not serialize or deserialize the value.
    #[error("postcard: {0}")]
    Postcard(String),

    /// The encoded message exceeded the control-channel limit.
    #[error("message is {len} bytes, limit is {max}")]
    TooLarge {
        /// Encoded size.
        len: usize,
        /// Maximum accepted size.
        max: usize,
    },

    /// A field failed validation after decoding.
    #[error("invalid field: {0}")]
    Invalid(String),
}

impl From<postcard::Error> for MessageError {
    fn from(err: postcard::Error) -> Self {
        Self::Postcard(err.to_string())
    }
}

impl From<postcard::Error> for Error {
    fn from(err: postcard::Error) -> Self {
        Self::Message(MessageError::from(err))
    }
}
