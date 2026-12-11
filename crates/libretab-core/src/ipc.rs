//! Versioned local IPC between `libretabd` and thin clients (`libretab`, `libretab-gui`).
//!
//! Messages are serialized with `postcard` and framed with a 4-byte
//! little-endian length prefix. The transport is a user-private Unix domain
//! socket on Linux and a same-user named pipe on Windows (ADR-0008); the
//! envelope and types are identical on both.

use std::fmt;
#[cfg(unix)]
use std::fs;
use std::io::{Read, Write};
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;

use libretab_proto::messages::{DisplayMode, ProtocolVersion};
use serde::{Deserialize, Serialize};

use crate::pipeline::PipelineStats;
use crate::settings::Settings;

/// Current local IPC schema version (ADR-0008).
///
/// Bump this whenever a request or response layout changes: postcard is not
/// self-describing, so a mixed-version daemon and CLI would otherwise decode
/// garbage instead of reporting [`IpcError::VersionMismatch`].
///
/// History: 1 = initial schema, 2 = `PipelineSnapshot` gained `latency`,
/// 3 = `DaemonStatus` gained `settings` and `SetSettings` was added,
/// 4 = `PipelineSnapshot` gained `frames_skipped_cadence`,
/// 5 = `PipelineSnapshot` gained `frames_duplicated` and `Settings` gained
/// `duplicate_idle_frames`, 6 = Wi-Fi devices and `DeviceTarget` (the
/// `ListDevices` response also carries non-fatal discovery warnings).
pub const IPC_VERSION: u16 = 6;

/// Maximum serialized size of a single IPC request or response (1 MiB).
pub const MAX_IPC_MESSAGE: usize = 1024 * 1024;

/// Resolve the default daemon socket path for the current user.
///
/// Respects `LIBRETAB_SOCKET`, then `$XDG_RUNTIME_DIR/libretab/daemon.sock` on
/// Unix, falling back to `std::env::temp_dir()`. On Windows the default is the
/// named pipe `\\.\pipe\LibreTabDaemon`.
#[must_use]
pub fn default_socket_path() -> PathBuf {
    if let Some(path) = std::env::var_os("LIBRETAB_SOCKET").filter(|v| !v.is_empty()) {
        return PathBuf::from(path);
    }

    #[cfg(unix)]
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(runtime).join("libretab/daemon.sock");
    }

    #[cfg(windows)]
    return PathBuf::from(r"\\.\pipe\LibreTabDaemon");

    #[cfg(not(windows))]
    std::env::temp_dir().join("libretab/daemon.sock")
}

/// Errors from the local IPC layer.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum IpcError {
    /// Another daemon instance is already listening on this socket.
    #[error("daemon is already running on {0}")]
    AlreadyRunning(PathBuf),

    /// An IPC peer spoke an incompatible schema version.
    #[error("IPC version mismatch: local v{local}, peer v{peer} (restart daemon/CLI)")]
    VersionMismatch {
        /// Version expected by this binary.
        local: u16,
        /// Version sent by the peer.
        peer: u16,
    },

    /// An IPC message exceeded [`MAX_IPC_MESSAGE`] or had zero length.
    #[error("invalid IPC frame length {0} (max {MAX_IPC_MESSAGE})")]
    InvalidLength(usize),

    /// Failed to serialize or deserialize an IPC envelope.
    #[error("IPC codec error: {0}")]
    Codec(#[from] postcard::Error),

    /// The daemon or client closed the socket before replying.
    #[error("IPC connection closed")]
    Closed,

    /// An existing IPC directory allows group or world writes on Unix.
    #[error(
        "insecure permissions on IPC directory {path}: mode {mode:#o} (must not be group/world writable)"
    )]
    InsecureDirectory {
        /// Directory that failed the permission check.
        path: PathBuf,
        /// Observed Unix mode bits.
        mode: u32,
    },

    /// The operation is not supported by this platform's IPC transport.
    #[error("this local IPC operation is not supported on this platform")]
    UnsupportedPlatform,

    /// Underlying socket or filesystem I/O error.
    #[error("IPC I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Serialize, Deserialize)]
struct IpcRequestEnvelope {
    version: u16,
    request: IpcRequest,
}

#[derive(Debug, Serialize, Deserialize)]
struct IpcResponseEnvelope {
    version: u16,
    response: IpcResponse,
}

