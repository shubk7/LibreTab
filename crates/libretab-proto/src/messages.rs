//! Control-channel messages and handshake payloads.
//!
//! Control messages are [postcard](https://docs.rs/postcard) values carried as
//! the payload of a chunk on [`Channel::Control`](crate::framing::Channel::Control).
//! Postcard is a compact, deterministic, `no_std`-friendly serde format; see
//! ADR-0019 for why it was chosen over protobuf.
//!
//! The decoded value is **untrusted input**: [`Message::decode`] bounds the
//! encoded size and validates every field that later code relies on (display
//! dimensions, list lengths, strings). Keep it that way.

use serde::{Deserialize, Serialize};

use crate::error::{MessageError, Result};
use crate::framing::MAX_CHUNK_PAYLOAD;

/// Major protocol version. Peers must agree exactly.
pub const PROTOCOL_MAJOR: u16 = 0;

/// Minor protocol version. Peers may differ; newer peers only add optional
/// fields and channel payload types.
pub const PROTOCOL_MINOR: u16 = 1;

/// The protocol version implemented by this crate.
pub const PROTOCOL_VERSION: ProtocolVersion = ProtocolVersion {
    major: PROTOCOL_MAJOR,
    minor: PROTOCOL_MINOR,
};

/// Maximum encoded size of a control message (and of the handshake payload).
pub const MAX_CONTROL_MESSAGE: usize = MAX_CHUNK_PAYLOAD;

/// Maximum length of a device or application name in bytes (UTF-8).
pub const MAX_DEVICE_NAME: usize = 64;

/// Maximum number of display modes a tablet may advertise.
pub const MAX_DISPLAY_MODES: usize = 64;

/// Maximum number of decoders a tablet may advertise.
pub const MAX_DECODERS: usize = 16;

/// Maximum length of a codec profile string in bytes.
pub const MAX_PROFILE_NAME: usize = 32;

/// Maximum length of an application version string in bytes.
pub const MAX_APP_VERSION: usize = 32;

/// The largest display dimension (width or height) accepted by the protocol.
pub const MAX_DISPLAY_DIMENSION: u16 = 16_384;

/// A protocol version pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolVersion {
    /// Must match exactly between peers.
    pub major: u16,
    /// Newer peers may send a higher minor version; older peers ignore what
    /// they do not understand.
    pub minor: u16,
}

impl ProtocolVersion {
    /// Whether this implementation can talk to `peer`.
    ///
    /// Only the major version has to match; minor versions are additive.
    #[must_use]
    pub const fn is_compatible_with(&self, peer: Self) -> bool {
        self.major == peer.major
    }
}

impl core::fmt::Display for ProtocolVersion {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// One display mode the tablet supports.
///
/// The refresh rate is in millihertz so that broadcast-derived rates such as
/// 59.94 Hz (59940 mHz) survive the trip exactly. The host turns this list into
/// an EDID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayMode {
    /// Horizontal resolution in pixels.
    pub width: u16,
    /// Vertical resolution in pixels.
    pub height: u16,
    /// Refresh rate in millihertz (60 Hz = 60_000).
    pub refresh_mhz: u32,
}

impl DisplayMode {
    /// Check that the values are plausible for tablet hardware.
    ///
    /// # Errors
    /// Returns [`MessageError::Invalid`] for a zero/oversized dimension or a
    /// refresh rate outside 1 Hz to 1000 Hz.
    pub fn validate(&self) -> std::result::Result<(), MessageError> {
        if self.width == 0
            || self.height == 0
            || self.width > MAX_DISPLAY_DIMENSION
            || self.height > MAX_DISPLAY_DIMENSION
        {
            return Err(MessageError::Invalid(format!(
                "display dimension {}x{} outside 1..={MAX_DISPLAY_DIMENSION}",
                self.width, self.height
            )));
        }
        if !(1_000..=1_000_000).contains(&self.refresh_mhz) {
            return Err(MessageError::Invalid(format!(
                "refresh rate {} mHz outside 1..=1000 Hz",
                self.refresh_mhz
            )));
        }
        Ok(())
    }
}

/// A video codec the tablet can decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Codec {
    /// H.264 / AVC. The only codec required by protocol v0.
    H264,
}

