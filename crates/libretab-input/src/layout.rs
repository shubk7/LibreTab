//! Locating the virtual output in the compositor's logical layout.
//!
//! An absolute pointing device spans the whole logical desktop, not one
//! monitor, so the host has to know where the evdi output sits and scale the
//! tablet's normalized coordinates into that rectangle. KWin publishes the
//! layout as text in `org.kde.KWin` `supportInformation`; there is no D-Bus
//! object that returns output geometry (spike S11).
//!
//! The parser below is deliberately tolerant: it ignores lines it does not
//! understand and only needs `Name:` and `Geometry:` per screen. Callers fall
//! back to a configured rectangle when the query fails.

use std::process::Command;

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
    /// No supported query tool could be run.
    #[error("no compositor layout query is available: {0}")]
    Unavailable(String),
    /// The query ran but the output was not in its answer.
    #[error("output {0} is not in the compositor layout")]
    Missing(String),
    /// The query produced text without any screen geometry.
    #[error("could not parse the compositor layout")]
    Parse,
}

/// Read the logical layout from the running compositor.
///
/// # Errors
/// Fails when neither query tool works or the answer has no screens.
pub fn query_screens() -> Result<Vec<Screen>, LayoutError> {
    let mut last_error = String::from("tried gdbus and qdbus6");
    // gdbus ships with glib and is present on nearly every desktop; qdbus6
    // comes with Qt tools and is the native KDE path.
    if let Ok(output) = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.kde.KWin",
            "--object-path",
            "/KWin",
            "--method",
            "org.kde.KWin.supportInformation",
        ])
        .output()
    {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            if let Some(unquoted) = unquote_gvariant(&text) {
                let screens = parse_screens(&unquoted);
                if !screens.is_empty() {
                    return Ok(screens);
                }
            }
            last_error = "gdbus returned no screens".to_owned();
        } else {
            last_error = format!(
                "gdbus failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
    }
    for tool in ["qdbus6", "qdbus"] {
        if let Ok(output) = Command::new(tool)
            .args(["org.kde.KWin", "/KWin", "supportInformation"])
            .output()
        {
            if output.status.success() {
                let screens = parse_screens(&String::from_utf8_lossy(&output.stdout));
                if !screens.is_empty() {
                    return Ok(screens);
                }
                last_error = format!("{tool} returned no screens");
            }
        }
    }
    Err(LayoutError::Unavailable(last_error))
}

/// Find one screen by connector name.
///
/// # Errors
/// See [`query_screens`]; additionally [`LayoutError::Missing`] when the screen
/// is not listed or is disabled.
pub fn find_screen(name: &str) -> Result<Screen, LayoutError> {
    let screens = query_screens()?;
    screens
        .into_iter()
        .find(|screen| screen.name == name && screen.enabled)
        .ok_or_else(|| LayoutError::Missing(name.to_owned()))
}

/// Parse KWin's `supportInformation` text into screens.
///
/// The format is a block per screen:
///
/// ```text
/// Screen 0:
/// ---------
/// Name: DVI-I-1
/// Enabled: 1
/// Geometry: 1745,0,2000x1200
/// Scale: 1.1
/// ```
#[must_use]
pub fn parse_screens(text: &str) -> Vec<Screen> {
    let mut screens = Vec::new();
    let mut name: Option<String> = None;
    let mut enabled = true;
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("Name:") {
            name = Some(value.trim().to_owned());
            enabled = true;
            continue;
        }
        if let Some(value) = line.strip_prefix("Enabled:") {
            enabled = value.trim() != "0";
            continue;
        }
        if let Some(value) = line.strip_prefix("Geometry:") {
            let (Some(screen_name), Some(geometry)) = (name.take(), parse_geometry(value)) else {
                continue;
            };
            screens.push(Screen {
                name: screen_name,
                enabled,
                geometry,
            });
        }
    }
    screens
}