/// Requests sent by `libretab` (CLI) or `libretab-gui` to `libretabd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IpcRequest {
    /// Query current daemon state, active session, stats, and paired peers.
    Status,
    /// List tablets currently visible over ADB and Wi-Fi (mDNS).
    ListDevices,
    /// Start Noise `XX` pairing with a tablet.
    Pair {
        /// How to reach the tablet.
        target: DeviceTarget,
    },
    /// Confirm or reject the 6-digit comparison code from a pending [`IpcResponse::PairChallenge`].
    ConfirmPair {
        /// Opaque handle returned in [`PairChallenge::pairing_id`].
        pairing_id: u64,
        /// `true` if both screens show the same 6-digit code; `false` to abort.
        accept: bool,
    },
    /// Reconnect to an already-paired tablet via Noise `IK` and start streaming.
    Connect {
        /// How to reach the tablet.
        target: DeviceTarget,
    },
    /// End the active display session cleanly.
    Disconnect,
    /// Revoke a paired tablet's stored static key.
    Unpair {
        /// Device name, ADB serial, full hex public key, or >= 4-char hex prefix.
        selector: String,
    },
    /// Replace the user-editable [settings](Settings) and save them to disk.
    ///
    /// Values apply to the next session; an active session keeps the encoder
    /// it was started with.
    SetSettings {
        /// Complete new values. Missing fields are not merged: clients read
        /// the current [`DaemonStatus::settings`], change what they need and
        /// send the whole struct back.
        settings: Settings,
    },
    /// Stop any active session and shut down `libretabd`.
    Shutdown,
}

/// Responses returned by `libretabd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IpcResponse {
    /// Reply to [`IpcRequest::Status`].
    ///
    /// Boxed because [`DaemonStatus`] is by far the largest variant and every
    /// other reply would otherwise pay for its size on the stack. Postcard
    /// encodes the box transparently, so the wire layout is unchanged.
    Status(Box<DaemonStatus>),
    /// Reply to [`IpcRequest::ListDevices`].
    Devices {
        /// ADB and Wi-Fi tablets currently visible.
        devices: Vec<VisibleDevice>,
        /// Non-fatal discovery problems (for example an unreachable ADB server).
        warnings: Vec<String>,
    },
    /// Reply to [`IpcRequest::Pair`]; caller must show `code` and reply with `ConfirmPair`.
    PairChallenge(PairChallenge),
    /// Active session started (after `ConfirmPair { accept: true }` or `Connect`).
    Connected(ActiveSessionInfo),
    /// Generic acknowledgement (for `Disconnect`, `Unpair`, `ConfirmPair { accept: false }`, `Shutdown`).
    Ok {
        /// Human-readable summary.
        message: String,
    },
    /// Actionable error message from the daemon.
    Error {
        /// Description of what failed and how to recover.
        message: String,
    },
}

/// High-level daemon connection state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionState {
    /// No active tablet session.
    Idle,
    /// Waiting for the user to confirm or reject a pairing code.
    Pairing,
    /// Streaming display frames to a connected tablet.
    Connected,
}

/// Summary of a paired tablet stored in `TrustStore`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerSummary {
    /// Device name reported during pairing.
    pub name: String,
    /// Short 8-hex-character fingerprint of the peer's public key.
    pub fingerprint: String,
    /// Full 64-hex-character public key.
    pub public_key_hex: String,
    /// Last seen ADB serial, if any.
    pub adb_serial: Option<String>,
    /// Unix timestamp in seconds when paired.
    pub paired_at_unix_s: u64,
}

/// How a tablet is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceTransport {
    /// USB debugging through the local ADB server.
    Adb,
    /// TCP over the local network, discovered with mDNS (ADR-0035).
    Wifi,
}

impl DeviceTransport {
    /// Short name for logs and device rows.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Adb => "adb",
            Self::Wifi => "wifi",
        }
    }
}

/// Which tablet [`IpcRequest::Pair`] and [`IpcRequest::Connect`] should use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceTarget {
    /// ADB device: a serial, or the only ready device when `serial` is `None`.
    Adb {
        /// Device serial from [`VisibleDevice::id`].
        serial: Option<String>,
    },
    /// Wi-Fi tablet at `host:port`, as shown by [`VisibleDevice::id`].
    Wifi {
        /// Numeric address and port; mDNS is only used to find the peer key.
        address: String,
    },
}

