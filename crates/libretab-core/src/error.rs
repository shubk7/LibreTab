//! Core errors.

/// Result alias for the core crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Everything that can go wrong between a transport and the application.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The underlying stream failed.
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    /// The protocol layer rejected a record or a message.
    #[error("protocol error: {0}")]
    Proto(#[from] libretab_proto::Error),

    /// The ADB server protocol failed.
    #[cfg(feature = "host")]
    #[error("adb error: {0}")]
    Adb(#[from] crate::adb::AdbError),

    /// The peer closed the stream.
    #[error("peer closed the connection")]
    Closed,

    /// A stream record had an impossible length.
    #[error("invalid record length {0}")]
    InvalidRecordLength(usize),

    /// A handshake message was too large to be a Noise message.
    #[error("handshake message too large: {0} bytes")]
    HandshakeMessageTooLarge(usize),

    /// Reconnect was called as initiator without the peer's static key.
    #[error("reconnect initiator requires the peer's static key")]
    MissingPeerKey,

    /// The peer that completed `IK` is not the key we expected.
    #[error("reconnected peer key does not match the stored key")]
    PeerKeyMismatch,

    /// The caller asked for a channel the session does not handle.
    #[error("unexpected channel {0:?}")]
    UnexpectedChannel(libretab_proto::framing::Channel),
}
