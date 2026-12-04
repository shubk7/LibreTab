//! User-editable daemon settings, persisted as TOML next to the trust store.
//!
//! The daemon owns the file (ADR-0025): clients read the current values from
//! [`crate::DaemonStatus`] and replace them with
//! [`crate::IpcRequest::SetSettings`], and the dashboard, the CLI and a text
//! editor all edit the same file. Settings are validated on the way in and on
//! the way out so a hand-edited file can never reach the encoder with an
//! out-of-range value.
//!
//! Settings describe how the *next* session is set up; changing them while a
//! session is running does not reconfigure its encoder mid-stream.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::pipeline::{DEFAULT_BITRATE_BPS, DEFAULT_KEYFRAME_SECONDS};

/// File name inside the daemon data directory.
pub const SETTINGS_FILE: &str = "config.toml";

/// Lowest target bitrate accepted, in megabits per second.
pub const MIN_BITRATE_MBPS: u32 = 1;

/// Highest target bitrate accepted, in megabits per second.
///
/// USB and Wi-Fi links rarely sustain more, and the virtual display is
/// capped at the tablet's panel size, so a higher cap would only invite
/// settings that cannot stream in real time.
pub const MAX_BITRATE_MBPS: u32 = 100;

/// Shortest accepted keyframe interval, in seconds.
pub const MIN_KEYFRAME_SECONDS: u32 = 1;

/// Longest accepted keyframe interval, in seconds.
///
/// A missing IDR does not break decoding, only recovery after loss, so this
/// leaves room for low-bandwidth links without becoming effectively infinite.
pub const MAX_KEYFRAME_SECONDS: u32 = 30;

/// Streaming settings the user can change at runtime.
///
/// Defaults match [`PipelineConfig::default`](crate::PipelineConfig::default),
/// so a host without a settings file behaves exactly as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Target H.264 bitrate in megabits per second.
    pub bitrate_mbps: u32,
    /// Seconds between periodic IDR (key) frames.
    pub keyframe_seconds: u32,
    /// Repeat the last frame at the stream rate while the screen is static
    /// (ADR-0028). This makes the tablet receive a continuous signal like a
    /// real monitor, at the cost of keeping the encoder and decoder busy.
    pub duplicate_idle_frames: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            // The pipeline default is expressed in bits per second; the
            // settings file deliberately uses whole megabits so the value is
            // readable and typo-resistant when edited by hand.
            bitrate_mbps: DEFAULT_BITRATE_BPS / 1_000_000,
            keyframe_seconds: DEFAULT_KEYFRAME_SECONDS,
            duplicate_idle_frames: true,
        }
    }
}

impl Settings {
    /// Check that the numeric values are inside the accepted ranges.
    ///
    /// # Errors
    /// Returns [`SettingsError::Bitrate`] or [`SettingsError::Keyframe`] for an
    /// out-of-range value.
    pub fn validate(self) -> Result<Self, SettingsError> {
        if !(MIN_BITRATE_MBPS..=MAX_BITRATE_MBPS).contains(&self.bitrate_mbps) {
            return Err(SettingsError::Bitrate(self.bitrate_mbps));
        }
        if !(MIN_KEYFRAME_SECONDS..=MAX_KEYFRAME_SECONDS).contains(&self.keyframe_seconds) {
            return Err(SettingsError::Keyframe(self.keyframe_seconds));
        }
        Ok(self)
    }

    /// Read `config.toml` from `data_dir`, falling back to the defaults.
    ///
    /// A missing file is normal (nothing has been customised yet). A file that
    /// does not parse or validate is an error: silently ignoring it would make
    /// the daemon run with values the user did not ask for.
    ///
    /// # Errors
    /// Returns [`SettingsError`] if the file exists but cannot be read, parsed
    /// or validated.
    pub fn load(data_dir: &Path) -> Result<Self, SettingsError> {
        let path = data_dir.join(SETTINGS_FILE);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => {
                return Err(SettingsError::Read {
                    path: path.clone(),
                    source: err,
                });
            }
        };
        let settings: Self = toml::from_str(&text).map_err(|source| SettingsError::Parse {
            path: path.clone(),
            source,
        })?;
        settings.validate()
    }

    /// Write the settings to `data_dir/config.toml`.
    ///
    /// The file is written to a temporary sibling and renamed, so a crash or a
    /// full disk cannot leave a half-written config that blocks the next
    /// daemon start.
    ///
    /// # Errors
    /// Returns [`SettingsError`] if the values are invalid or the file cannot
    /// be written.
    pub fn save(self, data_dir: &Path) -> Result<(), SettingsError> {
        self.validate()?;
        let path = data_dir.join(SETTINGS_FILE);
        let temporary = data_dir.join(format!("{SETTINGS_FILE}.tmp"));
        let text = toml::to_string_pretty(&self).map_err(SettingsError::Encode)?;

        fs::create_dir_all(data_dir).map_err(|source| SettingsError::Write {
            path: path.clone(),
            source,
        })?;
        let write = || -> std::io::Result<()> {
            let mut file = fs::File::create(&temporary)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            fs::rename(&temporary, &path)
        };
        write().map_err(|source| {
            // Best effort: a stale temporary file must not survive a failed
            // save, or the next attempt would only overwrite it anyway.
            let _ = fs::remove_file(&temporary);
            SettingsError::Write {
                path: path.clone(),
                source,
            }
        })
    }

    /// Bitrate in the pipeline's bits-per-second unit.
    #[must_use]
    pub fn bitrate_bps(self) -> u32 {
        self.bitrate_mbps.saturating_mul(1_000_000)
    }
}

