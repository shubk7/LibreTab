//! LibreTab host daemon.
//!
//! `libretabd` owns the long-lived state that a thin CLI or GUI must not: the
//! host Noise keypair, the trusted peer list, ADB device discovery, and the
//! active display session. Clients speak the versioned local IPC protocol in
//! [`libretab_core::ipc`] over a user-private Unix socket or same-user Windows
//! named pipe (ADR-0008).
//!
//! The daemon is deliberately synchronous: one IPC connection is handled at a
//! time, and each streaming session gets a writer thread (capture/encode/send)
//! plus a reader thread (control messages). That is enough for M1 and keeps the
//! hot path free of an async runtime.

#![forbid(unsafe_code)]

use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use libretab_core::session::{pair, reconnect};
use libretab_core::{
    ActiveSessionInfo, AdbClient, AdbDevice, AdbDeviceState, ConnectionState, DaemonStatus,
    DeviceTarget, DeviceTransport, Discovery, DisplayPipeline, IpcConnection, IpcError,
    IpcListener, IpcRequest, IpcResponse, PairChallenge, PeerSummary, PendingPairing,
    PipelineConfig, PipelineSnapshot, Role, Session, Settings, SettingsError, StoreError,
    TrustStore, TrustedPeer, VisibleDevice, default_data_dir, default_socket_path,
    now_unix_seconds, wifi,
};
use libretab_display::{DisplayBackend, FakeDisplay};
#[cfg(feature = "ffmpeg")]
use libretab_encode::EncoderConfig;
use libretab_encode::{EncodeError, Encoder};
#[cfg(target_os = "linux")]
use libretab_input::layout::{EVDI_OUTPUT_NAME, OutputMapping};
#[cfg(target_os = "linux")]
use libretab_input::uinput::UinputSink;
use libretab_input::{InputSink, NullSink};
use libretab_proto::framing::Channel;
use libretab_proto::input::InputFrame;
use libretab_proto::messages::{
    Capabilities, DisplayMode, GoodbyeReason, Hello, InputCapabilities, MediaCapabilities, Message,
    PROTOCOL_VERSION, Pong,
};
use socket2::{SockRef, TcpKeepalive};

#[cfg(feature = "ffmpeg")]
use libretab_encode::FfmpegEncoder;

/// How long a Noise handshake may take before the daemon gives up.
///
/// The timeout is set on the transport socket only for the handshake and
/// replaced with the session timeouts before the session starts, so long video
/// pauses are not affected.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);

/// How long a session write may block before the peer is treated as gone.
///
/// A Wi-Fi tablet can disappear without a FIN (radio off, out of range,
/// asleep). The kernel then keeps retransmitting unacknowledged data for many
/// minutes, so a blocking write stalls the session thread and `status` keeps
/// claiming a live stream. Bounding the write lets the daemon end the session,
/// reap it and accept a new connection (B-064).
const SESSION_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// TCP keepalive for a session, covering the case where no video is being
/// written (`duplicate_idle_frames = false` on a static screen).
const SESSION_KEEPALIVE_IDLE: Duration = Duration::from_secs(10);
const SESSION_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(2);

/// How long the daemon waits for the display pipeline to open.
pub const SESSION_START_TIMEOUT: Duration = Duration::from_secs(15);

/// Cooldown after a failed or rejected pairing attempt.
pub const PAIR_RETRY_COOLDOWN: Duration = Duration::from_secs(5);

/// How long the session writer waits for a captured frame before looping.
const SESSION_POLL_INTERVAL: Duration = Duration::from_millis(4);

/// Display backend selection.
///
/// `Fake` is the default so the daemon runs everywhere (CI, VMs, machines
/// without the evdi module). `Evdi` creates a real virtual monitor; it needs
/// `libevdi.so.1` and a node the daemon user may open (see `docs/PLATFORMS.md`).
/// `IddCx` drives the Microsoft IddCx monitor through the elevated display
/// helper (ADR-0034); the daemon itself stays unprivileged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayKind {
    /// In-memory frames for headless use and tests.
    Fake,
    /// evdi virtual display (Linux only).
    #[cfg(unix)]
    Evdi,
    /// IddCx virtual display through `libretab-display-host` (Windows only).
    #[cfg(windows)]
    IddCx,
}

impl DisplayKind {
    /// Backend name reported in [`DaemonStatus::display_backend`].
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Fake => "fake",
            #[cfg(unix)]
            Self::Evdi => "evdi",
            #[cfg(windows)]
            Self::IddCx => "iddcx",
        }
    }

    /// Parse a `--display` argument.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "fake" => Some(Self::Fake),
            #[cfg(unix)]
            "evdi" => Some(Self::Evdi),
            #[cfg(windows)]
            "iddcx" => Some(Self::IddCx),
            _ => None,
        }
    }
}

/// Runtime configuration for `libretabd`.
#[derive(Debug, Clone)]
pub struct DaemonConfig {
    /// Directory holding `host.key` and `peers.bin` (ADR-0022).
    pub data_dir: PathBuf,
    /// Local IPC endpoint: a Unix socket path, or a named-pipe path on Windows.
    pub socket_path: PathBuf,
    /// ADB server client used for device discovery and transport.
    pub adb: AdbClient,
    /// Browse the LAN for Wi-Fi tablets advertising `_libretab._tcp` (ADR-0035).
    ///
    /// Disabling it keeps the daemon completely off the network except for the
    /// explicit ADB connection (`--no-wifi`).
    pub wifi: bool,
    /// Display backend to use.
    pub display: DisplayKind,
}