fn parse_geometry(value: &str) -> Option<OutputGeometry> {
    // "x,y,WxH"
    let mut parts = value.trim().split(',');
    let x = parts.next()?.trim().parse().ok()?;
    let y = parts.next()?.trim().parse().ok()?;
    let (width, height) = parts.next()?.trim().split_once('x')?;
    let width = width.trim().parse().ok()?;
    let height = height.trim().parse().ok()?;
    Some(OutputGeometry {
        x,
        y,
        width,
        height,
    })
}

/// Extract the string from a GVariant tuple printed by `gdbus call`.
///
/// `gdbus` prints `('KWin Support Information:\nScreens\n...',)`: one quoted
/// string with backslash escapes inside a tuple. Returns `None` when the text
/// has no quoted payload.
fn unquote_gvariant(text: &str) -> Option<String> {
    let start = text.find('\'')? + 1;
    let mut out = String::with_capacity(text.len());
    let mut chars = text[start..].chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\'' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    // Unterminated string: the tuple was cut off, which gdbus does not do for
    // a successful call, so treat it as unparsable.
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUPPORT: &str = "\
KWin Support Information:
Screens
=======
Number of Screens: 2

Screen 0:
---------
Name: eDP-1
Enabled: 1
Geometry: 0,0,1745x1091
Physical size: 344x215mm
Scale: 1.1
Refresh Rate: 165004

Screen 1:
---------
Name: DVI-I-1
Enabled: 1
Geometry: 1745,0,2000x1200
Physical size: 0x0mm
Scale: 1

Compositing
===========
Compositing is active
";

    #[test]
    fn parses_both_screens() {
        let screens = parse_screens(SUPPORT);
        assert_eq!(screens.len(), 2);
        assert_eq!(screens[0].name, "eDP-1");
        assert_eq!(
            screens[0].geometry,
            OutputGeometry {
                x: 0,
                y: 0,
                width: 1745,
                height: 1091
            }
        );
        assert_eq!(screens[1].name, "DVI-I-1");
        assert_eq!(
            screens[1].geometry,
            OutputGeometry {
                x: 1745,
                y: 0,
                width: 2000,
                height: 1200
            }
        );
    }

    #[test]
    fn disabled_screens_are_marked() {
        let text = "Name: DVI-I-1\nEnabled: 0\nGeometry: 0,0,2000x1200\n";
        let screens = parse_screens(text);
        assert_eq!(screens.len(), 1);
        assert!(!screens[0].enabled);
    }

    #[test]
    fn text_without_geometry_yields_nothing() {
        assert!(parse_screens("Name: DVI-I-1\nEnabled: 1\n").is_empty());
        assert!(parse_screens("").is_empty());
        assert!(parse_screens("Geometry: nonsense\n").is_empty());
    }

    #[test]
    fn maps_corners_inside_the_output() {
        let geometry = OutputGeometry {
            x: 1745,
            y: 0,
            width: 2000,
            height: 1200,
        };
        assert_eq!(geometry.map(0, 0), (1745, 0));
        assert_eq!(geometry.map(65_535, 65_535), (1745 + 1999, 1199));
        // The middle lands in the middle, not at an edge. Pixel rounding may
        // pick either side of the exact half-pixel, hence the tolerance.
        let (x, y) = geometry.map(32_767, 32_767);
        assert!((x - (1745 + 1000)).abs() <= 1, "x was {x}");
        assert!((y - 600).abs() <= 1, "y was {y}");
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

    #[test]
    fn gvariant_output_is_unquoted() {
        let text = "('Screens\\n=======\\nName: DVI-I-1\\nGeometry: 0,0,2000x1200\\n',)\n";
        let unquoted = unquote_gvariant(text).expect("quoted string");
        assert!(unquoted.contains("Name: DVI-I-1"));
        assert!(unquoted.contains('\n'));
        assert_eq!(parse_screens(&unquoted).len(), 1);
        assert!(unquote_gvariant("no string here").is_none());
    }
}
