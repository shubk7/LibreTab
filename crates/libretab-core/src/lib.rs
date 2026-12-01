//! LibreTab host core.
//!
//! This crate owns the pieces that sit between a raw transport and the
//! application: the handshake state machine over a byte stream and the
//! authenticated [`Session`] that carries framed chunks.
//!
//! It is deliberately synchronous today. The daemon will run one session per
//! thread (or hand the stream to a dedicated I/O thread); keeping the protocol
//! path free of an async runtime makes the hot path easier to reason about and
//! lets the same code run in tests and in the simulator.

#![forbid(unsafe_code)]

pub mod adb;
pub mod error;
pub mod ipc;
pub mod outbound;
pub mod pipeline;
pub mod session;
pub mod store;
pub mod transport;

pub use adb::{ANDROID_ABSTRACT_SERVICE, AdbClient, AdbDevice, AdbDeviceState};
pub use error::{Error, Result};
pub use ipc::{
    ActiveSessionInfo, ConnectionState, DaemonStatus, IPC_VERSION, IpcError, IpcRequest,
    IpcResponse, MAX_IPC_MESSAGE, PairChallenge, PeerSummary, PipelineSnapshot, VisibleDevice,
    default_socket_path,
};
#[cfg(unix)]
pub use ipc::{IpcClient, IpcConnection, IpcListener};
pub use outbound::{OutgoingQueue, PushError, PushOutcome, QueuedFrame};
pub use pipeline::{
    DEFAULT_BITRATE_BPS, DEFAULT_KEYFRAME_SECONDS, DisplayPipeline, PipelineConfig, PipelineError,
    PipelineStats, StepOutcome,
};
pub use session::{PendingPairing, Role, Session, SessionReader, SessionWriter};
pub use store::{StoreError, TrustStore, TrustedPeer, default_data_dir, now_unix_seconds};
pub use transport::{BoxedStream, ByteStream};