/// One decoder configuration reported by the tablet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decoder {
    /// Codec family.
    pub codec: Codec,
    /// Codec profile name as reported by the platform (for diagnostics only).
    pub profile: Option<String>,
    /// Maximum decodable width in pixels.
    pub max_width: u16,
    /// Maximum decodable height in pixels.
    pub max_height: u16,
    /// Whether the platform reports a low-latency decoding path.
    pub low_latency: bool,
}

impl Decoder {
    fn validate(&self) -> std::result::Result<(), MessageError> {
        if self.max_width == 0
            || self.max_height == 0
            || self.max_width > MAX_DISPLAY_DIMENSION
            || self.max_height > MAX_DISPLAY_DIMENSION
        {
            return Err(MessageError::Invalid(format!(
                "decoder dimension {}x{} outside 1..={MAX_DISPLAY_DIMENSION}",
                self.max_width, self.max_height
            )));
        }
        if let Some(profile) = &self.profile {
            validate_string("codec profile", profile, MAX_PROFILE_NAME)?;
        }
        Ok(())
    }
}

/// Pen capabilities reported by the tablet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PenCapabilities {
    /// Maximum pressure value reported by the digitizer (typically 4096).
    pub pressure_max: u16,
    /// Whether the digitizer reports tilt.
    pub tilt: bool,
    /// Whether the digitizer reports hover distance.
    pub hover: bool,
    /// Number of pen side buttons (0, 1 or 2).
    pub buttons: u8,
}

/// Input capabilities reported by the tablet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputCapabilities {
    /// Maximum simultaneous touch points.
    pub touch_points: u8,
    /// Pen capabilities, if the tablet has a digitizer.
    pub pen: Option<PenCapabilities>,
}

impl InputCapabilities {
    fn validate(&self) -> std::result::Result<(), MessageError> {
        // Android's InputManager generally reports up to 10, but do not hardcode
        // a device limit; just keep a malicious peer from implying huge buffers.
        if self.touch_points > 32 {
            return Err(MessageError::Invalid(format!(
                "touch_points {} exceeds 32",
                self.touch_points
            )));
        }
        if let Some(pen) = self.pen {
            if pen.buttons > 2 {
                return Err(MessageError::Invalid(format!(
                    "pen buttons {} exceeds 2",
                    pen.buttons
                )));
            }
        }
        Ok(())
    }
}

/// Camera, microphone and speaker availability reported by the tablet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaCapabilities {
    /// Whether a camera is available.
    pub camera: bool,
    /// Number of cameras available.
    pub camera_count: u8,
    /// Whether a microphone is available.
    pub microphone: bool,
    /// Whether speakers are available.
    pub speakers: bool,
}

/// Everything the tablet can do, used by the host to build an EDID and choose
/// an encoder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    /// Supported display modes, most preferred first.
    pub display_modes: Vec<DisplayMode>,
    /// Supported decoders.
    pub decoders: Vec<Decoder>,
    /// Touch and pen capabilities.
    pub input: InputCapabilities,
    /// Camera, microphone and speaker availability.
    pub media: MediaCapabilities,
    /// Application version string (for the "update the app" message).
    pub app_version: String,
}

impl Capabilities {
    /// Check list lengths and every nested field.
    ///
    /// # Errors
    /// Returns [`MessageError::Invalid`] if any field is out of range.
    pub fn validate(&self) -> std::result::Result<(), MessageError> {
        if self.display_modes.is_empty() {
            return Err(MessageError::Invalid(
                "tablet advertised no display modes".into(),
            ));
        }
        if self.display_modes.len() > MAX_DISPLAY_MODES {
            return Err(MessageError::Invalid(format!(
                "{} display modes exceeds {MAX_DISPLAY_MODES}",
                self.display_modes.len()
            )));
        }
        for mode in &self.display_modes {
            mode.validate()?;
        }
        if self.decoders.len() > MAX_DECODERS {
            return Err(MessageError::Invalid(format!(
                "{} decoders exceeds {MAX_DECODERS}",
                self.decoders.len()
            )));
        }
        for decoder in &self.decoders {
            decoder.validate()?;
        }
        self.input.validate()?;
        validate_string("app version", &self.app_version, MAX_APP_VERSION)?;
        Ok(())
    }
}

