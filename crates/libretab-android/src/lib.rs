//! UniFFI bindings for the LibreTab Android app.
//!
//! The app never reimplements the protocol. It opens an Android `LocalSocket`
//! (`localabstract:libretab`), duplicates the descriptor and hands the copy to
//! these bindings, which run the same Noise handshake, framing and message
//! decoding as the host daemon. Video frames come back as bytes ready for
//! `MediaCodec`; control messages are decoded here into typed
//! [`SessionEvent`]s.
//!
//! Threading: call [`TabletSession::recv_event`] from a dedicated receive
//! thread and the send methods from anywhere else. Reader and writer are
//! independent, so a blocked receive never stalls a `Ping` or a
//! `KeyframeRequest`.
//!
//! Descriptor ownership: every `fd` argument is a *duplicate* the caller made
//! for us. The bindings close it; the app's own socket stays open.

// `File::from_raw_fd`, `dup` and `shutdown` are the only unsafe calls. They are
// confined to the `fd` helpers and each has a SAFETY comment; the public API is
// entirely safe Rust.
#![allow(unsafe_code)]

use std::fs::File;
use std::os::fd::{FromRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use zeroize::Zeroize;

use libretab_core::Error as CoreError;
use libretab_core::session::{PendingPairing, Role, Session, SessionReader, SessionWriter};
use libretab_proto::framing::{Channel, FrameFlags};
use libretab_proto::messages::{
    Capabilities, Codec, Decoder, GoodbyeReason, Hello, InputCapabilities, KeyframeRequest,
    MediaCapabilities, Message, PROTOCOL_VERSION,
};
use libretab_proto::noise::LocalKeypair;

uniffi::setup_scaffolding!();

/// Errors surfaced to Kotlin as exceptions.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum LinkError {
    /// A protocol, handshake or message error.
    #[error("protocol error: {0}")]
    Protocol(String),
    /// The socket failed or was closed mid-operation.
    #[error("i/o error: {0}")]
    Io(String),
    /// The caller passed something invalid, or used an object after it was
    /// consumed.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
}

impl From<CoreError> for LinkError {
    fn from(err: CoreError) -> Self {
        match err {
            CoreError::Io(err) => Self::Io(err.to_string()),
            other => Self::Protocol(other.to_string()),
        }
    }
}

impl From<std::io::Error> for LinkError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

impl From<libretab_proto::Error> for LinkError {
    fn from(err: libretab_proto::Error) -> Self {
        Self::Protocol(err.to_string())
    }
}

/// Protocol version ("major.minor") advertised in the mDNS TXT record.
///
/// Taken from the shared crate so the app cannot drift from the host.
#[uniffi::export]
#[must_use]
pub fn protocol_version() -> String {
    PROTOCOL_VERSION.to_string()
}

/// Small descriptor helpers; the only unsafe code in the crate.
mod fd {
    use super::{File, FromRawFd, LinkError, RawFd};

    /// Turn a descriptor the caller duplicated for us into an owned `File`.
    pub fn into_file(fd: RawFd) -> File {
        // SAFETY: the API contract is that `fd` is a valid duplicate owned by
        // the bindings, so closing it later cannot close the app's socket.
        unsafe { File::from_raw_fd(fd) }
    }

    /// Duplicate a descriptor so reader and writer can be used independently.
    pub fn duplicate(fd: RawFd) -> Result<RawFd, LinkError> {
        // SAFETY: `dup` only reads the descriptor number.
        let duplicated = unsafe { libc::dup(fd) };
        if duplicated < 0 {
            Err(std::io::Error::last_os_error().into())
        } else {
            Ok(duplicated)
        }
    }

    /// Wake a thread blocked in `recv_event`. Best effort: the error is
    /// ignored because closing is a teardown operation.
    pub fn shutdown(fd: RawFd) {
        // SAFETY: shutdown on a socket (even one already closed by the peer)
        // is harmless.
        unsafe { libc::shutdown(fd, libc::SHUT_RDWR) };
    }