impl DeviceTarget {
    /// Parse a selector from the CLI or dashboard.
    ///
    /// `adb:<serial>` and `wifi:<host:port>` are the forms
    /// [`VisibleDevice::id`] returns. A bare value is treated as an ADB serial,
    /// which keeps `--serial` and older habits working; `None` picks the only
    /// ready ADB device.
    #[must_use]
    pub fn parse(selector: Option<&str>) -> Self {
        let Some(selector) = selector.map(str::trim).filter(|value| !value.is_empty()) else {
            return Self::Adb { serial: None };
        };
        if let Some(serial) = selector.strip_prefix("adb:") {
            return Self::Adb {
                serial: Some(serial.to_owned()).filter(|serial| !serial.is_empty()),
            };
        }
        if let Some(address) = selector.strip_prefix("wifi:") {
            return Self::Wifi {
                address: address.to_owned(),
            };
        }
        Self::Adb {
            serial: Some(selector.to_owned()),
        }
    }

    /// Stable label for the session line and logs (`adb:SERIAL`, `wifi:ADDR`).
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Adb {
                serial: Some(serial),
            } => format!("adb:{serial}"),
            Self::Adb { serial: None } => "adb:auto".to_owned(),
            Self::Wifi { address } => format!("wifi:{address}"),
        }
    }
}

/// A tablet currently visible to the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisibleDevice {
    /// Stable selector to pass to [`IpcRequest::Pair`]/[`IpcRequest::Connect`].
    ///
    /// Always transport-prefixed: `adb:<serial>` or `wifi:<host:port>`.
    pub id: String,
    /// How the tablet is reachable.
    pub transport: DeviceTransport,
    /// Transport state (`"device"`, `"unauthorized"`, `"discovered"`, ...).
    pub state: String,
    /// Model or advertised device name, when known.
    pub model: Option<String>,
    /// Paired peer name if this tablet matches a known device in `TrustStore`.
    pub paired_name: Option<String>,
    /// Paired peer fingerprint if known.
    pub paired_fingerprint: Option<String>,
}

/// Pending numeric comparison challenge returned to the interactive client.
///
/// `code` is intentionally masked in [`fmt::Debug`] so logs never record it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairChallenge {
    /// Handle to pass back in [`IpcRequest::ConfirmPair`].
    pub pairing_id: u64,
    /// Device name from the tablet's encrypted `Hello`.
    pub device_name: String,
    /// Six-digit numeric comparison code (`000000`..`999999`).
    pub code: String,
    /// Short fingerprint of the tablet's static key.
    pub fingerprint: String,
}

impl fmt::Debug for PairChallenge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairChallenge")
            .field("pairing_id", &self.pairing_id)
            .field("device_name", &self.device_name)
            .field("code", &"******")
            .field("fingerprint", &self.fingerprint)
            .finish()
    }
}

/// Details of the currently active streaming session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveSessionInfo {
    /// Connected tablet's name.
    pub peer_name: String,
    /// Short fingerprint of the connected tablet's key.
    pub peer_fingerprint: String,
    /// Transport description (e.g. `"adb:R52N..."`).
    pub transport: String,
    /// Display backend name (`"fake"`, `"evdi"`, ...).
    pub display_backend: String,
    /// Video encoder backend name (`"h264_nvenc"`, `"libx264"`, ...).
    pub encoder_backend: String,
    /// Active virtual display mode.
    pub active_mode: DisplayMode,
}

/// Snapshot of display pipeline counters for `libretab status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineSnapshot {
    /// Frames captured from the virtual output.
    pub frames_captured: u64,
    /// Frames submitted to the encoder.
    pub frames_encoded: u64,
    /// Frames repeated from the retained picture to keep the stream steady
    /// while the screen is static (ADR-0028).
    pub frames_duplicated: u64,
    /// Frames skipped because nothing changed.
    pub frames_skipped_unchanged: u64,
    /// Frames skipped because capture ran ahead of the stream refresh.
    pub frames_skipped_cadence: u64,
    /// Video packets dropped under back-pressure.
    pub packets_dropped: u64,
    /// Last encode duration in microseconds.
    pub last_encode_us: u32,
    /// Rolling per-stage latency percentiles.
    pub latency: crate::timing::LatencySnapshot,
}

impl From<PipelineStats> for PipelineSnapshot {
    fn from(s: PipelineStats) -> Self {
        Self {
            frames_captured: s.frames_captured,
            frames_encoded: s.frames_encoded,
            frames_duplicated: s.frames_duplicated,
            frames_skipped_unchanged: s.frames_skipped_unchanged,
            frames_skipped_cadence: s.frames_skipped_cadence,
            packets_dropped: s.packets_dropped,
            last_encode_us: s.last_encode_us,
            latency: s.latency,
        }
    }
}