/// The handshake payload, called `Hello` in `docs/PROTOCOL.md`.
///
/// It travels inside the encrypted handshake messages (see
/// [`crate::noise`]), so it is authenticated before any control message is
/// processed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// Protocol version of the sender.
    pub version: ProtocolVersion,
    /// Human-readable device name.
    pub device_name: String,
    /// What the sender can do.
    pub capabilities: Capabilities,
}

impl Hello {
    /// Serialize for the Noise handshake payload.
    ///
    /// # Errors
    /// See [`Message::encode`].
    pub fn encode(&self) -> Result<Vec<u8>> {
        let bytes = postcard::to_allocvec(self)?;
        if bytes.len() > MAX_CONTROL_MESSAGE {
            return Err(MessageError::TooLarge {
                len: bytes.len(),
                max: MAX_CONTROL_MESSAGE,
            }
            .into());
        }
        Ok(bytes)
    }

    /// Deserialize and validate a handshake payload.
    ///
    /// # Errors
    /// See [`Message::decode`].
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_CONTROL_MESSAGE {
            return Err(MessageError::TooLarge {
                len: bytes.len(),
                max: MAX_CONTROL_MESSAGE,
            }
            .into());
        }
        let hello: Self = postcard::from_bytes(bytes)?;
        hello.validate()?;
        Ok(hello)
    }

    /// Validate every field.
    ///
    /// # Errors
    /// Returns [`MessageError::Invalid`] for bad names or capabilities.
    pub fn validate(&self) -> std::result::Result<(), MessageError> {
        validate_string("device name", &self.device_name, MAX_DEVICE_NAME)?;
        self.capabilities.validate()
    }
}

/// Host asks the tablet to start displaying `mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartDisplay {
    /// Mode the host selected.
    pub mode: DisplayMode,
}

/// Either side informs the other of a mode change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetMode {
    /// New mode.
    pub mode: DisplayMode,
}

/// Receiver asks the sender for a new keyframe after losing a reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyframeRequest {
    /// The frame id the receiver last decoded successfully.
    pub frame_id: u32,
}

/// Round-trip time probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ping {
    /// Opaque value echoed in the [`Pong`].
    pub nonce: u64,
    /// Sender's local timestamp; only meaningful to the sender.
    pub sent_us: u64,
}

/// Response to a [`Ping`].
///
/// The ping's `sent_us` is echoed back unchanged so the sender can compute the
/// round-trip time with a single local clock. Clocks are never assumed to be
/// synchronized between host and tablet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pong {
    /// The nonce from the [`Ping`].
    pub nonce: u64,
    /// The `sent_us` from the [`Ping`], unchanged.
    pub sent_us: u64,
}

/// Aggregated pipeline statistics for the dashboard and latency tracing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Stats {
    /// Last measured round-trip time in microseconds.
    pub rtt_us: u32,
    /// Frames handed to the encoder.
    pub frames_sent: u64,
    /// Frames dropped because a newer one arrived.
    pub frames_dropped: u64,
    /// Median encode time in microseconds.
    pub encode_us_p50: u32,
    /// Median decode time in microseconds.
    pub decode_us_p50: u32,
}

/// Why a peer is closing the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum GoodbyeReason {
    /// The user disconnected.
    UserRequested,
    /// The daemon is shutting down.
    ShuttingDown,
    /// The peer hit a protocol error.
    ProtocolError,
    /// The application version cannot talk to this host/tablet.
    VersionMismatch,
}

/// The session is ending.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Goodbye {
    /// Why.
    pub reason: GoodbyeReason,
}

/// A control-channel message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Message {
    /// The peer's capabilities changed (for example, the app was updated).
    Capabilities(Capabilities),
    /// Start the display pipeline with this mode.
    StartDisplay(StartDisplay),
    /// Change the display mode.
    SetMode(SetMode),
    /// Please send a keyframe.
    KeyframeRequest(KeyframeRequest),
    /// Round-trip probe.
    Ping(Ping),
    /// Round-trip response.
    Pong(Pong),
    /// Statistics update.
    Stats(Stats),
    /// Closing the session.
    Goodbye(Goodbye),
}