    /// Clear a read timeout set by the app for the handshake phase.
    ///
    /// The TCP listener arms `SO_RCVTIMEO` before handing the socket over so a
    /// silent scanner cannot hold the accept thread forever. After the Noise
    /// handshake the session may legitimately be idle for a long time, so the
    /// timeout has to go again. A zero `timeval` means "block forever".
    pub fn clear_read_timeout(fd: RawFd) {
        let timeout = libc::timeval {
            tv_sec: 0,
            tv_usec: 0,
        };
        // SAFETY: `fd` is a live socket descriptor for the duration of the
        // handshake, and `timeout` is a correctly sized `timeval`.
        unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                std::ptr::from_ref(&timeout).cast(),
                std::mem::size_of_val(&timeout) as libc::socklen_t,
            );
        }
    }
}

const IDENTITY_FILE: &str = "identity.key";
const HOST_FILE: &str = "trusted-host.key";

fn read_secret(path: &Path) -> Result<Option<Vec<u8>>, LinkError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

/// Write a key file atomically with owner-only permissions.
fn write_secret(path: &Path, bytes: &[u8]) -> Result<(), LinkError> {
    let tmp = path.with_extension("tmp");
    {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            std::io::Write::write_all(&mut file, bytes)?;
            std::io::Write::flush(&mut file)?;
            file.sync_all()?;
        }
        #[cfg(not(unix))]
        std::fs::write(&tmp, bytes)?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// A display mode the tablet can decode, in the same units as the wire
/// protocol (refresh in millihertz).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct DisplayMode {
    /// Horizontal resolution in pixels.
    pub width: u16,
    /// Vertical resolution in pixels.
    pub height: u16,
    /// Refresh rate in millihertz (60 Hz = 60_000).
    pub refresh_mhz: u32,
}

impl From<DisplayMode> for libretab_proto::messages::DisplayMode {
    fn from(mode: DisplayMode) -> Self {
        Self {
            width: mode.width,
            height: mode.height,
            refresh_mhz: mode.refresh_mhz,
        }
    }
}

impl From<libretab_proto::messages::DisplayMode> for DisplayMode {
    fn from(mode: libretab_proto::messages::DisplayMode) -> Self {
        Self {
            width: mode.width,
            height: mode.height,
            refresh_mhz: mode.refresh_mhz,
        }
    }
}

/// Which side of the connection we are. ADB: the host connects to the app's
/// abstract socket, so the app is the `Responder`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LinkRole {
    /// We opened the connection.
    Initiator,
    /// The peer opened the connection.
    Responder,
}

impl From<LinkRole> for Role {
    fn from(role: LinkRole) -> Self {
        match role {
            LinkRole::Initiator => Role::Initiator,
            LinkRole::Responder => Role::Responder,
        }
    }
}

/// One thing that happened on a session. Video payloads are H.264 access
/// units; everything else is already decoded.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum SessionEvent {
    /// A compressed video access unit for `MediaCodec`.
    Video {
        /// H.264 Annex-B payload.
        data: Vec<u8>,
        /// Presentation timestamp in microseconds.
        pts_us: u64,
        /// True for IDR frames; the decoder needs one after a mode switch.
        keyframe: bool,
    },
    /// Answer to our `Ping`, with the nonce and timestamp we sent.
    Pong {
        /// The nonce we sent.
        nonce: u64,
        /// The `sent_us` we sent, echoed unchanged.
        sent_us: u64,
    },
    /// The host switched the virtual display's mode; reconfigure the decoder.
    SetMode {
        /// The new mode.
        mode: DisplayMode,
    },
    /// The host ended the session.
    Goodbye {
        /// Human-readable reason.
        reason: String,
    },
    /// The peer closed the connection.
    EndOfStream,
}

/// The tablet's identity: its long-term Noise keypair and the `Hello` it
/// advertises. Create one per app install and persist it (the app stores the
/// key file in its private directory).
#[derive(uniffi::Object)]
pub struct TabletIdentity {
    keypair: LocalKeypair,
    hello: Hello,
    trusted_host: Mutex<Option<[u8; 32]>>,
    /// App-private directory for `identity.key` and `trusted-host.key`, if the
    /// identity was loaded from disk.
    data_dir: Option<PathBuf>,
}