/// Full daemon status returned by [`IpcRequest::Status`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonStatus {
    /// Wire protocol version implemented by the daemon.
    pub protocol_version: ProtocolVersion,
    /// Current connection state.
    pub state: ConnectionState,
    /// Configured display backend name.
    pub display_backend: String,
    /// User-editable streaming settings used for the next session.
    pub settings: Settings,
    /// Short fingerprint of the host's static X25519 key.
    pub host_fingerprint: String,
    /// Active session details, when [`ConnectionState::Connected`].
    pub active: Option<ActiveSessionInfo>,
    /// Pipeline counters, when [`ConnectionState::Connected`].
    pub stats: Option<PipelineSnapshot>,
    /// All paired peers stored on the host.
    pub paired_peers: Vec<PeerSummary>,
    /// Most recent background session error, if the last session ended unexpectedly.
    pub last_error: Option<String>,
}

/// Unix domain socket IPC server held by `libretabd`.
#[cfg(unix)]
pub struct IpcListener {
    path: PathBuf,
    listener: std::os::unix::net::UnixListener,
}

#[cfg(unix)]
impl IpcListener {
    /// Bind a user-private Unix domain socket at `path`.
    ///
    /// If `path` already exists, this probes it with a short connect to tell a
    /// live daemon from a stale socket left by a crash. A live daemon therefore
    /// sees one extra connection that closes without a request; its accept loop
    /// must ignore [`IpcError::Closed`] and keep accepting.
    ///
    /// # Errors
    /// Returns [`IpcError::AlreadyRunning`] if another daemon is already
    /// listening on `path`, or [`IpcError::Io`] if binding fails.
    pub fn bind(path: impl AsRef<Path>) -> Result<Self, IpcError> {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::{UnixListener, UnixStream};

        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            if !parent.exists() {
                fs::create_dir_all(parent)?;
                fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
            }
            // Another user must not be able to unlink the socket and bind their
            // own, which would let them impersonate the daemon to the CLI.
            check_socket_directory(parent)?;
        }

        if path.exists() {
            if UnixStream::connect(&path).is_ok() {
                return Err(IpcError::AlreadyRunning(path));
            }
            // Stale socket from a crashed daemon; safe to replace.
            let _ = fs::remove_file(&path);
        }

        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        Ok(Self { path, listener })
    }

    /// Control whether [`Self::accept`] blocks or returns `WouldBlock`.
    ///
    /// # Errors
    /// Propagates socket configuration errors.
    pub fn set_nonblocking(&self, nonblocking: bool) -> Result<(), IpcError> {
        Ok(self.listener.set_nonblocking(nonblocking)?)
    }

    /// Accept one incoming client connection.
    ///
    /// Takes `&mut self` so both transports can prepare the next pipe/socket
    /// instance; the daemon accepts from one thread.
    ///
    /// # Errors
    /// Propagates `accept(2)` I/O errors (including `WouldBlock` when non-blocking).
    pub fn accept(&mut self) -> Result<IpcConnection, IpcError> {
        let (stream, _) = self.listener.accept()?;
        Ok(IpcConnection { stream })
    }

    /// Socket path bound by this listener.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(unix)]
impl Drop for IpcListener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// One connected IPC client on the server side.
#[cfg(unix)]
pub struct IpcConnection {
    stream: std::os::unix::net::UnixStream,
}

#[cfg(unix)]
impl IpcConnection {
    /// Read one versioned [`IpcRequest`] from the client.
    ///
    /// # Errors
    /// Returns [`IpcError::Closed`], [`IpcError::VersionMismatch`], or codec/I/O errors.
    pub fn read_request(&mut self) -> Result<IpcRequest, IpcError> {
        read_ipc_request(&mut self.stream)
    }

    /// Send one versioned [`IpcResponse`] to the client.
    ///
    /// # Errors
    /// Returns codec or socket write errors.
    pub fn write_response(&mut self, response: &IpcResponse) -> Result<(), IpcError> {
        write_ipc_response(&mut self.stream, response)
    }
}

/// Blocking IPC client used by `libretab` (CLI) and `libretab-gui`.
#[cfg(unix)]
pub struct IpcClient {
    stream: std::os::unix::net::UnixStream,
}