impl Message {
    /// Serialize for a control-channel chunk.
    ///
    /// # Errors
    /// Returns [`MessageError::TooLarge`] if the encoded message exceeds
    /// [`MAX_CONTROL_MESSAGE`].
    pub fn encode(&self) -> Result<Vec<u8>> {
        let bytes = postcard::to_allocvec(self)?;
        if bytes.len() > MAX_CONTROL_MESSAGE {
            return Err(MessageError::TooLarge {
                len: bytes.len(),
                max: MAX_CONTROL_MESSAGE,
            }
            .into());
        }
        Ok(bytes)
    }

    /// Deserialize and validate a control message.
    ///
    /// The bytes are peer-supplied and therefore untrusted. A message larger
    /// than [`MAX_CONTROL_MESSAGE`], an unknown variant or any invalid field is
    /// rejected.
    ///
    /// # Errors
    /// See [`MessageError`].
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_CONTROL_MESSAGE {
            return Err(MessageError::TooLarge {
                len: bytes.len(),
                max: MAX_CONTROL_MESSAGE,
            }
            .into());
        }
        let message: Self = postcard::from_bytes(bytes)?;
        message.validate()?;
        Ok(message)
    }

    /// Validate the fields of a decoded message.
    ///
    /// # Errors
    /// Returns [`MessageError::Invalid`] if a nested field is out of range.
    pub fn validate(&self) -> std::result::Result<(), MessageError> {
        match self {
            Self::Capabilities(capabilities) => capabilities.validate(),
            Self::StartDisplay(start) => start.mode.validate(),
            Self::SetMode(set) => set.mode.validate(),
            Self::KeyframeRequest(_) | Self::Ping(_) | Self::Pong(_) | Self::Stats(_) => Ok(()),
            Self::Goodbye(_) => Ok(()),
        }
    }

    /// A short name for logs, never including field values.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Capabilities(_) => "capabilities",
            Self::StartDisplay(_) => "start_display",
            Self::SetMode(_) => "set_mode",
            Self::KeyframeRequest(_) => "keyframe_request",
            Self::Ping(_) => "ping",
            Self::Pong(_) => "pong",
            Self::Stats(_) => "stats",
            Self::Goodbye(_) => "goodbye",
        }
    }
}