#[uniffi::export]
impl TabletIdentity {
    /// Create an identity with a fresh keypair.
    ///
    /// # Errors
    /// Fails if key generation fails or the modes do not validate.
    #[uniffi::constructor]
    pub fn create(
        device_name: String,
        modes: Vec<DisplayMode>,
        low_latency_decode: bool,
        app_version: String,
    ) -> Result<Arc<Self>, LinkError> {
        let modes: Vec<libretab_proto::messages::DisplayMode> =
            modes.into_iter().map(Into::into).collect();
        let (max_width, max_height) = modes.iter().fold((0, 0), |(w, h), mode| {
            (w.max(mode.width), h.max(mode.height))
        });
        let hello = Hello {
            version: PROTOCOL_VERSION,
            device_name,
            capabilities: Capabilities {
                display_modes: modes,
                decoders: vec![Decoder {
                    codec: Codec::H264,
                    profile: None,
                    max_width,
                    max_height,
                    low_latency: low_latency_decode,
                }],
                // Input and media are advertised conservatively until the app
                // implements them (touch first, pen/camera/mic later).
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
                app_version,
            },
        };
        hello.validate().map_err(libretab_proto::Error::from)?;

        Ok(Arc::new(Self {
            keypair: LocalKeypair::generate()?,
            hello,
            trusted_host: Mutex::new(None),
            data_dir: None,
        }))
    }

    /// Load the identity from `data_dir` (the app's private files directory),
    /// creating it on first run.
    ///
    /// The key files are `0600` inside a `0700` directory, which on Android
    /// means "this app only": the private key never leaves the Rust side and
    /// no other app can read it. Android Keystore wrapping is a later
    /// hardening step, not a protocol requirement.
    ///
    /// # Errors
    /// Fails if the directory cannot be created, a key file is malformed, or
    /// the modes do not validate.
    #[uniffi::constructor]
    pub fn load_or_create(
        data_dir: String,
        device_name: String,
        modes: Vec<DisplayMode>,
        low_latency_decode: bool,
        app_version: String,
    ) -> Result<Arc<Self>, LinkError> {
        let dir = PathBuf::from(data_dir);
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }

        let keypair = match read_secret(&dir.join(IDENTITY_FILE))? {
            Some(mut bytes) => {
                if bytes.len() != 64 {
                    return Err(LinkError::Protocol(format!(
                        "{} is corrupt: expected 64 bytes, found {}",
                        IDENTITY_FILE,
                        bytes.len()
                    )));
                }
                let mut private = [0u8; 32];
                let mut public = [0u8; 32];
                private.copy_from_slice(&bytes[..32]);
                public.copy_from_slice(&bytes[32..]);
                bytes.zeroize();
                LocalKeypair::from_parts(private, public)
            }
            None => {
                let keypair = LocalKeypair::generate()?;
                let mut bytes = Vec::with_capacity(64);
                bytes.extend_from_slice(keypair.private_key());
                bytes.extend_from_slice(&keypair.public_key());
                write_secret(&dir.join(IDENTITY_FILE), &bytes)?;
                bytes.zeroize();
                keypair
            }
        };

        let identity = Self::create(device_name, modes, low_latency_decode, app_version)?;
        // Replace the freshly generated keypair with the persisted one. The
        // generated key is dropped (and zeroized) here.
        let identity = Arc::new(TabletIdentity {
            keypair,
            hello: identity.hello.clone(),
            trusted_host: Mutex::new(None),
            data_dir: Some(dir.clone()),
        });

