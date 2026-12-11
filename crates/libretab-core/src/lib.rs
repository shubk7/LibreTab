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

// Windows local IPC needs a small FFI module; `deny` keeps `unsafe` out of the
// rest of the crate while `ipc_windows` opts in explicitly.
#![deny(unsafe_code)]

#[cfg(feature = "host")]
pub mod adb;
pub mod error;
#[cfg(feature = "host")]
pub mod ipc;
#[cfg(all(feature = "host", windows))]
pub mod ipc_windows;
pub mod outbound;
#[cfg(feature = "display")]
pub mod pipeline;
pub mod session;
#[cfg(feature = "host")]
pub mod settings;
#[cfg(feature = "host")]
pub mod store;
#[cfg(feature = "display")]
pub mod timing;
pub mod transport;
#[cfg(feature = "host")]
pub mod wifi;

#[cfg(feature = "host")]
pub use adb::{ANDROID_ABSTRACT_SERVICE, AdbClient, AdbDevice, AdbDeviceState};
pub use error::{Error, Result};
#[cfg(feature = "host")]
pub use ipc::{
    ActiveSessionInfo, ConnectionState, DaemonStatus, DeviceTarget, DeviceTransport, IPC_VERSION,
    IpcError, IpcRequest, IpcResponse, MAX_IPC_MESSAGE, PairChallenge, PeerSummary,
    PipelineSnapshot, VisibleDevice, default_socket_path,
};
#[cfg(feature = "host")]
pub use ipc::{IpcClient, IpcConnection, IpcListener};
pub use outbound::{OutgoingQueue, PushError, PushOutcome, QueuedFrame};
#[cfg(feature = "display")]
pub use pipeline::{
    DEFAULT_BITRATE_BPS, DEFAULT_KEYFRAME_SECONDS, DisplayPipeline, PipelineConfig, PipelineError,
    PipelineStats, StepOutcome,
};
pub use session::{PendingPairing, Role, Session, SessionReader, SessionWriter};
#[cfg(feature = "host")]
pub use settings::{
    MAX_BITRATE_MBPS, MAX_KEYFRAME_SECONDS, MIN_BITRATE_MBPS, MIN_KEYFRAME_SECONDS, SETTINGS_FILE,
    Settings, SettingsError,
};
#[cfg(feature = "host")]
pub use store::{StoreError, TrustStore, TrustedPeer, default_data_dir, now_unix_seconds};
#[cfg(feature = "display")]
pub use timing::{LatencySnapshot, StageTiming};
pub use transport::{BoxedStream, ByteStream};
#[cfg(feature = "host")]
pub use wifi::{Discovery, TabletAdvert, WifiError};
