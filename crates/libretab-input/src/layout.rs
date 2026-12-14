//! Locating the virtual output in the compositor's logical layout.
//!
//! KWin binds each synthetic device to one output (see [`crate::kwin`]), so
//! tablet coordinates already span that output: they are passed through
//! unchanged. The layout is still read, because injecting while the output is
//! missing would send contacts to whichever screen the compositor picked as a
//! fallback (the internal panel for a touchscreen, the active output for a
//! tablet), and the output can appear a moment after a session starts.
//!
//! The layout comes from `kscreen-doctor --json`, which reports every output's
//! position and logical size. KWin's `org.kde.KWin` `supportInformation` looks
//! like the obvious source, but on KWin 6.8.3 it reports the primary output's
//! rectangle for *every* screen (B-065). Do not go back to it without
//! re-checking two outputs.
//!
//! The parser is deliberately tolerant: unknown fields are ignored and a
//! warning printed before the JSON document is skipped.

use std::process::Command;

use serde::Deserialize;
use thiserror::Error;

/// The evdi connector's name in the compositor.
///
/// evdi registers a `DRM_MODE_CONNECTOR_DVII` connector, so the kernel names it
/// `DVI-I-1` (the second evdi device would be `DVI-I-2`). Settings can override
/// this for unusual setups.
pub const EVDI_OUTPUT_NAME: &str = "DVI-I-1";

/// Where an output sits in the logical desktop, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputGeometry {
    /// Left edge in the logical layout.
    pub x: i32,
    /// Top edge in the logical layout.
    pub y: i32,
    /// Width in logical pixels.
    pub width: u32,
    /// Height in logical pixels.
    pub height: u32,
}

/// One screen from the compositor's layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    /// Connector name, for example `DVI-I-1`.
    pub name: String,
    /// Whether the output is enabled in the layout.
    pub enabled: bool,
    /// Position and size in logical pixels (already scale-adjusted).
    pub geometry: OutputGeometry,
}

/// The enabled screens and their positions in the logical desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopLayout {
    /// Screens in the order the compositor listed them.
    pub screens: Vec<Screen>,
}

impl DesktopLayout {
    /// An enabled screen by connector name.
    #[must_use]
    pub fn output(&self, name: &str) -> Option<&Screen> {
        self.screens
            .iter()
            .find(|screen| screen.name == name && screen.enabled)
    }
}

/// The output our devices are assigned to, and whether the compositor has it.
///
/// Holds the last successfully read layout so a compositor restart or a failed
/// query keeps the previous answer instead of dropping input.
#[derive(Debug, Clone)]
pub struct OutputMapping {
    /// Connector name, normally `DVI-I-1` for evdi.
    pub output: String,
    /// Last read layout; empty until the first successful query.
    layout: DesktopLayout,
}

impl OutputMapping {
    /// Build a mapping, querying the compositor once.
    #[must_use]
    pub fn new(output: impl Into<String>) -> Self {
        let mut mapping = Self {
            output: output.into(),
            layout: DesktopLayout {
                screens: Vec::new(),
            },
        };
        // A missing compositor is not fatal: a later refresh takes over.
        let _ = mapping.refresh();
        mapping
    }

    /// Build a mapping from an already known layout.
    ///
    /// Useful when the caller queried the layout itself, and in tests that must
    /// not depend on a running compositor.
    #[must_use]
    pub fn from_layout(output: impl Into<String>, layout: DesktopLayout) -> Self {
        Self {
            output: output.into(),
            layout,
        }
    }

    /// Re-read the layout. A failed query keeps the previous one.
    ///
    /// Starting `kscreen-doctor` costs about 25 ms on the dev machine. That is
    /// fine at the 30 s refresh (and the 2 s retry after a failed map), and it
    /// runs on the session reader thread, which never sits on the video path.
    ///
    /// # Errors
    /// Returns the query error; the mapping stays usable.
    pub fn refresh(&mut self) -> Result<(), LayoutError> {
        let screens = query_screens()?;
        self.layout = DesktopLayout { screens };
        Ok(())
    }

    /// Whether a compositor layout has ever been read.
    #[must_use]
    pub fn has_layout(&self) -> bool {
        !self.layout.screens.is_empty()
    }

    /// The output's rectangle when the compositor reports it as enabled.
    ///
    /// Only used for logging: the devices are assigned to the output (see
    /// [`crate::kwin`]), so coordinates need no geometry.
    #[must_use]
    pub fn geometry(&self) -> Option<OutputGeometry> {
        self.layout
            .output(&self.output)
            .map(|screen| screen.geometry)
    }