        if let Some(host) = read_secret(&dir.join(HOST_FILE))? {
            let host: [u8; 32] = host.try_into().map_err(|_| {
                LinkError::Protocol(format!("{HOST_FILE} is corrupt: expected 32 bytes"))
            })?;
            identity.set_trusted_host_key(host.to_vec())?;
        }
        Ok(identity)
    }

    /// Forget the paired host, so the next connection pairs again with `XX`.
    ///
    /// # Errors
    /// Fails if the key file cannot be removed.
    pub fn forget_host(&self) -> Result<(), LinkError> {
        *self
            .trusted_host
            .lock()
            .map_err(|_| LinkError::Protocol("identity lock poisoned".to_owned()))? = None;
        if let Some(dir) = &self.data_dir {
            let path = dir.join(HOST_FILE);
            if path.exists() {
                std::fs::remove_file(path)?;
            }
        }
        Ok(())
    }

    /// This tablet's public key. Not secret: the host stores it after pairing.
    #[must_use]
    pub fn public_key(&self) -> Vec<u8> {
        self.keypair.public_key().to_vec()
    }

    /// Short hex fingerprint of this tablet's public key, for display only.
    #[must_use]
    pub fn public_key_fingerprint(&self) -> String {
        hex::encode(&self.keypair.public_key()[..4])
    }

    /// Full lowercase hex public key, for the mDNS `fp` TXT record.
    ///
    /// The host compares it with its trusted-peer list to pick the key for the
    /// reconnect handshake (ADR-0035).
    #[must_use]
    pub fn public_key_hex(&self) -> String {
        hex::encode(self.keypair.public_key())
    }

    /// The host key this tablet trusts, if it has paired before.
    #[must_use]
    pub fn trusted_host_key(&self) -> Option<Vec<u8>> {
        self.trusted_host
            .lock()
            .ok()?
            .as_ref()
            .map(|key| key.to_vec())
    }

    /// Record the host key after a confirmed pairing.
    ///
    /// # Errors
    /// Fails if the key is not 32 bytes.
    pub fn set_trusted_host_key(&self, key: Vec<u8>) -> Result<(), LinkError> {
        let key: [u8; 32] = key
            .try_into()
            .map_err(|_| LinkError::InvalidArgument("a host public key is 32 bytes".to_owned()))?;
        *self
            .trusted_host
            .lock()
            .map_err(|_| LinkError::Protocol("identity lock poisoned".to_owned()))? = Some(key);
        if let Some(dir) = &self.data_dir {
            write_secret(&dir.join(HOST_FILE), &key)?;
        }
        Ok(())
    }

    /// Run a full `Noise XX` pairing handshake over `fd`. Blocks; call it from
    /// a worker thread. The user still has to compare [`PendingPair::code`]
    /// before anything is trusted.
    ///
    /// # Errors
    /// See [`libretab_core::session::pair`].
    pub fn pair(&self, fd: RawFd, role: LinkRole) -> Result<Arc<PendingPair>, LinkError> {
        let stream = fd::into_file(fd);
        let pending = libretab_core::session::pair(
            Box::new(stream),
            role.into(),
            &self.keypair,
            self.hello.clone(),
        )?;
        // The app may have armed a handshake read timeout on a TCP socket; the
        // session must be allowed to idle afterwards.
        fd::clear_read_timeout(fd);
        Ok(Arc::new(PendingPair {
            inner: Mutex::new(Some(pending)),
            fd,
        }))
    }

    /// Reconnect to a previously paired host with `Noise IK`. Requires
    /// [`TabletIdentity::set_trusted_host_key`] to have been called.
    ///
    /// # Errors
    /// Fails with `MissingPeerKey` if no host key is stored, or
    /// `PeerKeyMismatch` if the host presents a different key.
    pub fn reconnect(&self, fd: RawFd, role: LinkRole) -> Result<Arc<TabletSession>, LinkError> {
        let trusted = *self
            .trusted_host
            .lock()
            .map_err(|_| LinkError::Protocol("identity lock poisoned".to_owned()))?;
        let stream = fd::into_file(fd);
        let session = libretab_core::session::reconnect(
            Box::new(stream),
            role.into(),
            &self.keypair,
            trusted.as_ref(),
            self.hello.clone(),
        )?;
        fd::clear_read_timeout(fd);
        TabletSession::new(session, fd)
    }
}

/// A completed `XX` handshake waiting for the user to compare codes.
///
/// Nothing is trusted yet: the host key must only be stored after
/// [`PendingPair::confirm`].
#[derive(uniffi::Object)]
pub struct PendingPair {
    inner: Mutex<Option<PendingPairing>>,
    fd: RawFd,
}

