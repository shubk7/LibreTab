//! Locating the virtual output in the compositor's logical layout.
//!
//! An absolute pointing device spans the whole logical desktop, not one
//! monitor, so the host has to know where the evdi output sits and scale the
//! tablet's normalized coordinates into that rectangle.
//!
//! The layout comes from `kscreen-doctor --json`, which reports every output's
//! position and logical size. KWin's `org.kde.KWin` `supportInformation` looks
//! like the obvious source, but on KWin 6.8.3 it reports the primary output's
//! rectangle for *every* screen, so a second output maps to the wrong place
//! (B-065). Do not go back to it without re-checking two outputs.
//!
//! The parser is deliberately tolerant: unknown fields are ignored and a
//! warning printed before the JSON document is skipped. Callers fall back to a
//! configured rectangle when the query fails.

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

impl OutputGeometry {
    /// Map normalized tablet coordinates (`0..=65535`) onto the output.
    ///
    /// The result is a logical desktop position in the range
    /// `x..=x+width-1` (and likewise for y), so the pointer never lands on a
    /// neighbouring output at the edges.
    #[must_use]
    pub fn map(&self, nx: u16, ny: u16) -> (i32, i32) {
        let map_axis = |n: u16, origin: i32, size: u32| -> i32 {
            if size == 0 {
                return origin;
            }
            // Round to the nearest pixel instead of truncating every sample,
            // which would bias strokes up and to the left.
            let span = u64::from(size - 1);
            origin + ((u64::from(n) * span + 32_767) / 65_535) as i32
        };
        (
            map_axis(nx, self.x, self.width),
            map_axis(ny, self.y, self.height),
        )
    }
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
    /// The bounding box of every enabled screen.
    #[must_use]
    pub fn bounds(&self) -> Option<OutputGeometry> {
        let mut enabled = self.screens.iter().filter(|screen| screen.enabled);
        let first = enabled.next()?;
        let mut min_x = first.geometry.x;
        let mut min_y = first.geometry.y;
        let mut max_x = first.geometry.x + first.geometry.width as i32;
        let mut max_y = first.geometry.y + first.geometry.height as i32;
        for screen in enabled {
            min_x = min_x.min(screen.geometry.x);
            min_y = min_y.min(screen.geometry.y);
            max_x = max_x.max(screen.geometry.x + screen.geometry.width as i32);
            max_y = max_y.max(screen.geometry.y + screen.geometry.height as i32);
        }
        Some(OutputGeometry {
            x: min_x,
            y: min_y,
            width: (max_x - min_x).max(0) as u32,
            height: (max_y - min_y).max(0) as u32,
        })
    }

    /// An enabled screen by connector name.
    #[must_use]
    pub fn output(&self, name: &str) -> Option<&Screen> {
        self.screens
            .iter()
            .find(|screen| screen.name == name && screen.enabled)
    }

    /// Map normalized tablet coordinates onto the desktop's absolute range.
    ///
    /// uinput absolute axes are declared `0..=65535` and the compositor spans
    /// them over the desktop bounding box, so a tablet point becomes
    /// `(tablet -> output rectangle) -> (output -> bounding box)`.
    ///
    /// Returns `None` when the output is not part of the layout.
    #[must_use]
    pub fn map_absolute(&self, output: &str, nx: u16, ny: u16) -> Option<(u16, u16)> {
        let bounds = self.bounds()?;
        let screen = self.output(output)?;
        let (x, y) = screen.geometry.map(nx, ny);
        Some((
            absolute_axis(x, bounds.x, bounds.width),
            absolute_axis(y, bounds.y, bounds.height),
        ))
    }
}

/// Where the virtual output is and how to reach it.
///
/// Holds the last successfully read layout so a compositor restart or a failed
/// query degrades to the previous geometry (or the configured rectangle)
/// instead of dropping input.
#[derive(Debug, Clone)]
pub struct OutputMapping {
    /// Connector name, normally `DVI-I-1` for evdi.
    pub output: String,
    /// Rectangle to use when the compositor cannot be asked.
    pub fallback: Option<OutputGeometry>,
    /// Last read layout; empty until the first successful query.
    layout: DesktopLayout,
}

impl OutputMapping {
    /// Build a mapping, querying the compositor once.
    #[must_use]
    pub fn new(output: impl Into<String>, fallback: Option<OutputGeometry>) -> Self {
        let mut mapping = Self {
            output: output.into(),
            fallback,
            layout: DesktopLayout {
                screens: Vec::new(),
            },
        };
        // A missing compositor is not fatal: the fallback (or a later refresh)
        // takes over.
        let _ = mapping.refresh();
        mapping
    }