fn validate_string(
    what: &'static str,
    value: &str,
    max: usize,
) -> std::result::Result<(), MessageError> {
    if value.is_empty() {
        return Err(MessageError::Invalid(format!("{what} is empty")));
    }
    if value.len() > max {
        return Err(MessageError::Invalid(format!(
            "{what} is {} bytes, limit is {max}",
            value.len()
        )));
    }
    if value.chars().any(char::is_control) {
        return Err(MessageError::Invalid(format!(
            "{what} contains control characters"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_capabilities() -> Capabilities {
        Capabilities {
            display_modes: vec![
                DisplayMode {
                    width: 2000,
                    height: 1200,
                    refresh_mhz: 60_000,
                },
                DisplayMode {
                    width: 1920,
                    height: 1200,
                    refresh_mhz: 59_940,
                },
            ],
            decoders: vec![Decoder {
                codec: Codec::H264,
                profile: Some("Baseline".into()),
                max_width: 4096,
                max_height: 4096,
                low_latency: true,
            }],
            input: InputCapabilities {
                touch_points: 10,
                pen: Some(PenCapabilities {
                    pressure_max: 4096,
                    tilt: true,
                    hover: true,
                    buttons: 1,
                }),
            },
            media: MediaCapabilities {
                camera: true,
                camera_count: 2,
                microphone: true,
                speakers: true,
            },
            app_version: "0.1.0".into(),
        }
    }

    fn sample_hello() -> Hello {
        Hello {
            version: PROTOCOL_VERSION,
            device_name: "Galaxy Tab S6 Lite".into(),
            capabilities: sample_capabilities(),
        }
    }

    #[test]
    fn version_compatibility() {
        let current = PROTOCOL_VERSION;
        assert!(current.is_compatible_with(current));
        assert!(current.is_compatible_with(ProtocolVersion {
            major: current.major,
            minor: current.minor + 7
        }));
        assert!(!current.is_compatible_with(ProtocolVersion {
            major: current.major + 1,
            minor: 0
        }));
    }

    #[test]
    fn hello_roundtrip() {
        let hello = sample_hello();
        let bytes = hello.encode().expect("encode");
        assert_eq!(Hello::decode(&bytes).expect("decode"), hello);
    }

    #[test]
    fn messages_roundtrip() {
        let messages = [
            Message::Capabilities(sample_capabilities()),
            Message::StartDisplay(StartDisplay {
                mode: DisplayMode {
                    width: 2000,
                    height: 1200,
                    refresh_mhz: 60_000,
                },
            }),
            Message::SetMode(SetMode {
                mode: DisplayMode {
                    width: 1920,
                    height: 1200,
                    refresh_mhz: 59_940,
                },
            }),
            Message::KeyframeRequest(KeyframeRequest { frame_id: 99 }),
            Message::Ping(Ping {
                nonce: 1,
                sent_us: 123_456,
            }),
            Message::Pong(Pong {
                nonce: 1,
                sent_us: 123_456,
            }),
            Message::Stats(Stats {
                rtt_us: 4_000,
                frames_sent: 10,
                frames_dropped: 1,
                encode_us_p50: 2_500,
                decode_us_p50: 3_500,
            }),
            Message::Goodbye(Goodbye {
                reason: GoodbyeReason::UserRequested,
            }),
        ];

        for message in messages {
            let bytes = message.encode().expect("encode");
            let decoded = Message::decode(&bytes).expect("decode");
            assert_eq!(decoded, message);
        }
    }

    #[test]
    fn rejects_oversized_input() {
        let bytes = vec![0u8; MAX_CONTROL_MESSAGE + 1];
        assert!(matches!(
            Message::decode(&bytes),
            Err(crate::Error::Message(MessageError::TooLarge { .. }))
        ));
    }

    #[test]
    fn rejects_garbage_without_panicking() {
        // Every prefix length of a valid message, then some random-looking bytes.
        let bytes = Message::Ping(Ping {
            nonce: 7,
            sent_us: 9,
        })
        .encode()
        .expect("encode");
        for len in 0..bytes.len() {
            let _ = Message::decode(&bytes[..len]);
        }
        for filler in [0xFF, 0x7F, 0x01, 0xA5] {
            let _ = Message::decode(&[filler; 32]);
        }
    }

    #[test]
    fn rejects_invalid_display_modes() {
        let mut mode = DisplayMode {
            width: 0,
            height: 1200,
            refresh_mhz: 60_000,
        };
        assert!(mode.validate().is_err());

        mode.width = 2000;
        mode.refresh_mhz = 0;
        assert!(mode.validate().is_err());

        mode.refresh_mhz = 1_000_001;
        assert!(mode.validate().is_err());

        mode.refresh_mhz = 60_000;
        assert!(mode.validate().is_ok());
    }

    #[test]
    fn rejects_bad_names_and_versions() {
        let mut hello = sample_hello();
        hello.device_name = String::new();
        assert!(hello.validate().is_err());

        hello.device_name = "x".repeat(MAX_DEVICE_NAME + 1);
        assert!(hello.validate().is_err());

        hello.device_name = "bad\nname".into();
        assert!(hello.validate().is_err());

        hello.device_name = "Galaxy Tab".into();
        hello.capabilities.display_modes.clear();
        assert!(hello.validate().is_err());

        hello.capabilities = sample_capabilities();
        hello.capabilities.app_version = String::new();
        assert!(hello.validate().is_err());
    }

    #[test]
    fn accepts_utf8_device_names() {
        let mut hello = sample_hello();
        hello.device_name = "Galaxy Tab S6 Lite (评测机)".into();
        assert!(hello.validate().is_ok());
        let bytes = hello.encode().expect("encode");
        assert_eq!(Hello::decode(&bytes).expect("decode"), hello);
    }

    #[test]
    fn kind_is_stable_for_logs() {
        assert_eq!(
            Message::Ping(Ping {
                nonce: 0,
                sent_us: 0
            })
            .kind(),
            "ping"
        );
        assert_eq!(
            Message::Goodbye(Goodbye {
                reason: GoodbyeReason::ShuttingDown
            })
            .kind(),
            "goodbye"
        );
    }
}