impl PendingPair {
    fn with<T>(&self, f: impl FnOnce(&PendingPairing) -> T) -> Result<T, LinkError> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| LinkError::Protocol("pairing lock poisoned".to_owned()))?;
        let pending = guard.as_ref().ok_or_else(|| {
            LinkError::InvalidArgument("this pairing was already confirmed".to_owned())
        })?;
        Ok(f(pending))
    }
}

#[uniffi::export]
impl PendingPair {
    /// The six-digit code to show next to the host's code.
    ///
    /// # Errors
    /// Fails if the pairing was already confirmed.
    pub fn code(&self) -> Result<String, LinkError> {
        self.with(|pending| pending.sas().as_string())
    }

    /// The host's device name, from its encrypted `Hello`.
    ///
    /// # Errors
    /// Fails if the pairing was already confirmed.
    pub fn peer_name(&self) -> Result<String, LinkError> {
        self.with(|pending| pending.peer_hello().device_name.clone())
    }

    /// The host's static key. Store it only after [`PendingPair::confirm`].
    ///
    /// # Errors
    /// Fails if the pairing was already confirmed.
    pub fn host_key(&self) -> Result<Vec<u8>, LinkError> {
        self.with(|pending| pending.peer_static().to_vec())
    }

    /// The user confirmed the codes match; open the session.
    ///
    /// # Errors
    /// Fails if the pairing was already confirmed.
    pub fn confirm(&self) -> Result<Arc<TabletSession>, LinkError> {
        let pending = self
            .inner
            .lock()
            .map_err(|_| LinkError::Protocol("pairing lock poisoned".to_owned()))?
            .take()
            .ok_or_else(|| {
                LinkError::InvalidArgument("this pairing was already confirmed".to_owned())
            })?;
        TabletSession::new(pending.confirm(), self.fd)
    }
}

/// An authenticated session with the host.
#[derive(uniffi::Object)]
pub struct TabletSession {
    reader: Mutex<SessionReader>,
    writer: Mutex<SessionWriter>,
    fd: RawFd,
}

impl TabletSession {
    fn new(session: Session, fd: RawFd) -> Result<Arc<Self>, LinkError> {
        // Reader and writer get their own descriptor so a blocking read never
        // holds the write side.
        let reader_fd = fd::duplicate(fd)?;
        let reader_stream = fd::into_file(reader_fd);
        let (reader, writer) = session.into_split(Box::new(reader_stream));
        Ok(Arc::new(Self {
            reader: Mutex::new(reader),
            writer: Mutex::new(writer),
            fd,
        }))
    }

    fn reader(&self) -> Result<MutexGuard<'_, SessionReader>, LinkError> {
        self.reader
            .lock()
            .map_err(|_| LinkError::Protocol("session reader lock poisoned".to_owned()))
    }

    fn writer(&self) -> Result<MutexGuard<'_, SessionWriter>, LinkError> {
        self.writer
            .lock()
            .map_err(|_| LinkError::Protocol("session writer lock poisoned".to_owned()))
    }

    fn send(&self, message: &Message) -> Result<(), LinkError> {
        self.writer()?.send_message(message).map_err(Into::into)
    }
}

#[uniffi::export]
impl TabletSession {
    /// The host's device name.
    ///
    /// # Errors
    /// Fails if the session lock is poisoned.
    pub fn peer_name(&self) -> Result<String, LinkError> {
        Ok(self.reader()?.peer_hello().device_name.clone())
    }

    /// Modes the host's virtual display advertises.
    ///
    /// # Errors
    /// Fails if the session lock is poisoned.
    pub fn peer_modes(&self) -> Result<Vec<DisplayMode>, LinkError> {
        Ok(self
            .reader()?
            .peer_hello()
            .capabilities
            .display_modes
            .iter()
            .copied()
            .map(Into::into)
            .collect())
    }

    /// The host's application version, for "please update" messages.
    ///
    /// # Errors
    /// Fails if the session lock is poisoned.
    pub fn peer_app_version(&self) -> Result<String, LinkError> {
        Ok(self.reader()?.peer_hello().capabilities.app_version.clone())
    }