/// Errors from reading, validating or writing [`Settings`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SettingsError {
    /// The settings file could not be read.
    #[error("cannot read settings file {path}: {source}")]
    Read {
        /// File that failed.
        path: PathBuf,
        /// Underlying I/O error.
        source: std::io::Error,
    },

    /// The settings file is not valid TOML or has the wrong shape.
    #[error("invalid settings in {path}: {source}")]
    Parse {
        /// File that failed.
        path: PathBuf,
        /// TOML parser error, including the line and column.
        source: toml::de::Error,
    },

    /// The settings could not be encoded as TOML.
    #[error("could not encode settings: {0}")]
    Encode(#[from] toml::ser::Error),

    /// The target bitrate is outside the accepted range.
    #[error("bitrate {0} Mbit/s is outside {MIN_BITRATE_MBPS}..={MAX_BITRATE_MBPS} Mbit/s")]
    Bitrate(u32),

    /// The keyframe interval is outside the accepted range.
    #[error("keyframe interval {0} s is outside {MIN_KEYFRAME_SECONDS}..={MAX_KEYFRAME_SECONDS} s")]
    Keyframe(u32),

    /// The settings file could not be written.
    #[error("cannot write settings file {path}: {source}")]
    Write {
        /// File that failed.
        path: PathBuf,
        /// Underlying I/O error.
        source: std::io::Error,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let dir = std::env::temp_dir().join(format!("libretab-settings-{name}-{nanos}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn missing_file_means_defaults() {
        let dir = temp_dir("missing");
        assert_eq!(Settings::load(&dir).expect("load"), Settings::default());
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = temp_dir("round-trip");
        let settings = Settings {
            bitrate_mbps: 25,
            keyframe_seconds: 3,
            duplicate_idle_frames: false,
        };
        settings.save(&dir).expect("save");

        let text = fs::read_to_string(dir.join(SETTINGS_FILE)).expect("read");
        assert!(text.contains("bitrate_mbps = 25"), "{text}");
        assert!(text.contains("keyframe_seconds = 3"), "{text}");
        assert!(text.contains("duplicate_idle_frames = false"), "{text}");
        assert_eq!(Settings::load(&dir).expect("load"), settings);
        assert!(
            !dir.join(format!("{SETTINGS_FILE}.tmp")).exists(),
            "the temporary file must be renamed, not left behind"
        );
    }

    #[test]
    fn partial_file_keeps_defaults_for_missing_fields() {
        let dir = temp_dir("partial");
        fs::write(dir.join(SETTINGS_FILE), "bitrate_mbps = 30\n").expect("write");
        assert_eq!(
            Settings::load(&dir).expect("load"),
            Settings {
                bitrate_mbps: 30,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn unknown_fields_are_errors_not_silently_ignored() {
        let dir = temp_dir("unknown");
        fs::write(
            dir.join(SETTINGS_FILE),
            "bitrate_mbps = 20\nbitrate_mbs = 30\n",
        )
        .expect("write");
        let err = Settings::load(&dir).expect_err("typo must fail");
        assert!(matches!(err, SettingsError::Parse { .. }), "{err}");
        assert!(err.to_string().contains("invalid settings"));
    }

    #[test]
    fn out_of_range_values_are_rejected_on_load_and_save() {
        let dir = temp_dir("range");
        for (text, needle) in [
            ("bitrate_mbps = 0\n", "bitrate 0 Mbit/s"),
            ("bitrate_mbps = 101\n", "bitrate 101 Mbit/s"),
            ("keyframe_seconds = 0\n", "keyframe interval 0 s"),
            ("keyframe_seconds = 31\n", "keyframe interval 31 s"),
        ] {
            fs::write(dir.join(SETTINGS_FILE), text).expect("write");
            let err = Settings::load(&dir).expect_err("out of range must fail");
            assert!(err.to_string().contains(needle), "{err}");
        }

        let invalid = Settings {
            bitrate_mbps: 500,
            keyframe_seconds: 2,
            ..Settings::default()
        };
        let fresh = temp_dir("range-save");
        assert!(invalid.save(&fresh).is_err());
        assert!(
            !fresh.join(SETTINGS_FILE).exists(),
            "an invalid save must not create the file"
        );
    }

    #[test]
    fn bitrate_mbps_maps_to_the_pipeline_unit() {
        let settings = Settings {
            bitrate_mbps: 12,
            keyframe_seconds: 2,
            ..Settings::default()
        };
        assert_eq!(settings.bitrate_bps(), 12_000_000);
    }
}