    /// Build a mapping from an already known layout.
    ///
    /// Useful when the caller queried the layout itself, and in tests that must
    /// not depend on a running compositor.
    #[must_use]
    pub fn from_layout(
        output: impl Into<String>,
        fallback: Option<OutputGeometry>,
        layout: DesktopLayout,
    ) -> Self {
        Self {
            output: output.into(),
            fallback,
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

    /// The output's rectangle: from the compositor when known, else the
    /// configured fallback.
    #[must_use]
    pub fn geometry(&self) -> Option<OutputGeometry> {
        self.layout
            .output(&self.output)
            .map(|screen| screen.geometry)
            .or(self.fallback)
    }

    /// Map tablet coordinates onto the `0..=65535` range of an absolute
    /// device that spans the whole desktop.
    ///
    /// # Errors
    /// Fails when neither the compositor layout nor the fallback describes the
    /// output.
    pub fn map(&self, x: u16, y: u16) -> Result<(u16, u16), crate::InputError> {
        if let Some(mapped) = self.layout.map_absolute(&self.output, x, y) {
            return Ok(mapped);
        }
        let Some(fallback) = self.fallback else {
            return Err(crate::InputError::Geometry(format!(
                "output {} is not in the compositor layout and no rectangle is configured",
                self.output
            )));
        };
        // No layout at all: treat the fallback rectangle as the whole desktop.
        let (x, y) = fallback.map(x, y);
        Ok((
            axis_from_pixel(x as u64, fallback.width),
            axis_from_pixel(y as u64, fallback.height),
        ))
    }
}

/// Project a pixel offset inside a `size`-pixel span onto `0..=65535`.
fn axis_from_pixel(offset: u64, size: u32) -> u16 {
    if size <= 1 {
        return 0;
    }
    let span = u64::from(size - 1);
    ((offset.min(span) * 65_535 + span / 2) / span) as u16
}

/// Project a logical desktop coordinate onto the `0..=65535` axis of an
/// absolute device that spans `origin..origin+size`.
fn absolute_axis(value: i32, origin: i32, size: u32) -> u16 {
    if size <= 1 {
        return 0;
    }
    let span = u64::from(size - 1);
    let relative = (value - origin).clamp(0, size as i32 - 1) as u64;
    ((relative * 65_535 + span / 2) / span) as u16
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
    /// guessing, so the configured fallback takes over.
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
    fn maps_corners_inside_the_output() {
        let geometry = OutputGeometry {
            x: 1746,
            y: 0,
            width: 2000,
            height: 1200,
        };
        assert_eq!(geometry.map(0, 0), (1746, 0));
        assert_eq!(geometry.map(65_535, 65_535), (1746 + 1999, 1199));
        // The middle lands in the middle, not at an edge. Pixel rounding may
        // pick either side of the exact half-pixel, hence the tolerance.
        let (x, y) = geometry.map(32_767, 32_767);
        assert!((x - (1746 + 1000)).abs() <= 1, "x was {x}");
        assert!((y - 600).abs() <= 1, "y was {y}");
    }

    #[test]
    fn the_second_output_maps_into_the_desktop_bounding_box() {
        // The layout from the test document: a 1746-wide laptop panel on the
        // left and the 2000-wide virtual output on the right.
        let layout = DesktopLayout {
            screens: parse_kscreen_json(KSCREEN).expect("parse"),
        };
        assert_eq!(
            layout.bounds(),
            Some(OutputGeometry {
                x: 0,
                y: 0,
                width: 1746 + 2000,
                height: 1200
            })
        );
        // The virtual output's left edge sits at 1746/3746 of the desktop, and
        // its right edge at the far end of the range.
        let (left, _) = layout.map_absolute("DVI-I-1", 0, 0).expect("mapped");
        let (right, _) = layout.map_absolute("DVI-I-1", 65_535, 0).expect("mapped");
        assert!(left > 30_000, "left edge was {left}");
        assert_eq!(right, 65_535);
        // The laptop panel must never receive the virtual output's contact.
        let (laptop, _) = layout
            .map_absolute("eDP-1", 65_535, 65_535)
            .expect("mapped");
        assert!(
            laptop < left,
            "laptop {laptop} overlaps the output at {left}"
        );
    }

    #[test]
    fn a_zero_sized_output_maps_to_its_origin() {
        let geometry = OutputGeometry {
            x: -1920,
            y: 100,
            width: 0,
            height: 0,
        };
        assert_eq!(geometry.map(65_535, 65_535), (-1920, 100));
    }

    #[test]
    fn negative_origins_are_supported() {
        let geometry = OutputGeometry {
            x: -1920,
            y: -1080,
            width: 1920,
            height: 1080,
        };
        assert_eq!(geometry.map(0, 0), (-1920, -1080));
        assert_eq!(geometry.map(65_535, 65_535), (-1, -1));
    }
}