#[cfg(unix)]
impl IpcClient {
    /// Connect to a running `libretabd` socket at `path`.
    ///
    /// # Errors
    /// Propagates socket connection errors.
    pub fn connect(path: impl AsRef<Path>) -> Result<Self, IpcError> {
        let stream = std::os::unix::net::UnixStream::connect(path)?;
        Ok(Self { stream })
    }

    /// Send `request` and wait for the matching [`IpcResponse`].
    ///
    /// # Errors
    /// Returns [`IpcError::VersionMismatch`], [`IpcError::Closed`], or codec/I/O errors.
    pub fn call(&mut self, request: &IpcRequest) -> Result<IpcResponse, IpcError> {
        write_ipc_request(&mut self.stream, request)?;
        read_ipc_response(&mut self.stream)
    }
}

#[cfg(windows)]
pub use crate::ipc_windows::{IpcClient, IpcConnection, IpcListener};

fn write_envelope<T: Serialize>(stream: &mut impl Write, value: &T) -> Result<(), IpcError> {
    let payload = postcard::to_allocvec(value)?;
    if payload.is_empty() || payload.len() > MAX_IPC_MESSAGE {
        return Err(IpcError::InvalidLength(payload.len()));
    }
    let len = u32::try_from(payload.len()).map_err(|_| IpcError::InvalidLength(payload.len()))?;
    stream.write_all(&len.to_le_bytes())?;
    stream.write_all(&payload)?;
    stream.flush()?;
    Ok(())
}

fn read_envelope<T: for<'de> Deserialize<'de>>(stream: &mut impl Read) -> Result<T, IpcError> {
    let mut prefix = [0u8; 4];
    match stream.read_exact(&mut prefix) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
            return Err(IpcError::Closed);
        }
        Err(err) => return Err(err.into()),
    }
    let len = usize::try_from(u32::from_le_bytes(prefix))
        .map_err(|_| IpcError::InvalidLength(usize::MAX))?;
    if len == 0 || len > MAX_IPC_MESSAGE {
        return Err(IpcError::InvalidLength(len));
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf)?;
    Ok(postcard::from_bytes(&buf)?)
}

/// Write one versioned request. Shared by the Unix and Windows transports.
pub(crate) fn write_ipc_request(
    stream: &mut impl Write,
    request: &IpcRequest,
) -> Result<(), IpcError> {
    write_envelope(
        stream,
        &IpcRequestEnvelope {
            version: IPC_VERSION,
            request: request.clone(),
        },
    )
}

/// Read one versioned request, rejecting a mismatched schema. Shared by both
/// transports.
pub(crate) fn read_ipc_request(stream: &mut impl Read) -> Result<IpcRequest, IpcError> {
    let env: IpcRequestEnvelope = read_envelope(stream)?;
    if env.version != IPC_VERSION {
        return Err(IpcError::VersionMismatch {
            local: IPC_VERSION,
            peer: env.version,
        });
    }
    Ok(env.request)
}

/// Write one versioned response. Shared by both transports.
pub(crate) fn write_ipc_response(
    stream: &mut impl Write,
    response: &IpcResponse,
) -> Result<(), IpcError> {
    write_envelope(
        stream,
        &IpcResponseEnvelope {
            version: IPC_VERSION,
            response: response.clone(),
        },
    )
}

/// Read one versioned response, rejecting a mismatched schema. Shared by both
/// transports.
pub(crate) fn read_ipc_response(stream: &mut impl Read) -> Result<IpcResponse, IpcError> {
    let env: IpcResponseEnvelope = read_envelope(stream)?;
    if env.version != IPC_VERSION {
        return Err(IpcError::VersionMismatch {
            local: IPC_VERSION,
            peer: env.version,
        });
    }
    Ok(env.response)
}