impl DaemonConfig {
    /// Build a configuration from the environment and defaults.
    ///
    /// # Errors
    /// Returns [`DaemonError`] if the data directory or ADB server address
    /// cannot be determined.
    pub fn from_env() -> Result<Self, DaemonError> {
        Ok(Self {
            data_dir: default_data_dir()?,
            socket_path: default_socket_path(),
            adb: AdbClient::from_env()?,
            wifi: true,
            display: DisplayKind::Fake,
        })
    }
}

/// Errors that can stop the daemon before it starts serving.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DaemonError {
    /// The host key or peer store could not be opened.
    #[error(transparent)]
    Store(#[from] StoreError),

    /// The local IPC socket could not be bound.
    #[error(transparent)]
    Ipc(#[from] IpcError),

    /// The ADB server address or transport layer failed.
    #[error(transparent)]
    Core(#[from] libretab_core::Error),

    /// The settings file exists but cannot be used.
    #[error(transparent)]
    Settings(#[from] SettingsError),

    /// A setup argument was invalid.
    #[error("{0}")]
    Setup(String),
}

/// Run `libretabd` until it receives a [`IpcRequest::Shutdown`].
///
/// # Errors
/// Returns [`DaemonError`] if the store, settings or IPC socket cannot be
/// opened.
pub fn run(config: DaemonConfig) -> Result<(), DaemonError> {
    let store = TrustStore::open(&config.data_dir)?;
    // Fail before accepting clients if the user edited a value out of range:
    // silently streaming with different settings would be hard to notice.
    let settings = Settings::load(&config.data_dir)?;
    let mut listener = IpcListener::bind(&config.socket_path)?;
    // Discovery is best effort: a machine with no usable network still serves
    // ADB sessions, and the dashboard simply shows no Wi-Fi tablets.
    let discovery = if config.wifi {
        match Discovery::start() {
            Ok(discovery) => {
                tracing::info!("Wi-Fi discovery browsing {}", wifi::SERVICE_TYPE);
                Some(discovery)
            }
            Err(err) => {
                tracing::warn!(%err, "Wi-Fi discovery unavailable; ADB devices still work");
                None
            }
        }
    } else {
        tracing::debug!("Wi-Fi discovery disabled");
        None
    };
    tracing::info!(
        socket = %config.socket_path.display(),
        data_dir = %config.data_dir.display(),
        display = config.display.name(),
        bitrate_mbps = settings.bitrate_mbps,
        keyframe_seconds = settings.keyframe_seconds,
        host_fingerprint = %hex::encode(&store.host_keypair().public_key()[..4]),
        "libretabd listening"
    );

    let mut daemon = Daemon {
        config,
        settings,
        store,
        shared: Arc::new(Mutex::new(Shared::default())),
        pending: None,
        session: None,
        next_pairing_id: 1,
        pair_retry_after: None,
        discovery,
    };

    loop {
        match listener.accept() {
            Ok(mut connection) => {
                if daemon.handle(&mut connection) {
                    break;
                }
            }
            Err(IpcError::Io(err)) => {
                // A persistent accept error (for example EMFILE) must not spin
                // the CPU; back off briefly and keep serving other clients.
                tracing::warn!(%err, "IPC accept failed");
                thread::sleep(Duration::from_millis(50));
            }
            Err(err) => {
                tracing::debug!(%err, "ignoring failed IPC connection");
            }
        }
    }

    daemon.stop_session();
    daemon.pending = None;
    tracing::info!("libretabd stopped");
    Ok(())
}

#[derive(Debug)]
struct Shared {
    connection: ConnectionState,
    active: Option<ActiveSessionInfo>,
    stats: Option<PipelineSnapshot>,
    last_error: Option<String>,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            connection: ConnectionState::Idle,
            active: None,
            stats: None,
            last_error: None,
        }
    }
}

struct Pending {
    id: u64,
    pairing: PendingPairing,
    target: TargetMeta,
    stream: TcpStream,
}

/// Everything about a connection target that outlives the raw stream.
#[derive(Debug, Clone)]
struct TargetMeta {
    /// Session line / log label (`adb:SERIAL`, `wifi:ADDR`).
    label: String,
    /// ADB serial, which is also what the trust store records for ADB peers.
    adb_serial: Option<String>,
    /// Static key the tablet advertised over mDNS, used to choose the peer
    /// before an `IK` handshake.
    discovered_key: Option<[u8; 32]>,
}

struct SessionControl {
    stop: Arc<AtomicBool>,
    stream: TcpStream,
    join: Option<JoinHandle<()>>,
    peer_key: [u8; 32],
    /// Set by the session thread as its last action. A peer that simply goes
    /// away ends the thread without any IPC request, so the handle has to be
    /// reaped before the next request can start a new session (B-063).
    done: Arc<AtomicBool>,
}

impl SessionControl {
    fn stop_and_join(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Unblock both the writer (socket write) and the reader (socket read).
        let _ = self.stream.shutdown(Shutdown::Both);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

struct Daemon {
    config: DaemonConfig,
    /// Current settings; also persisted in `config.toml` under the data dir.
    settings: Settings,
    store: TrustStore,
    shared: Arc<Mutex<Shared>>,
    pending: Option<Pending>,
    session: Option<SessionControl>,
    next_pairing_id: u64,
    pair_retry_after: Option<Instant>,
    discovery: Option<Discovery>,
}

impl Daemon {
    /// Handle one IPC connection. Returns `true` when the daemon should stop.
    fn handle(&mut self, connection: &mut IpcConnection) -> bool {
        let request = match connection.read_request() {
            Ok(request) => request,
            Err(IpcError::Closed) => return false,
            Err(err) => {
                tracing::debug!(%err, "ignoring IPC connection that sent no valid request");
                return false;
            }
        };

        let (response, shutdown) = self.dispatch(request);
        if let Err(err) = connection.write_response(&response) {
            tracing::warn!(%err, "failed to send IPC response");
        }
        shutdown
    }

    fn dispatch(&mut self, request: IpcRequest) -> (IpcResponse, bool) {
        // A session whose peer vanished (app killed, Wi-Fi lost) ends its
        // thread but leaves `self.session` set. Reap it first so `status`,
        // `pair` and `connect` all agree the daemon is idle (B-063).
        self.reap_session();
        match request {
            IpcRequest::Status => (self.status(), false),
            IpcRequest::ListDevices => (self.list_devices(), false),
            IpcRequest::Pair { target } => (self.begin_pair(&target), false),
            IpcRequest::ConfirmPair { pairing_id, accept } => {
                (self.confirm_pair(pairing_id, accept), false)
            }
            IpcRequest::Connect { target } => (self.connect(&target), false),
            IpcRequest::Disconnect => {
                self.stop_session();
                self.pending = None;
                (
                    IpcResponse::Ok {
                        message: "disconnected".to_owned(),
                    },
                    false,
                )
            }
            IpcRequest::Unpair { selector } => (self.unpair(&selector), false),
            IpcRequest::SetSettings { settings } => (self.set_settings(settings), false),
            IpcRequest::Shutdown => {
                self.stop_session();
                self.pending = None;
                (
                    IpcResponse::Ok {
                        message: "shutting down".to_owned(),
                    },
                    true,
                )
            }
        }
    }

    fn status(&self) -> IpcResponse {
        let shared = lock_shared(&self.shared);
        IpcResponse::Status(Box::new(DaemonStatus {
            protocol_version: PROTOCOL_VERSION,
            state: shared.connection,
            display_backend: self.config.display.name().to_owned(),
            settings: self.settings,
            host_fingerprint: hex::encode(&self.store.host_keypair().public_key()[..4]),
            active: shared.active.clone(),
            stats: shared.stats,
            paired_peers: self.store.peers().iter().map(peer_summary).collect(),
            last_error: shared.last_error.clone(),
        }))
    }

    /// Persist new settings and remember them for the next session.
    ///
    /// The encoder is built when a session starts, so the running session is
    /// deliberately left alone rather than restarting the stream under the
    /// user.
    fn set_settings(&mut self, settings: Settings) -> IpcResponse {
        if let Err(err) = settings.save(&self.config.data_dir) {
            return error_response(err.to_string());
        }
        self.settings = settings;
        let active = if self.session.is_some() {
            " The active session keeps its encoder; reconnect to apply them."
        } else {
            " They apply to the next session."
        };
        IpcResponse::Ok {
            message: format!(
                "saved settings: {} Mbit/s, keyframe every {} s.{active}",
                settings.bitrate_mbps, settings.keyframe_seconds
            ),
        }
    }

    fn list_devices(&self) -> IpcResponse {
        let mut devices = Vec::new();
        let mut warnings = Vec::new();

        match self.config.adb.devices() {
            Ok(adb_devices) => {
                for device in adb_devices {
                    let paired = self.store.find_by_serial(&device.serial);
                    devices.push(VisibleDevice {
                        id: format!("adb:{}", device.serial),
                        transport: DeviceTransport::Adb,
                        state: state_name(&device.state),
                        model: None,
                        paired_name: paired.map(|peer| peer.name.clone()),
                        paired_fingerprint: paired.map(TrustedPeer::fingerprint),
                    });
                }
            }
            // A Wi-Fi-only setup must still list tablets, so an unreachable ADB
            // server is a warning next to the results rather than an error.
            Err(err) => warnings.push(format!("adb: {err}")),
        }

        if let Some(discovery) = &self.discovery {
            for tablet in discovery.tablets() {
                let paired = tablet
                    .public_key
                    .and_then(|key| self.store.find_by_key(&key));
                devices.push(VisibleDevice {
                    id: format!("wifi:{}", tablet.id()),
                    transport: DeviceTransport::Wifi,
                    state: "discovered".to_owned(),
                    model: Some(tablet.device_name),
                    paired_name: paired.map(|peer| peer.name.clone()),
                    paired_fingerprint: paired.map(TrustedPeer::fingerprint),
                });
            }
        }

        IpcResponse::Devices { devices, warnings }
    }

    fn begin_pair(&mut self, target: &DeviceTarget) -> IpcResponse {
        if self.session.is_some() {
            return error_response("a session is active; disconnect first".to_owned());
        }
        if self.pending.is_some() {
            return error_response("a pairing is already in progress".to_owned());
        }
        if let Some(retry_after) = self.pair_retry_after {
            let now = Instant::now();
            if now < retry_after {
                let remaining = retry_after.duration_since(now).as_secs().max(1);
                return error_response(format!("too many pairing attempts; retry in {remaining}s"));
            }
        }

        let (stream, meta) = match self.open_target(target) {
            Ok(found) => found,
            Err(message) => return error_response(message),
        };
        if let Err(err) = set_handshake_timeouts(&stream) {
            return error_response(format!("could not configure handshake timeout: {err}"));
        }
        let control = match stream.try_clone() {
            Ok(control) => control,
            Err(err) => return error_response(format!("could not clone session stream: {err}")),
        };

        let pairing = match pair(
            Box::new(stream),
            Role::Initiator,
            self.store.host_keypair(),
            host_hello(),
        ) {
            Ok(pairing) => pairing,
            Err(err) => {
                self.pair_retry_after = Some(Instant::now() + PAIR_RETRY_COOLDOWN);
                return error_response(format!("pairing failed: {err}"));
            }
        };

        let id = self.next_pairing_id;
        self.next_pairing_id = self.next_pairing_id.wrapping_add(1);
        let challenge = PairChallenge {
            pairing_id: id,
            device_name: pairing.peer_hello().device_name.clone(),
            code: pairing.sas().as_string(),
            fingerprint: hex::encode(&pairing.peer_static()[..4]),
        };
        self.pending = Some(Pending {
            id,
            pairing,
            target: meta,
            stream: control,
        });
        {
            let mut shared = lock_shared(&self.shared);
            shared.connection = ConnectionState::Pairing;
        }
        IpcResponse::PairChallenge(challenge)
    }

    fn confirm_pair(&mut self, pairing_id: u64, accept: bool) -> IpcResponse {
        let Some(pending) = self.pending.take() else {
            return error_response("no pairing is in progress".to_owned());
        };
        if pending.id != pairing_id {
            self.pending = Some(pending);
            return error_response("unknown pairing id".to_owned());
        }

        if !accept {
            self.pair_retry_after = Some(Instant::now() + PAIR_RETRY_COOLDOWN);
            {
                let mut shared = lock_shared(&self.shared);
                shared.connection = ConnectionState::Idle;
            }
            return IpcResponse::Ok {
                message: "pairing rejected".to_owned(),
            };
        }

        let Pending {
            pairing,
            target,
            stream,
            ..
        } = pending;
        let peer_hello = pairing.peer_hello().clone();
        let peer_key = *pairing.peer_static();
        let peer = TrustedPeer {
            public_key: peer_key,
            name: peer_hello.device_name,
            adb_serial: target.adb_serial.clone(),
            paired_at_unix_s: now_unix_seconds(),
        };
        if let Err(err) = self.store.trust_peer(peer) {
            {
                let mut shared = lock_shared(&self.shared);
                shared.connection = ConnectionState::Idle;
            }
            return error_response(format!("could not save paired device: {err}"));
        }
        self.pair_retry_after = None;
        let session = pairing.confirm();
        self.start_session(session, target, peer_key, stream)
    }

    fn connect(&mut self, target: &DeviceTarget) -> IpcResponse {
        if self.session.is_some() {
            return error_response("already connected; disconnect first".to_owned());
        }
        if self.pending.is_some() {
            return error_response("finish or reject the pending pairing first".to_owned());
        }

        let (stream, meta) = match self.open_target(target) {
            Ok(found) => found,
            Err(message) => return error_response(message),
        };
        let peer = match self.peer_for_target(&meta) {
            Ok(peer) => peer,
            Err(message) => return error_response(message),
        };

        if let Err(err) = set_handshake_timeouts(&stream) {
            return error_response(format!("could not configure handshake timeout: {err}"));
        }
        let control = match stream.try_clone() {
            Ok(control) => control,
            Err(err) => return error_response(format!("could not clone session stream: {err}")),
        };

        let session = match reconnect(
            Box::new(stream),
            Role::Initiator,
            self.store.host_keypair(),
            Some(&peer.public_key),
            host_hello(),
        ) {
            Ok(session) => session,
            Err(err) => return error_response(format!("reconnect failed: {err}")),
        };

        self.start_session(session, meta, peer.public_key, control)
    }

    fn unpair(&mut self, selector: &str) -> IpcResponse {
        let peer = match self.store.find_by_selector(selector) {
            Ok(peer) => peer.clone(),
            Err(err) => return error_response(err.to_string()),
        };

        if self
            .session
            .as_ref()
            .is_some_and(|control| control.peer_key == peer.public_key)
        {
            self.stop_session();
        }

        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.pairing.peer_static() == &peer.public_key)
        {
            self.pending = None;
            let mut shared = lock_shared(&self.shared);
            shared.connection = ConnectionState::Idle;
        }

        match self.store.revoke_peer(&peer.public_key) {
            Ok(true) => IpcResponse::Ok {
                message: format!("unpaired {} ({})", peer.name, peer.fingerprint()),
            },
            Ok(false) => error_response("device was already unpaired".to_owned()),
            Err(err) => error_response(format!("could not save peer list: {err}")),
        }
    }

    fn stop_session(&mut self) {
        if let Some(mut control) = self.session.take() {
            control.stop_and_join();
        }
        let mut shared = lock_shared(&self.shared);
        shared.connection = ConnectionState::Idle;
        shared.active = None;
        shared.stats = None;
    }

    /// Drop a `SessionControl` whose thread has already finished on its own.
    ///
    /// The session thread clears the shared state when it ends, but only an
    /// explicit `disconnect`, shutdown or unpair used to take the handle. After
    /// an app kill or a lost network, `status` therefore said idle while
    /// `connect` and `pair` kept refusing with "already connected" until the
    /// daemon restarted.
    fn reap_session(&mut self) {
        let ended = self
            .session
            .as_ref()
            .is_some_and(|control| control.done.load(Ordering::Relaxed));
        if ended {
            tracing::debug!("reaping a session that ended on its own");
            self.stop_session();
        }
    }

    fn start_session(
        &mut self,
        session: Session,
        target: TargetMeta,
        peer_key: [u8; 32],
        control: TcpStream,
    ) -> IpcResponse {
        if let Err(err) = configure_session_socket(&control) {
            return error_response(format!("could not configure the session socket: {err}"));
        }
        let reader_stream = match control.try_clone() {
            Ok(stream) => stream,
            Err(err) => return error_response(format!("could not clone session stream: {err}")),
        };
        let shutdown_stream = match control.try_clone() {
            Ok(stream) => stream,
            Err(err) => return error_response(format!("could not clone session stream: {err}")),
        };

        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let (started_tx, started_rx) = mpsc::sync_channel(1);
        let session_peer_name = session.peer_hello().device_name.clone();
        let context = SessionContext {
            session,
            display: self.config.display,
            pipeline: PipelineConfig {
                bitrate_bps: self.settings.bitrate_bps(),
                keyframe_seconds: self.settings.keyframe_seconds,
                duplicate_idle_frames: self.settings.duplicate_idle_frames,
            },
            reader_stream,
            shutdown_stream,
            peer_name: session_peer_name,
            transport: target.label.clone(),
            peer_key,
            shared: Arc::clone(&self.shared),
            stop: Arc::clone(&stop),
            done: Arc::clone(&done),
            started: started_tx,
        };

        let handle = match thread::Builder::new()
            .name("libretab-session".to_owned())
            .spawn(move || run_session(context))
        {
            Ok(handle) => handle,
            Err(err) => return error_response(format!("could not start session thread: {err}")),
        };

        match started_rx.recv_timeout(SESSION_START_TIMEOUT) {
            Ok(Ok(info)) => {
                // Only an ADB serial goes in the peer store; a Wi-Fi address is
                // a DHCP lease, not an identity.
                if let Some(serial) = &target.adb_serial
                    && let Err(err) = self.store.record_adb_serial(&peer_key, serial)
                {
                    tracing::warn!(%err, "could not remember ADB serial for paired device");
                }
                self.session = Some(SessionControl {
                    stop,
                    stream: control,
                    join: Some(handle),
                    peer_key,
                    done,
                });
                IpcResponse::Connected(info)
            }
            Ok(Err(message)) => {
                let _ = handle.join();
                error_response(message)
            }
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                let _ = control.shutdown(Shutdown::Both);
                error_response("timed out starting the display pipeline".to_owned())
            }
        }
    }

    fn resolve_device(&self, serial: Option<String>) -> Result<(String, AdbDevice), String> {
        let devices = self
            .config
            .adb
            .devices()
            .map_err(|err| format!("adb: {err}"))?;

        if let Some(serial) = serial {
            let device = devices
                .into_iter()
                .find(|device| device.serial == serial)
                .ok_or_else(|| format!("device {serial} not found"))?;
            if device.state != AdbDeviceState::Device {
                return Err(format!(
                    "device {serial} is not ready ({})",
                    state_name(&device.state)
                ));
            }
            return Ok((serial, device));
        }

        let mut ready: Vec<AdbDevice> = devices
            .into_iter()
            .filter(|device| device.state == AdbDeviceState::Device)
            .collect();
        match ready.len() {
            0 => Err("no ready ADB device; connect the tablet and authorize USB debugging".into()),
            1 => {
                let device = ready.remove(0);
                Ok((device.serial.clone(), device))
            }
            _ => {
                let serials = ready
                    .iter()
                    .map(|device| device.serial.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                Err(format!(
                    "multiple ready devices ({serials}); pass --serial to choose one"
                ))
            }
        }
    }

    fn peer_for_serial(&self, serial: &str) -> Result<TrustedPeer, String> {
        if let Some(peer) = self.store.find_by_serial(serial) {
            return Ok(peer.clone());
        }
        if self.store.peers().is_empty() {
            return Err("no paired tablets; run `libretab pair` first".to_owned());
        }
        if self.store.peers().len() == 1 {
            // The serial can change (for example a different USB port on some
            // devices). IK still authenticates the key, so a different tablet
            // simply fails the handshake rather than being trusted.
            return Ok(self.store.peers()[0].clone());
        }
        Err("this device is not paired and several tablets are paired; pair it first".to_owned())
    }

    /// Open the byte stream for `target` and remember how it was reached.
    fn open_target(&self, target: &DeviceTarget) -> Result<(TcpStream, TargetMeta), String> {
        match target {
            DeviceTarget::Adb { serial } => {
                let (serial, _device) = self.resolve_device(serial.clone())?;
                let stream = self
                    .config
                    .adb
                    .open(&serial)
                    .map_err(|err| format!("adb: {err}"))?;
                Ok((
                    stream,
                    TargetMeta {
                        label: format!("adb:{serial}"),
                        adb_serial: Some(serial),
                        discovered_key: None,
                    },
                ))
            }
            DeviceTarget::Wifi { address } => {
                let address = address.trim();
                if address.is_empty() {
                    return Err("Wi-Fi address is empty; use the address the app shows".to_owned());
                }
                // Discovery is only needed to find the *stored key*; dialling
                // the address works even when mDNS is blocked.
                let discovered = self.discovery.as_ref().and_then(|d| d.find(address));
                let stream = wifi::connect(address, wifi::CONNECT_TIMEOUT)
                    .map_err(|err| format!("wifi {address}: {err}"))?;
                Ok((
                    stream,
                    TargetMeta {
                        label: format!("wifi:{address}"),
                        adb_serial: None,
                        discovered_key: discovered.and_then(|advert| advert.public_key),
                    },
                ))
            }
        }
    }

    /// Choose the stored key for `IK` before the handshake starts.
    fn peer_for_target(&self, target: &TargetMeta) -> Result<TrustedPeer, String> {
        if let Some(serial) = &target.adb_serial {
            return self.peer_for_serial(serial);
        }
        if let Some(key) = target.discovered_key {
            if let Some(peer) = self.store.find_by_key(&key) {
                return Ok(peer.clone());
            }
            return Err(
                "this tablet is not paired with this host; run `libretab pair <address>` first"
                    .to_owned(),
            );
        }
        // A manually typed address (or an advertisement without a key) gives no
        // way to name the peer key up front. With one stored peer this still
        // works: IK authenticates the tablet, so a stranger simply fails the
        // handshake. With several, guessing would leak which tablets the host
        // knows, so ask the user to pair.
        if self.store.peers().is_empty() {
            return Err("no paired tablets; run `libretab pair <address>` first".to_owned());
        }
        if self.store.peers().len() == 1 {
            return Ok(self.store.peers()[0].clone());
        }
        Err("the tablet advertised no key and several tablets are paired; pair it first".to_owned())
    }
}

struct SessionContext {
    session: Session,
    display: DisplayKind,
    /// Settings snapshot taken when the session started.
    pipeline: PipelineConfig,
    reader_stream: TcpStream,
    shutdown_stream: TcpStream,
    peer_name: String,
    transport: String,
    peer_key: [u8; 32],
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    /// Set as the last action of the session thread; see `SessionControl`.
    done: Arc<AtomicBool>,
    started: mpsc::SyncSender<Result<ActiveSessionInfo, String>>,
}

/// Open the selected display backend before a session starts.
///
/// Failure is reported to the waiting client as a setup error, so the caller
/// can stop the reader and socket cleanly.
fn open_backend(display: DisplayKind) -> Result<Box<dyn DisplayBackend>, String> {
    match display {
        DisplayKind::Fake => Ok(Box::new(FakeDisplay::new())),
        #[cfg(unix)]
        DisplayKind::Evdi => libretab_display::EvdiBackend::new()
            .map(|backend| Box::new(backend) as Box<dyn DisplayBackend>)
            .map_err(|err| format!("could not start the evdi backend: {err}")),
        #[cfg(windows)]
        DisplayKind::IddCx => libretab_display::WindowsDisplayBackend::connect_default()
            .map(|backend| Box::new(backend) as Box<dyn DisplayBackend>)
            .map_err(|err| format!("could not reach the LibreTab display helper: {err}")),
    }
}

fn run_session(context: SessionContext) {
    let SessionContext {
        session,
        display,
        pipeline: pipeline_config,
        reader_stream,
        shutdown_stream,
        peer_name,
        transport,
        peer_key,
        shared,
        stop,
        done,
        started,
    } = context;
    let capabilities = session.peer_hello().capabilities.clone();
    let (mut reader, mut writer) = session.into_split(Box::new(reader_stream));

    let (messages_tx, messages_rx) = mpsc::channel::<Message>();
    let keyframe_requested = Arc::new(AtomicBool::new(false));
    let reader_stop = Arc::clone(&stop);
    let reader_keyframe = Arc::clone(&keyframe_requested);
    let mut input = open_input_sink(display);
    let reader_handle = thread::Builder::new()
        .name("libretab-session-reader".to_owned())
        .spawn(move || {
            read_session_messages(
                &mut reader,
                &mut *input,
                &reader_stop,
                &reader_keyframe,
                &messages_tx,
            );
        });

    let backend = match open_backend(display) {
        Ok(backend) => backend,
        Err(message) => {
            let _ = started.send(Err(message));
            stop.store(true, Ordering::Relaxed);
            let _ = shutdown_stream.shutdown(Shutdown::Both);
            if let Ok(handle) = reader_handle {
                let _ = handle.join();
            }
            return;
        }
    };

    let pipeline = DisplayPipeline::start(
        backend,
        &peer_name,
        &capabilities,
        pipeline_config,
        open_encoder,
    );
    let mut pipeline = match pipeline {
        Ok(pipeline) => pipeline,
        Err(err) => {
            let _ = started.send(Err(format!("could not start display pipeline: {err}")));
            stop.store(true, Ordering::Relaxed);
            let _ = shutdown_stream.shutdown(Shutdown::Both);
            if let Ok(handle) = reader_handle {
                let _ = handle.join();
            }
            set_idle(&shared);
            return;
        }
    };

    if stop.load(Ordering::Relaxed) {
        // The client timed out or disconnected while the encoder was opening.
        let _ = pipeline.finish_with_writer(None);
        let _ = started.send(Err("session cancelled".to_owned()));
        let _ = shutdown_stream.shutdown(Shutdown::Both);
        if let Ok(handle) = reader_handle {
            let _ = handle.join();
        }
        set_idle(&shared);
        return;
    }

    let info = ActiveSessionInfo {
        peer_name,
        peer_fingerprint: hex::encode(&peer_key[..4]),
        transport,
        display_backend: display.name().to_owned(),
        encoder_backend: pipeline.encoder_backend().to_owned(),
        active_mode: pipeline.active_mode(),
    };
    {
        let mut shared = lock_shared(&shared);
        shared.connection = ConnectionState::Connected;
        shared.active = Some(info.clone());
        shared.stats = Some(pipeline.stats().into());
        shared.last_error = None;
    }
    let _ = started.send(Ok(info));

    let mut last_error = None;
    while !stop.load(Ordering::Relaxed) {
        if keyframe_requested.swap(false, Ordering::Relaxed) {
            pipeline.request_keyframe();
        }
        while let Ok(message) = messages_rx.try_recv() {
            if let Err(err) = writer.send_message(&message) {
                if !stop.load(Ordering::Relaxed) {
                    last_error = Some(format!("control write failed: {err}"));
                }
                stop.store(true, Ordering::Relaxed);
                break;
            }
        }

        match pipeline.step(SESSION_POLL_INTERVAL) {
            Ok(_) => {}
            Err(err) => {
                if !stop.load(Ordering::Relaxed) {
                    last_error = Some(format!("display pipeline stopped: {err}"));
                }
                break;
            }
        }
        let send_started = std::time::Instant::now();
        match pipeline.drain_to_writer(&mut writer) {
            Ok(sent) => {
                if sent > 0 {
                    pipeline.record_send(send_started.elapsed());
                }
            }
            Err(err) => {
                if !stop.load(Ordering::Relaxed) {
                    last_error = Some(format!("video write failed: {err}"));
                }
                break;
            }
        }
        {
            let mut shared = lock_shared(&shared);
            shared.stats = Some(pipeline.stats().into());
            // The compositor can switch modes mid-session (kscreen-doctor,
            // display settings); report the mode the pipeline is actually
            // using rather than the one it started with (B-007).
            let mode = pipeline.active_mode();
            if let Some(active) = shared.active.as_mut() {
                active.active_mode = mode;
            }
        }
    }

    let _ = pipeline.finish_with_writer(Some(&mut writer));
    let _ = writer.goodbye(GoodbyeReason::UserRequested);
    stop.store(true, Ordering::Relaxed);
    let _ = shutdown_stream.shutdown(Shutdown::Both);
    if let Ok(handle) = reader_handle {
        let _ = handle.join();
    }

    {
        let mut shared = lock_shared(&shared);
        shared.connection = ConnectionState::Idle;
        shared.active = None;
        shared.stats = None;
        if let Some(err) = last_error {
            tracing::warn!(%err, "session ended");
            shared.last_error = Some(err);
        }
    }
    // Last action: the daemon may reap the handle now. Set after the shared
    // state so a reaped session never looks live again (B-063).
    done.store(true, Ordering::Relaxed);
}

/// Create the input sink for this session.
///
/// Input must never take a working stream down: a missing `/dev/uinput`
/// permission or a compositor that cannot be queried logs a warning and the
/// session continues without input.
fn open_input_sink(display: DisplayKind) -> Box<dyn InputSink> {
    #[cfg(target_os = "linux")]
    if display == DisplayKind::Evdi {
        let mapping = OutputMapping::new(EVDI_OUTPUT_NAME);
        match UinputSink::open(mapping) {
            Ok(sink) => {
                if let Some(geometry) = sink.geometry() {
                    tracing::info!(
                        output = EVDI_OUTPUT_NAME,
                        x = geometry.x,
                        y = geometry.y,
                        width = geometry.width,
                        height = geometry.height,
                        "input devices ready, assigned to the virtual output"
                    );
                } else {
                    tracing::warn!(
                        output = EVDI_OUTPUT_NAME,
                        "virtual output is not in the compositor layout yet; input will retry"
                    );
                }
                return Box::new(sink);
            }
            Err(err) => tracing::warn!(%err, "input injection disabled for this session"),
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = display;
    Box::new(NullSink)
}

fn read_session_messages(
    reader: &mut libretab_core::SessionReader,
    input: &mut dyn InputSink,
    stop: &AtomicBool,
    keyframe_requested: &AtomicBool,
    messages: &mpsc::Sender<Message>,
) {
    while !stop.load(Ordering::Relaxed) {
        let frame = match reader.recv_frame() {
            Ok(frame) => frame,
            Err(err) => {
                if !stop.load(Ordering::Relaxed) {
                    tracing::debug!(%err, "session reader stopped");
                }
                break;
            }
        };
        if frame.channel == Channel::Input {
            apply_input_frame(input, &frame.payload);
            continue;
        }
        if frame.channel != Channel::Control {
            continue;
        }
        match Message::decode(&frame.payload) {
            Ok(Message::Ping(ping)) => {
                let pong = Message::Pong(Pong {
                    nonce: ping.nonce,
                    sent_us: ping.sent_us,
                });
                if messages.send(pong).is_err() {
                    break;
                }
            }
            Ok(Message::KeyframeRequest(_)) => {
                keyframe_requested.store(true, Ordering::Relaxed);
            }
            Ok(Message::Goodbye(_)) => break,
            Ok(_) => {}
            Err(err) => {
                tracing::debug!(%err, "invalid control message from peer");
                break;
            }
        }
    }
    stop.store(true, Ordering::Relaxed);
}

/// Decode one input frame and inject its events in order.
///
/// A malformed frame is dropped and the session kept: input is not worth
/// tearing down a working stream for. Injection failures are likewise logged
/// once and then at debug level, so an unavailable device does not flood the
/// log at the tablet's event rate.
fn apply_input_frame(input: &mut dyn InputSink, payload: &[u8]) {
    let frame = match InputFrame::decode(payload) {
        Ok(frame) => frame,
        Err(err) => {
            tracing::debug!(%err, "dropping an invalid input frame");
            return;
        }
    };
    for event in &frame.events {
        if let Err(err) = input.apply(event) {
            tracing::debug!(%err, "dropping an input event");
        }
    }
}

fn set_idle(shared: &Mutex<Shared>) {
    let mut shared = lock_shared(shared);
    shared.connection = ConnectionState::Idle;
    shared.active = None;
    shared.stats = None;
}

fn lock_shared(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

fn error_response(message: String) -> IpcResponse {
    IpcResponse::Error { message }
}

fn peer_summary(peer: &TrustedPeer) -> PeerSummary {
    PeerSummary {
        name: peer.name.clone(),
        fingerprint: peer.fingerprint(),
        public_key_hex: peer.public_key_hex(),
        adb_serial: peer.adb_serial.clone(),
        paired_at_unix_s: peer.paired_at_unix_s,
    }
}

fn state_name(state: &AdbDeviceState) -> String {
    match state {
        AdbDeviceState::Device => "device".to_owned(),
        AdbDeviceState::Offline => "offline".to_owned(),
        AdbDeviceState::Unauthorized => "unauthorized".to_owned(),
        AdbDeviceState::Other(other) => other.clone(),
    }
}

fn set_handshake_timeouts(stream: &TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))
}

/// Timeouts and keepalive for a stream that is about to carry a session.
///
/// The read side stays blocking: the reader waits for control messages until
/// the writer shuts the socket down. The write side is bounded so a peer that
/// vanished (radio off, out of range) cannot pin the session thread inside a
/// TCP write for the kernel's retransmission window (B-064). Keepalive covers
/// a static screen with idle frames disabled, where no writes would trip the
/// write timeout.
fn configure_session_socket(stream: &TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(None)?;
    stream.set_write_timeout(Some(SESSION_WRITE_TIMEOUT))?;
    let keepalive = TcpKeepalive::new()
        .with_time(SESSION_KEEPALIVE_IDLE)
        .with_interval(SESSION_KEEPALIVE_INTERVAL);
    SockRef::from(stream).set_tcp_keepalive(&keepalive)
}

/// The `Hello` the host sends inside its encrypted handshake message.
///
/// The protocol validates that `Capabilities` lists at least one display mode,
/// so the host advertises a conservative set of common panel modes. The
/// tablet's own list drives the EDID and encoder mode selection.
fn host_hello() -> Hello {
    Hello {
        version: PROTOCOL_VERSION,
        device_name: host_name(),
        capabilities: Capabilities {
            display_modes: vec![
                DisplayMode {
                    width: 2000,
                    height: 1200,
                    refresh_mhz: 60_000,
                },
                DisplayMode {
                    width: 1920,
                    height: 1080,
                    refresh_mhz: 60_000,
                },
                DisplayMode {
                    width: 1280,
                    height: 800,
                    refresh_mhz: 60_000,
                },
            ],
            decoders: Vec::new(),
            // The host consumes input; these numbers describe what a tablet
            // may send. The pen block stays empty because the host has no
            // digitizer of its own to offer.
            input: InputCapabilities {
                touch_points: 10,
                pen: None,
            },
            media: MediaCapabilities {
                camera: false,
                camera_count: 0,
                microphone: false,
                speakers: false,
            },
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
        },
    }
}

fn host_name() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "LibreTab host".to_owned())
}

#[cfg(feature = "ffmpeg")]
fn open_encoder(
    mode: DisplayMode,
    config: &PipelineConfig,
) -> Result<Box<dyn Encoder>, EncodeError> {
    let encoder_config = EncoderConfig::from_display_mode(
        mode.width,
        mode.height,
        mode.refresh_mhz,
        config.bitrate_bps,
        config.keyframe_seconds,
    )?;
    Ok(Box::new(FfmpegEncoder::open(encoder_config)?))
}

#[cfg(not(feature = "ffmpeg"))]
fn open_encoder(
    _mode: DisplayMode,
    _config: &PipelineConfig,
) -> Result<Box<dyn Encoder>, EncodeError> {
    Err(EncodeError::NoBackend {
        tried: "this libretabd was built without the `ffmpeg` feature".to_owned(),
    })
}

#[cfg(test)]
mod display_kind_tests {
    use super::DisplayKind;

    #[test]
    fn parses_and_names_the_fake_backend() {
        assert_eq!(DisplayKind::parse("fake"), Some(DisplayKind::Fake));
        assert_eq!(DisplayKind::Fake.name(), "fake");
    }

    #[test]
    fn rejects_an_unknown_backend() {
        assert_eq!(DisplayKind::parse("magic"), None);
    }

    #[cfg(unix)]
    #[test]
    fn parses_and_names_the_evdi_backend() {
        assert_eq!(DisplayKind::parse("evdi"), Some(DisplayKind::Evdi));
        assert_eq!(DisplayKind::Evdi.name(), "evdi");
    }

    #[cfg(windows)]
    #[test]
    fn parses_and_names_the_iddcx_backend() {
        assert_eq!(DisplayKind::parse("iddcx"), Some(DisplayKind::IddCx));
        assert_eq!(DisplayKind::IddCx.name(), "iddcx");
    }
}

#[cfg(test)]
mod input_tests {
    use super::*;
    use libretab_input::InputError;
    use libretab_proto::input::{
        InputEvent as ProtoInputEvent, PenEvent, PenPhase, PenTool, TouchEvent, TouchPhase,
        TouchPoint,
    };

    /// Records what reached the sink, so ordering and dropping are visible.
    #[derive(Default)]
    struct RecordingSink {
        events: Vec<ProtoInputEvent>,
    }

    impl InputSink for RecordingSink {
        fn apply(&mut self, event: &ProtoInputEvent) -> Result<(), InputError> {
            self.events.push(event.clone());
            Ok(())
        }
    }

    fn touch(x: u16) -> ProtoInputEvent {
        ProtoInputEvent::Touch(TouchEvent {
            phase: TouchPhase::Move,
            points: vec![TouchPoint {
                id: 0,
                x,
                y: 0,
                pressure: 65_535,
                size: 0,
            }],
            event_us: 0,
        })
    }

    #[test]
    fn events_are_applied_in_frame_order() {
        let frame = InputFrame {
            seq: 3,
            events: vec![touch(1), touch(2), ProtoInputEvent::Cancel],
        };
        let mut sink = RecordingSink::default();
        apply_input_frame(&mut sink, &frame.encode().expect("encode"));
        assert_eq!(sink.events, frame.events);
    }

    #[test]
    fn a_malformed_frame_is_dropped_without_disturbing_the_rest() {
        let mut sink = RecordingSink::default();
        apply_input_frame(&mut sink, &[0xff, 0xff, 0xff]);
        assert!(sink.events.is_empty(), "garbage must not reach the sink");
    }

    #[test]
    fn an_empty_frame_is_dropped() {
        let mut sink = RecordingSink::default();
        // `encode` refuses an empty frame, so feed the bytes a peer would have
        // to send: postcard encodes an empty vector as a single zero byte.
        apply_input_frame(&mut sink, &[0x00, 0x00]);
        assert!(sink.events.is_empty());
    }

    #[test]
    fn a_pen_event_survives_the_round_trip() {
        let pen = ProtoInputEvent::Pen(PenEvent {
            phase: PenPhase::Hover,
            x: 123,
            y: 456,
            pressure: 0,
            tilt_x: -1_500,
            tilt_y: 900,
            distance: 42,
            tool: PenTool::Eraser,
            buttons: 0b10,
            event_us: 7,
        });
        let frame = InputFrame {
            seq: 1,
            events: vec![pen.clone()],
        };
        let mut sink = RecordingSink::default();
        apply_input_frame(&mut sink, &frame.encode().expect("encode"));
        assert_eq!(sink.events, vec![pen]);
    }
}