    /// Whether the output is currently part of the compositor's layout.
    #[must_use]
    pub fn is_available(&self) -> bool {
        self.layout.output(&self.output).is_some()
    }

    /// Pass tablet coordinates through to the device.
    ///
    /// The devices are assigned to the output, so the compositor already spreads
    /// their `0..=65535` axes over that output: remapping them here would scale
    /// them twice. Coordinates are only gated on the output being in the layout,
    /// because a contact injected while it is missing lands on another screen.
    ///
    /// # Errors
    /// Fails while the compositor does not report the output as enabled.
    pub fn map(&self, x: u16, y: u16) -> Result<(u16, u16), crate::InputError> {
        if self.is_available() {
            Ok((x, y))
        } else {
            Err(crate::InputError::Geometry(format!(
                "output {} is not in the compositor layout",
                self.output
            )))
        }
    }
}

/// Why the layout could not be read.
#[derive(Debug, Error)]
pub enum LayoutError {
    /// `kscreen-doctor` could not be run.
    #[error("no compositor layout query is available: {0}")]
    Unavailable(String),
    /// The query produced text without any screen geometry.
    #[error("could not parse the compositor layout")]
    Parse,
}

/// Read the logical layout from the running compositor.
///
/// # Errors
/// Fails when `kscreen-doctor` is missing or cannot describe any output.
pub fn query_screens() -> Result<Vec<Screen>, LayoutError> {
    let output = Command::new("kscreen-doctor")
        .arg("--json")
        .output()
        .map_err(|err| LayoutError::Unavailable(format!("could not run kscreen-doctor: {err}")))?;
    if !output.status.success() {
        return Err(LayoutError::Unavailable(format!(
            "kscreen-doctor failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let screens = parse_kscreen_json(&String::from_utf8_lossy(&output.stdout))?;
    if screens.is_empty() {
        return Err(LayoutError::Unavailable(
            "kscreen-doctor listed no outputs".to_owned(),
        ));
    }
    Ok(screens)
}

/// One output as `kscreen-doctor --json` reports it.
///
/// Only the fields the mapping needs are modelled; everything else is ignored,
/// so a kscreen update that adds fields does not break input.
#[derive(Debug, Deserialize)]
struct KscreenDocument {
    outputs: Vec<KscreenOutput>,
}

#[derive(Debug, Deserialize)]
struct KscreenOutput {
    name: String,
    /// Missing in an unexpected schema; treat it as disabled rather than
    /// guessing, so injection stays blocked until the output is reported.
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    pos: KscreenPoint,
    #[serde(default)]
    size: KscreenSize,
}

#[derive(Debug, Default, Deserialize)]
struct KscreenPoint {
    #[serde(default)]
    x: i32,
    #[serde(default)]
    y: i32,
}

#[derive(Debug, Default, Deserialize)]
struct KscreenSize {
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
}

/// Parse `kscreen-doctor --json` into screens.
///
/// The document is one object with an `outputs` array; each output carries
/// `name`, `enabled`, `pos {x, y}` and `size {width, height}` in logical
/// pixels, so the scale factor needs no extra arithmetic here.
///
/// # Errors
/// Fails when the text contains no JSON object or the object does not match
/// the schema above.
pub fn parse_kscreen_json(text: &str) -> Result<Vec<Screen>, LayoutError> {
    // kscreen-doctor may print a warning before the document, so start at the
    // first '{' instead of requiring the whole stdout to be JSON.
    let start = text.find('{').ok_or(LayoutError::Parse)?;
    let document: KscreenDocument =
        serde_json::from_str(&text[start..]).map_err(|_| LayoutError::Parse)?;
    Ok(document
        .outputs
        .into_iter()
        .map(|output| Screen {
            name: output.name,
            enabled: output.enabled,
            geometry: OutputGeometry {
                x: output.pos.x,
                y: output.pos.y,
                width: output.size.width,
                height: output.size.height,
            },
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed from a real `kscreen-doctor --json` on KDE Plasma 6.8 with an
    /// evdi output enabled next to the laptop panel.
    const KSCREEN: &str = r#"{
    "outputs": [
        {
            "brightness": 1,
            "clones": [],
            "connected": true,
            "currentModeId": "1",
            "enabled": true,
            "id": 1,
            "name": "DVI-I-1",
            "pos": { "x": 1746, "y": 0 },
            "priority": 2,
            "scale": 1,
            "size": { "height": 1200, "width": 2000 }
        },
        {
            "brightness": 1,
            "clones": [],
            "connected": true,
            "currentModeId": "2",
            "enabled": true,
            "id": 2,
            "name": "eDP-1",
            "pos": { "x": 0, "y": 0 },
            "priority": 1,
            "scale": 1.1,
            "size": { "height": 1091, "width": 1746 }
        }
    ]
}"#;

    #[test]
    fn parses_every_output_with_its_position() {
        let screens = parse_kscreen_json(KSCREEN).expect("parse");
        assert_eq!(screens.len(), 2);
        assert_eq!(screens[0].name, "DVI-I-1");
        assert!(screens[0].enabled);
        assert_eq!(
            screens[0].geometry,
            OutputGeometry {
                x: 1746,
                y: 0,
                width: 2000,
                height: 1200
            }
        );
        assert_eq!(screens[1].name, "eDP-1");
        assert_eq!(
            screens[1].geometry,
            OutputGeometry {
                x: 0,
                y: 0,
                width: 1746,
                height: 1091
            }
        );
    }

    #[test]
    fn a_warning_before_the_document_is_skipped() {
        let text = format!("Warning: something\n{KSCREEN}");
        assert_eq!(parse_kscreen_json(&text).expect("parse").len(), 2);
    }

    #[test]
    fn a_disabled_output_is_marked_and_not_used() {
        let text = r#"{"outputs": [{"name": "DVI-I-1", "enabled": false,
            "pos": {"x": 0, "y": 0}, "size": {"width": 2000, "height": 1200}}]}"#;
        let screens = parse_kscreen_json(text).expect("parse");
        assert_eq!(screens.len(), 1);
        assert!(!screens[0].enabled);
        assert!(DesktopLayout { screens }.output("DVI-I-1").is_none());
    }

    #[test]
    fn an_unknown_schema_is_an_error_not_a_guess() {
        assert!(matches!(parse_kscreen_json(""), Err(LayoutError::Parse)));
        assert!(matches!(
            parse_kscreen_json("no json here"),
            Err(LayoutError::Parse)
        ));
        assert!(matches!(
            parse_kscreen_json("{\"outputs\": \"nope\"}"),
            Err(LayoutError::Parse)
        ));
        // Fields a newer kscreen adds are ignored.
        let extra = r#"{"outputs": [{"name": "DVI-I-1", "enabled": true,
            "pos": {"x": 1, "y": 2}, "size": {"width": 3, "height": 4},
            "hdr": {"enabled": false}}]}"#;
        assert_eq!(parse_kscreen_json(extra).expect("parse").len(), 1);
    }

    #[test]
    fn coordinates_pass_through_when_the_output_is_enabled() {
        let mapping = OutputMapping::from_layout(
            "DVI-I-1",
            DesktopLayout {
                screens: parse_kscreen_json(KSCREEN).expect("parse"),
            },
        );
        assert!(mapping.is_available());
        // The device is assigned to the output, so the compositor does the
        // scaling: the sink must not scale a second time.
        assert_eq!(mapping.map(0, 0).expect("mapped"), (0, 0));
        assert_eq!(
            mapping.map(32_767, 32_767).expect("mapped"),
            (32_767, 32_767)
        );
        assert_eq!(
            mapping.map(65_535, 65_535).expect("mapped"),
            (65_535, 65_535)
        );
        assert_eq!(
            mapping.geometry(),
            Some(OutputGeometry {
                x: 1746,
                y: 0,
                width: 2000,
                height: 1200
            })
        );
    }

    #[test]
    fn contacts_are_dropped_while_the_output_is_missing() {
        // Enabled minus the virtual output: exactly what happens between the
        // daemon restart and `kscreen-doctor` enabling it again.
        let mapping = OutputMapping::from_layout(
            "DVI-I-1",
            DesktopLayout {
                screens: parse_kscreen_json(KSCREEN).expect("parse"),
            },
        );
        let disabled = OutputMapping::from_layout(
            "DVI-I-1",
            DesktopLayout {
                screens: parse_kscreen_json(
                    r#"{"outputs": [{"name": "DVI-I-1", "enabled": false,
                        "pos": {"x": 1746, "y": 0},
                        "size": {"width": 2000, "height": 1200}}]}"#,
                )
                .expect("parse"),
            },
        );
        assert!(mapping.is_available());
        assert!(!disabled.is_available());
        assert!(matches!(
            disabled.map(32_767, 32_767),
            Err(crate::InputError::Geometry(_))
        ));
    }

    #[test]
    fn an_unknown_output_blocks_injection() {
        let mapping = OutputMapping::from_layout(
            "DVI-I-2",
            DesktopLayout {
                screens: parse_kscreen_json(KSCREEN).expect("parse"),
            },
        );
        assert!(!mapping.is_available());
        assert!(mapping.geometry().is_none());
        assert!(mapping.map(0, 0).is_err());
    }
}