    /// Receive the next event. Blocks on the socket, so call it from the
    /// receive thread. Control messages the app does not need yet are consumed
    /// here and never reach Kotlin.
    ///
    /// # Errors
    /// Fails on a protocol violation or a socket error. A clean peer close
    /// returns [`SessionEvent::EndOfStream`] instead.
    pub fn recv_event(&self) -> Result<SessionEvent, LinkError> {
        loop {
            let frame = match self.reader()?.recv_frame() {
                Ok(frame) => frame,
                Err(CoreError::Closed) => return Ok(SessionEvent::EndOfStream),
                Err(CoreError::Io(err)) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(SessionEvent::EndOfStream);
                }
                Err(err) => return Err(err.into()),
            };

            match frame.channel {
                Channel::Video => {
                    return Ok(SessionEvent::Video {
                        data: frame.payload,
                        pts_us: frame.pts_us,
                        keyframe: frame.flags.contains(FrameFlags::KEYFRAME),
                    });
                }
                Channel::Control => {
                    match Message::decode(&frame.payload)? {
                        Message::Pong(pong) => {
                            return Ok(SessionEvent::Pong {
                                nonce: pong.nonce,
                                sent_us: pong.sent_us,
                            });
                        }
                        Message::SetMode(set_mode) => {
                            return Ok(SessionEvent::SetMode {
                                mode: set_mode.mode.into(),
                            });
                        }
                        Message::Goodbye(goodbye) => {
                            return Ok(SessionEvent::Goodbye {
                                reason: format!("{:?}", goodbye.reason),
                            });
                        }
                        // Ping, KeyframeRequest, Stats and anything added later
                        // are not actionable for the app yet; keep reading.
                        _ => continue,
                    }
                }
                // Camera, audio, input and deck traffic arrives in later
                // milestones; ignore it rather than failing the session.
                _ => continue,
            }
        }
    }

    /// Send a `Ping`; the host answers with [`SessionEvent::Pong`].
    ///
    /// # Errors
    /// See [`libretab_core::SessionWriter::send_message`].
    pub fn send_ping(&self, nonce: u64, sent_us: u64) -> Result<(), LinkError> {
        self.send(&Message::Ping(libretab_proto::messages::Ping {
            nonce,
            sent_us,
        }))
    }

    /// Ask the host for an IDR frame (for example after a decoder reset).
    ///
    /// `last_decoded_frame_id` is the frame the decoder last completed, which
    /// lets the host pick a reference point.
    ///
    /// # Errors
    /// See [`libretab_core::SessionWriter::send_message`].
    pub fn request_keyframe(&self, last_decoded_frame_id: u32) -> Result<(), LinkError> {
        self.send(&Message::KeyframeRequest(KeyframeRequest {
            frame_id: last_decoded_frame_id,
        }))
    }

    /// End the session politely, then close the socket.
    ///
    /// # Errors
    /// See [`libretab_core::SessionWriter::send_message`].
    pub fn send_goodbye(&self) -> Result<(), LinkError> {
        self.send(&Message::Goodbye(libretab_proto::messages::Goodbye {
            reason: GoodbyeReason::UserRequested,
        }))
    }

    /// Shut the socket down so a blocked [`TabletSession::recv_event`]
    /// returns. The descriptors close when the session object is dropped.
    ///
    /// Named `disconnect`, not `close`: UniFFI objects already implement
    /// `AutoCloseable`, and a second `close()` would not compile in Kotlin.
    pub fn disconnect(&self) {
        fd::shutdown(self.fd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::IntoRawFd;
    use std::os::unix::net::UnixStream;

    fn modes() -> Vec<DisplayMode> {
        vec![DisplayMode {
            width: 320,
            height: 240,
            refresh_mhz: 60_000,
        }]
    }

    fn host_hello() -> Hello {
        Hello {
            version: PROTOCOL_VERSION,
            device_name: "Test Host".into(),
            capabilities: Capabilities {
                display_modes: vec![libretab_proto::messages::DisplayMode {
                    width: 320,
                    height: 240,
                    refresh_mhz: 60_000,
                }],
                decoders: vec![],
                input: InputCapabilities {
                    touch_points: 0,
                    pen: None,
                },
                media: MediaCapabilities {
                    camera: false,
                    camera_count: 0,
                    microphone: false,
                    speakers: false,
                },
                app_version: "test".into(),
            },
        }
    }

    /// Run a full pairing and return both ends of the session.
    struct Paired {
        app: Arc<TabletSession>,
        host: Session,
        identity: Arc<TabletIdentity>,
        host_keypair: LocalKeypair,
    }

    fn paired_session() -> Paired {
        let identity = TabletIdentity::create("Test Tab".into(), modes(), true, "0.1.0".into())
            .expect("identity");

        let (app_socket, host_socket) = UnixStream::pair().expect("socketpair");
        let fd = app_socket.into_raw_fd();

        let host_thread = std::thread::spawn(move || {
            let host_keypair = LocalKeypair::generate().expect("host keypair");
            let pending = libretab_core::session::pair(
                Box::new(host_socket),
                Role::Initiator,
                &host_keypair,
                host_hello(),
            )
            .expect("host pair");
            let code = pending.sas().as_string();
            let session = pending.confirm();
            (code, session, host_keypair)
        });

        let pending = identity.pair(fd, LinkRole::Responder).expect("app pair");
        let code = pending.code().expect("code");
        let peer_name = pending.peer_name().expect("peer name");
        let host_key_from_app = pending.host_key().expect("host key");
        let session = pending.confirm().expect("confirm");

        let (host_code, host_session, host_keypair) = host_thread.join().expect("host thread");
        assert_eq!(code, host_code, "both screens must show the same code");
        assert_eq!(peer_name, "Test Host");
        assert_eq!(host_keypair.public_key(), host_key_from_app.as_slice());

        identity
            .set_trusted_host_key(host_key_from_app)
            .expect("trust host");

        Paired {
            app: session,
            host: host_session,
            identity,
            host_keypair,
        }
    }

    #[test]
    fn android_api_pairs_and_exchanges_typed_events() {
        let paired = paired_session();
        let session = &paired.app;
        let mut host_session = paired.host;

        assert_eq!(session.peer_name().expect("peer name"), "Test Host");
        assert_eq!(session.peer_modes().expect("modes").len(), 1);

        host_session
            .send_frame(Channel::Video, FrameFlags::KEYFRAME, 42, &[1, 2, 3, 4])
            .expect("host video");
        match session.recv_event().expect("video event") {
            SessionEvent::Video {
                data,
                pts_us,
                keyframe,
            } => {
                assert_eq!(data, vec![1, 2, 3, 4]);
                assert_eq!(pts_us, 42);
                assert!(keyframe);
            }
            other => panic!("expected video, got {other:?}"),
        }

        host_session
            .send_message(&Message::SetMode(libretab_proto::messages::SetMode {
                mode: libretab_proto::messages::DisplayMode {
                    width: 640,
                    height: 480,
                    refresh_mhz: 60_000,
                },
            }))
            .expect("host set mode");
        match session.recv_event().expect("set mode event") {
            SessionEvent::SetMode { mode } => {
                assert_eq!((mode.width, mode.height), (640, 480));
            }
            other => panic!("expected SetMode, got {other:?}"),
        }

        // The app can send while a receive is outstanding on another thread.
        let receiving = Arc::clone(session);
        let receiver = std::thread::spawn(move || receiving.recv_event());
        session.send_ping(7, 99).expect("send ping");
        match host_session.recv_message().expect("host ping") {
            Message::Ping(ping) => {
                assert_eq!((ping.nonce, ping.sent_us), (7, 99));
            }
            other => panic!("expected ping, got {other:?}"),
        }
        host_session
            .send_message(&Message::Pong(libretab_proto::messages::Pong {
                nonce: 7,
                sent_us: 99,
            }))
            .expect("host pong");
        match receiver.join().expect("receiver").expect("pong") {
            SessionEvent::Pong { nonce, sent_us } => {
                assert_eq!((nonce, sent_us), (7, 99));
            }
            other => panic!("expected pong, got {other:?}"),
        }

        host_session
            .send_message(&Message::Goodbye(libretab_proto::messages::Goodbye {
                reason: GoodbyeReason::UserRequested,
            }))
            .expect("host goodbye");
        assert!(matches!(
            session.recv_event().expect("goodbye"),
            SessionEvent::Goodbye { .. }
        ));

        drop(host_session);
        assert_eq!(
            session.recv_event().expect("end of stream"),
            SessionEvent::EndOfStream
        );
        session.disconnect();
    }

    #[test]
    fn android_api_reconnects_with_the_stored_host_key() {
        let paired = paired_session();
        let tablet_key = paired.identity.public_key();
        let host_keypair = paired.host_keypair;

        let (app_socket, host_socket) = UnixStream::pair().expect("socketpair");
        let fd = app_socket.into_raw_fd();
        let host_thread = std::thread::spawn(move || {
            libretab_core::session::reconnect(
                Box::new(host_socket),
                Role::Initiator,
                &host_keypair,
                Some(&tablet_key.try_into().expect("32-byte key")),
                host_hello(),
            )
            .expect("host reconnect")
        });

        let session = paired
            .identity
            .reconnect(fd, LinkRole::Responder)
            .expect("app reconnect");
        let mut host_session = host_thread.join().expect("host thread");

        host_session
            .send_frame(Channel::Video, FrameFlags::empty(), 7, &[9, 9])
            .expect("host video");
        match session.recv_event().expect("video after reconnect") {
            SessionEvent::Video { data, keyframe, .. } => {
                assert_eq!(data, vec![9, 9]);
                assert!(!keyframe);
            }
            other => panic!("expected video, got {other:?}"),
        }
        session.disconnect();
    }

    #[test]
    fn reconnect_rejects_a_different_host_key() {
        let paired = paired_session();
        // Forget the real host key and trust an attacker instead: the real
        // host must then be rejected.
        paired
            .identity
            .set_trusted_host_key(vec![0xAA; 32])
            .expect("overwrite host key");

        let (app_socket, host_socket) = UnixStream::pair().expect("socketpair");
        let fd = app_socket.into_raw_fd();
        let tablet_key = paired.identity.public_key();
        let host_thread = std::thread::spawn(move || {
            libretab_core::session::reconnect(
                Box::new(host_socket),
                Role::Initiator,
                &paired.host_keypair,
                Some(&tablet_key.try_into().expect("32-byte key")),
                host_hello(),
            )
        });

        let result = paired.identity.reconnect(fd, LinkRole::Responder);
        assert!(result.is_err(), "a changed host key must not be accepted");
        let _ = host_thread.join();
    }

    #[test]
    fn invalid_arguments_are_reported() {
        let identity =
            TabletIdentity::create("Tab".into(), modes(), true, "0.1.0".into()).expect("identity");
        assert!(identity.set_trusted_host_key(vec![0; 8]).is_err());
        assert!(identity.trusted_host_key().is_none());

        let (app_socket, host_socket) = UnixStream::pair().expect("socketpair");
        drop(host_socket);
        let fd = app_socket.into_raw_fd();
        assert!(identity.reconnect(fd, LinkRole::Responder).is_err());
    }

    #[test]
    fn identity_persists_keys_and_the_trusted_host() {
        let dir =
            std::env::temp_dir().join(format!("libretab-android-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.to_string_lossy().into_owned();

        let first = TabletIdentity::load_or_create(
            path.clone(),
            "Tab".into(),
            modes(),
            true,
            "0.1.0".into(),
        )
        .expect("create");
        let public = first.public_key();
        first.set_trusted_host_key(vec![7; 32]).expect("trust host");
        drop(first);

        let second = TabletIdentity::load_or_create(
            path.clone(),
            "Tab".into(),
            modes(),
            true,
            "0.1.0".into(),
        )
        .expect("reload");
        assert_eq!(
            second.public_key(),
            public,
            "the keypair must survive a restart"
        );
        assert_eq!(second.trusted_host_key(), Some(vec![7; 32]));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(dir.join(IDENTITY_FILE))
                .expect("identity file")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "the private key must be owner-only");
        }

        second.forget_host().expect("forget host");
        assert!(second.trusted_host_key().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