#[cfg(unix)]
fn check_socket_directory(dir: &Path) -> Result<(), IpcError> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(dir)?.permissions().mode() & 0o777;
    if mode & 0o022 != 0 {
        return Err(IpcError::InsecureDirectory {
            path: dir.to_path_buf(),
            mode,
        });
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::thread;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_sock(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        std::env::temp_dir()
            .join(format!("libretab-ipc-{name}-{nanos}"))
            .join("daemon.sock")
    }

    #[test]
    fn roundtrips_requests_and_rejects_second_listener() {
        let sock = temp_sock("roundtrip");
        let mut listener = IpcListener::bind(&sock).expect("bind");
        assert!(matches!(
            IpcListener::bind(&sock),
            Err(IpcError::AlreadyRunning(_))
        ));

        let server = thread::spawn(move || {
            // The second `bind` above probes the socket with a connect and
            // closes it immediately; a real daemon accept loop must ignore such
            // probe connections and keep accepting.
            loop {
                let mut conn = listener.accept().expect("accept");
                let req = match conn.read_request() {
                    Ok(req) => req,
                    Err(IpcError::Closed) => continue,
                    Err(err) => panic!("read req: {err}"),
                };
                assert_eq!(req, IpcRequest::ListDevices);
                conn.write_response(&IpcResponse::Devices {
                    devices: vec![VisibleDevice {
                        id: "adb:ABC123".into(),
                        transport: DeviceTransport::Adb,
                        state: "device".into(),
                        model: Some("Tab_S6_Lite".into()),
                        paired_name: None,
                        paired_fingerprint: None,
                    }],
                    warnings: Vec::new(),
                })
                .expect("write resp");
                break;
            }
        });

        let mut client = IpcClient::connect(&sock).expect("connect");
        let resp = client.call(&IpcRequest::ListDevices).expect("call");
        match resp {
            IpcResponse::Devices { devices, .. } => {
                assert_eq!(devices.len(), 1);
                assert_eq!(devices[0].id, "adb:ABC123");
            }
            other => panic!("unexpected {other:?}"),
        }
        server.join().expect("server");
        if let Some(dir) = sock.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn pair_challenge_debug_masks_code() {
        let ch = PairChallenge {
            pairing_id: 1,
            device_name: "Tab".into(),
            code: "482910".into(),
            fingerprint: "deadbeef".into(),
        };
        let dbg = format!("{ch:?}");
        assert!(
            !dbg.contains("482910"),
            "pairing code leaked in Debug: {dbg}"
        );
        assert!(dbg.contains("******"));
    }

    #[test]
    fn rejects_a_group_writable_socket_directory() {
        use std::os::unix::fs::PermissionsExt;

        let sock = temp_sock("perms");
        let dir = sock.parent().expect("parent").to_path_buf();
        fs::create_dir_all(&dir).expect("create dir");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o777)).expect("chmod");

        let err = match IpcListener::bind(&sock) {
            Ok(_) => panic!("must reject a group-writable IPC directory"),
            Err(err) => err,
        };
        assert!(matches!(err, IpcError::InsecureDirectory { .. }));

        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).expect("chmod back");
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod target_tests {
    use super::*;

    #[test]
    fn parses_transport_selectors() {
        assert_eq!(
            DeviceTarget::parse(Some("adb:R52X")),
            DeviceTarget::Adb {
                serial: Some("R52X".to_owned())
            }
        );
        assert_eq!(
            DeviceTarget::parse(Some("wifi:192.168.1.5:45123")),
            DeviceTarget::Wifi {
                address: "192.168.1.5:45123".to_owned()
            }
        );
        // A bare value keeps working as an ADB serial.
        assert_eq!(
            DeviceTarget::parse(Some("emulator-5554")),
            DeviceTarget::Adb {
                serial: Some("emulator-5554".to_owned())
            }
        );
        // Empty and missing selectors both mean "the only ready device".
        assert_eq!(
            DeviceTarget::parse(None),
            DeviceTarget::Adb { serial: None }
        );
        assert_eq!(
            DeviceTarget::parse(Some("  ")),
            DeviceTarget::Adb { serial: None }
        );
        assert_eq!(
            DeviceTarget::parse(Some("adb:")),
            DeviceTarget::Adb { serial: None }
        );
    }

    #[test]
    fn labels_match_the_ids_the_daemon_returns() {
        assert_eq!(
            DeviceTarget::Adb {
                serial: Some("R52X".to_owned())
            }
            .label(),
            "adb:R52X"
        );
        assert_eq!(DeviceTarget::Adb { serial: None }.label(), "adb:auto");
        assert_eq!(
            DeviceTarget::Wifi {
                address: "192.168.1.5:45123".to_owned()
            }
            .label(),
            "wifi:192.168.1.5:45123"
        );
    }

    #[test]
    fn parses_a_wifi_selector_back_to_the_same_target() {
        let target = DeviceTarget::Wifi {
            address: "10.0.0.7:5000".to_owned(),
        };
        assert_eq!(DeviceTarget::parse(Some(&target.label())), target);
        assert_eq!(target.label(), "wifi:10.0.0.7:5000");
    }
}
