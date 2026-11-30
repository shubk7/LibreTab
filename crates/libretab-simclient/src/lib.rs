//! A simulated Android tablet.
//!
//! It speaks the real protocol through the real crypto and framing code, but
//! decodes video in software (or, for now, not at all) and has no screen. That
//! makes the full host pipeline testable in CI without Android hardware
//! (docs/TESTING.md, tier 1).
//!
//! The simulated tablet is deliberately not a mock: it must exercise the same
//! code paths the app will, so protocol bugs show up here first. It is never
//! linked into shipped host binaries.

#![forbid(unsafe_code)]

use libretab_core::{PendingPairing, Role, Session};
use libretab_proto::messages::{
    Capabilities, Codec, Decoder, DisplayMode, Hello, InputCapabilities, MediaCapabilities,
    PROTOCOL_VERSION, PenCapabilities,
};
use libretab_proto::noise::LocalKeypair;

/// Errors from the simulated tablet.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The core session layer failed.
    #[error(transparent)]
    Core(#[from] libretab_core::Error),

    /// Key generation failed.
    #[error("key generation failed: {0}")]
    Key(#[from] libretab_proto::Error),
}

/// Result alias for the simulated tablet.
pub type Result<T> = std::result::Result<T, Error>;

/// A simulated tablet with a long-term key and a capability list.
pub struct SimTablet {
    keypair: LocalKeypair,
    hello: Hello,
    paired_with: Option<[u8; 32]>,
}

impl SimTablet {
    /// Create a tablet with the reference device's modes (Galaxy Tab S6 Lite).
    ///
    /// # Errors
    /// Fails if the OS random source is unavailable.
    pub fn new(name: &str) -> Result<Self> {
        Self::with_modes(name, reference_modes())
    }

    /// Create a tablet with an explicit mode list, most preferred first.
    ///
    /// # Errors
    /// Fails if key generation fails or the modes do not validate.
    pub fn with_modes(name: &str, modes: Vec<DisplayMode>) -> Result<Self> {
        let capabilities = Capabilities {
            display_modes: modes,
            decoders: vec![Decoder {
                codec: Codec::H264,
                profile: Some("Baseline".into()),
                max_width: 2000,
                max_height: 1200,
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
            app_version: env!("CARGO_PKG_VERSION").into(),
        };

        let hello = Hello {
            version: PROTOCOL_VERSION,
            device_name: name.into(),
            capabilities,
        };
        hello.validate().map_err(libretab_proto::Error::from)?;

        Ok(Self {
            keypair: LocalKeypair::generate()?,
            hello,
            paired_with: None,
        })
    }

    /// The tablet's long-term key, for the host's pairing store in tests.
    #[must_use]
    pub const fn keypair(&self) -> &LocalKeypair {
        &self.keypair
    }

    /// The tablet's public key.
    #[must_use]
    pub fn public_key(&self) -> [u8; 32] {
        self.keypair.public_key()
    }

    /// The hello payload the tablet sends during a handshake.
    #[must_use]
    pub const fn hello(&self) -> &Hello {
        &self.hello
    }

    /// The host key this tablet has paired with, if any.
    #[must_use]
    pub const fn paired_with(&self) -> Option<&[u8; 32]> {
        self.paired_with.as_ref()
    }

    /// Record the host key after a successful pairing or verified reconnect.
    pub fn trust_host(&mut self, host_static: [u8; 32]) {
        self.paired_with = Some(host_static);
    }

    /// Run the pairing handshake on `stream`.
    ///
    /// The caller still has to confirm the six-digit code with
    /// [`PendingPairing::confirm`], mirroring the Android UI.
    ///
    /// # Errors
    /// See [`libretab_core::session::pair`].
    pub fn pair(&self, stream: libretab_core::BoxedStream, role: Role) -> Result<PendingPairing> {
        Ok(libretab_core::session::pair(
            stream,
            role,
            &self.keypair,
            self.hello.clone(),
        )?)
    }

    /// Reconnect to the host using its stored static key.
    ///
    /// As responder, the host's key is learned during the handshake; the caller
    /// must check it against [`SimTablet::paired_with`].
    ///
    /// # Errors
    /// See [`libretab_core::session::reconnect`].
    pub fn reconnect(
        &self,
        stream: libretab_core::BoxedStream,
        role: Role,
        host_static: Option<&[u8; 32]>,
    ) -> Result<Session> {
        Ok(libretab_core::session::reconnect(
            stream,
            role,
            &self.keypair,
            host_static,
            self.hello.clone(),
        )?)
    }
}

/// The reference tablet's display modes: 2000x1200 at 60 Hz first, then common
/// lower modes that the host can offer in KDE/Windows display settings.
#[must_use]
pub fn reference_modes() -> Vec<DisplayMode> {
    vec![
        DisplayMode {
            width: 2000,
            height: 1200,
            refresh_mhz: 60_000,
        },
        DisplayMode {
            width: 1920,
            height: 1200,
            refresh_mhz: 60_000,
        },
        DisplayMode {
            width: 1600,
            height: 1200,
            refresh_mhz: 60_000,
        },
        DisplayMode {
            width: 1280,
            height: 800,
            refresh_mhz: 60_000,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_tablet_has_valid_capabilities() {
        let tablet = SimTablet::new("test tablet").expect("tablet");
        tablet.hello().validate().expect("valid hello");
        assert_eq!(tablet.hello().device_name, "test tablet");
        assert_eq!(tablet.hello().capabilities.display_modes.len(), 4);
        assert_eq!(tablet.paired_with(), None);
    }

    #[test]
    fn trust_is_recorded() {
        let mut tablet = SimTablet::new("test tablet").expect("tablet");
        let host = [0x11; 32];
        tablet.trust_host(host);
        assert_eq!(tablet.paired_with(), Some(&host));
    }

    #[test]
    fn rejects_invalid_modes() {
        let modes = vec![DisplayMode {
            width: 0,
            height: 0,
            refresh_mhz: 0,
        }];
        assert!(SimTablet::with_modes("bad", modes).is_err());
    }
}
