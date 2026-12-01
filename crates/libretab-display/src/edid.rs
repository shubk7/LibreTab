//! Pure-Rust EDID 1.4 builder from a tablet's advertised [`DisplayMode`] list.
//!
//! Both Linux (`evdi`) and Windows (`IddCx`) publish the tablet's modes to the
//! host OS via an EDID blob. Because tablet aspect ratios such as `2000x1200`
//! (5:3) cannot be represented in EDID Standard Timings, the preferred mode and
//! up to two additional modes are encoded as Detailed Timing Descriptors (DTDs)
//! in the base 128-byte block. Remaining modes go into EDID Standard Timings
//! when they match a standard aspect ratio (`16:10`, `16:9`, `4:3`, `5:4`) and
//! integer 60..=123 Hz refresh rate, or into a DisplayID 1.3 Type I timing
//! extension block (`0x70`) otherwise.

use libretab_proto::messages::DisplayMode;

use crate::error::DisplayError;

/// Maximum resolution component representable in a 12-bit EDID DTD field.
const MAX_EDID_DIMENSION: u16 = 4095;

/// Standard sRGB chromaticity coordinates (CIE 1931 10-bit fixed point).
const SRGB_CHROMATICITY: [u8; 10] = [0xEE, 0x91, 0xA3, 0x54, 0x4C, 0x99, 0x26, 0x0F, 0x50, 0x54];

/// Maximum number of DTDs in the base block alongside the monitor name descriptor.
const BASE_DTD_SLOTS: usize = 3;

/// Maximum number of 2-byte Standard Timing entries in the base block.
const STANDARD_TIMING_SLOTS: usize = 8;

/// Maximum number of 20-byte DisplayID Type I timings per extension block:
/// 128 - 5 (DisplayID header) - 3 (Type I block header) - 2 (DisplayID + EDID checksums) = 118 -> 5 * 20 = 100.
const TYPE1_TIMINGS_PER_DISPLAYID_BLOCK: usize = 5;

/// Build an EDID 1.4 binary (base block plus DisplayID extension if needed).
///
/// `monitor_name` is sanitized to printable ASCII (up to 13 characters; falls
/// back to `"LibreTab"` if empty after sanitization). `preferred` must be an
/// element of `modes` and is placed in the primary DTD slot so compositors and
/// Windows select it by default. Duplicate modes are deduplicated while
/// preserving order.
///
/// # Errors
/// Returns [`DisplayError::InvalidModeList`] if `modes` is empty or does not
/// contain `preferred`, [`DisplayError::InvalidMode`] if a mode fails protocol
/// validation, or [`DisplayError::Edid`] if a mode exceeds EDID 1.4 timing limits.
pub fn build_edid(
    monitor_name: &str,
    modes: &[DisplayMode],
    preferred: DisplayMode,
) -> Result<Vec<u8>, DisplayError> {
    let ordered = validate_and_order_modes(modes, preferred)?;

    let mut base_dtds = Vec::with_capacity(BASE_DTD_SLOTS);
    let mut standard_timings = Vec::with_capacity(STANDARD_TIMING_SLOTS);
    let mut displayid_timings = Vec::new();

    for (idx, &mode) in ordered.iter().enumerate() {
        if idx < BASE_DTD_SLOTS {
            base_dtds.push(encode_dtd(mode)?);
        } else if standard_timings.len() < STANDARD_TIMING_SLOTS
            && let Some(st) = encode_standard_timing(mode)
        {
            standard_timings.push(st);
        } else {
            displayid_timings.push(encode_displayid_type1(mode)?);
        }
    }

    let ext_blocks = displayid_timings
        .chunks(TYPE1_TIMINGS_PER_DISPLAYID_BLOCK)
        .map(|chunk| build_displayid_block(preferred, chunk))
        .collect::<Vec<_>>();

    if ext_blocks.len() > 1 {
        // EDID 1.4 allows more than 1 extension only with an EDID Block Map at
        // block 1; keep a single DisplayID block (covers 3 + 8 + 5 = 16 modes)
        // until more is needed.
        return Err(DisplayError::Edid {
            width: preferred.width,
            height: preferred.height,
            refresh_mhz: preferred.refresh_mhz,
            reason: "too many non-standard modes for a single DisplayID extension block",
        });
    }

    let ext_count = ext_blocks.len() as u8;
    let mut edid = Vec::with_capacity(128 * (1 + ext_blocks.len()));
    edid.extend_from_slice(&build_base_block(
        monitor_name,
        &base_dtds,
        &standard_timings,
        ext_count,
    ));
    for block in ext_blocks {
        edid.extend_from_slice(&block);
    }
    Ok(edid)
}

/// Validate `modes` and `preferred`, returning unique modes with `preferred` first.
pub(crate) fn validate_and_order_modes(
    modes: &[DisplayMode],
    preferred: DisplayMode,
) -> Result<Vec<DisplayMode>, DisplayError> {
    if modes.is_empty() {
        return Err(DisplayError::InvalidModeList(
            "mode list must not be empty".into(),
        ));
    }
    for &mode in modes {
        mode.validate()
            .map_err(|source| DisplayError::InvalidMode { mode, source })?;
    }
    if !modes.contains(&preferred) {
        return Err(DisplayError::InvalidModeList(format!(
            "preferred mode {}x{}@{} mHz is not in the mode list",
            preferred.width, preferred.height, preferred.refresh_mhz
        )));
    }

    let mut ordered = Vec::with_capacity(modes.len());
    ordered.push(preferred);
    for &mode in modes {
        if !ordered.contains(&mode) {
            ordered.push(mode);
        }
    }
    Ok(ordered)
}

fn build_base_block(
    monitor_name: &str,
    dtds: &[[u8; 18]],
    standard_timings: &[[u8; 2]],
    extension_count: u8,
) -> [u8; 128] {
    let mut block = [0u8; 128];

    // Bytes 0..8: Fixed EDID header.
    block[0..8].copy_from_slice(&[0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00]);

    // Bytes 8..10: Manufacturer ID "LBT" (L=12, B=2, T=20) packed big-endian.
    let mfg: u16 = (12 << 10) | (2 << 5) | 20;
    block[8..10].copy_from_slice(&mfg.to_be_bytes());

    // Bytes 10..12: Product code (LE).
    block[10..12].copy_from_slice(&1u16.to_le_bytes());

    // Bytes 12..16: Serial number left 0 (edid-decode flags small constants as dummy).

    // Bytes 16..18: Manufacture week (1) and year (2026 - 1990 = 36).
    block[16] = 1;
    block[17] = 36;

    // Bytes 18..20: EDID version 1.4.
    block[18] = 1;
    block[19] = 4;

    // Byte 20: Digital input, 8 bits per primary color, undefined interface.
    block[20] = 0xA0;

    // Bytes 21..23: Screen size undefined (0, 0) so mixed aspect modes do not
    // conflict with a fixed physical aspect ratio.
    block[21] = 0;
    block[22] = 0;

    // Byte 23: Gamma 2.20 ((2.20 * 100) - 100 = 120).
    block[23] = 120;

    // Byte 24: Feature support: sRGB default color space (0x04) + preferred
    // timing mode includes native pixel format and refresh rate (0x02).
    block[24] = 0x06;

    // Bytes 25..35: sRGB chromaticity coordinates.
    block[25..35].copy_from_slice(&SRGB_CHROMATICITY);

    // Bytes 35..38: No legacy established timings.
    // Bytes 38..54: Standard timings (unused slots -> 0x01, 0x01).
    for (slot, pair) in block[38..54].chunks_exact_mut(2).enumerate() {
        if let Some(st) = standard_timings.get(slot) {
            pair.copy_from_slice(st);
        } else {
            pair[0] = 0x01;
            pair[1] = 0x01;
        }
    }

    // Bytes 54..126: 4 x 18-byte descriptor blocks.
    // Put up to 3 DTDs in slots 0..3, and the Display Product Name in slot 3.
    let base_dtds = dtds.len().min(BASE_DTD_SLOTS);
    for (slot, dtd) in dtds[..base_dtds].iter().enumerate() {
        let start = 54 + slot * 18;
        block[start..start + 18].copy_from_slice(dtd);
    }
    for slot in base_dtds..BASE_DTD_SLOTS {
        let start = 54 + slot * 18;
        block[start..start + 18].copy_from_slice(&dummy_descriptor());
    }
    block[108..126].copy_from_slice(&monitor_name_descriptor(monitor_name));

    // Byte 126: Number of extension blocks.
    block[126] = extension_count;

    // Byte 127: Checksum so sum of all 128 bytes == 0 mod 256.
    block[127] = compute_checksum(&block[..127]);
    block
}

fn build_displayid_block(preferred: DisplayMode, timings: &[[u8; 20]]) -> [u8; 128] {
    let mut block = [0u8; 128];
    let params_len = 15;
    let type1_len = 3 + timings.len() * 20;
    let payload_bytes = params_len + type1_len;

    // Byte 0: EDID extension tag for DisplayID.
    block[0] = 0x70;
    // Byte 1: DisplayID version 1.2.
    block[1] = 0x12;
    // Byte 2: Payload length (bytes starting at byte 5, excluding DisplayID checksum).
    block[2] = payload_bytes as u8;
    // Byte 3: Display product type (0x03 = Standalone display device).
    block[3] = 0x03;
    // Byte 4: DisplayID extension count (0).
    block[4] = 0x00;

    // Display Parameters Data Block (15 bytes at 5..20).
    block[5] = 0x01; // Tag: Display Parameters
    block[6] = 0x00; // Revision 0
    block[7] = 12; // Payload length
    // 8..12: Horizontal/vertical image size in 0.1 mm (0 = unspecified).
    // 12..16: Native horizontal/vertical pixel count.
    block[12..14].copy_from_slice(&preferred.width.to_le_bytes());
    block[14..16].copy_from_slice(&preferred.height.to_le_bytes());
    // 16: Feature support flags (0).
    // 17: Gamma 2.20 ((2.20 * 100) - 100 = 120).
    block[17] = 120;
    // 18: Aspect ratio (0 = 1:1 / unspecified when image size is 0).
    // 19: Color bit depth: 8 bpc overall & native ((2 << 4) | 2 = 0x22).
    block[19] = 0x22;

    // Type I Timing Data Block starting at byte 20.
    block[20] = 0x03; // Tag: Video Timing Modes - Type I Detailed Timings
    block[21] = 0x00; // Revision 0
    block[22] = (timings.len() * 20) as u8;
    for (i, timing) in timings.iter().enumerate() {
        let start = 23 + i * 20;
        block[start..start + 20].copy_from_slice(timing);
        if i == 0 {
            // DisplayID expects at least one preferred timing flag in its Type I block.
            block[start + 3] |= 0x80;
        }
    }

    // DisplayID checksum covers bytes 1..(5 + payload_bytes).
    let did_csum_idx = 5 + payload_bytes;
    block[did_csum_idx] = compute_checksum(&block[1..did_csum_idx]);

    // EDID block checksum covers bytes 0..127.
    block[127] = compute_checksum(&block[..127]);
    block
}

struct CvtTiming {
    h_active: u16,
    h_blank: u16,
    h_fp: u16,
    h_sync: u16,
    v_active: u16,
    v_blank: u16,
    v_fp: u8,
    v_sync: u8,
    pclk_10khz: u32,
}

fn compute_cvt_rb(mode: DisplayMode) -> Result<CvtTiming, DisplayError> {
    // CVT Reduced Blanking v1 style timings:
    // Fixed 160-pixel horizontal blanking (48 front porch, 32 sync, 80 back porch).
    let h_active = u64::from(mode.width);
    let h_blank: u64 = 160;
    let h_fp: u64 = 48;
    let h_sync: u64 = 32;
    let h_total = h_active + h_blank;

    // Vertical blanking >= 460 us, minimum 15 lines (3 front porch, 6 sync, >=6 back porch).
    let v_active = u64::from(mode.height);
    let refresh_mhz = u64::from(mode.refresh_mhz);
    let min_vblank_us = 460u64;
    let num = v_active * min_vblank_us * refresh_mhz;
    let den = 1_000_000_000u64 - min_vblank_us * refresh_mhz;
    let v_blank_min = num.div_ceil(den);
    let v_blank = v_blank_min.max(15);
    if v_blank > u64::from(u16::MAX) {
        return Err(DisplayError::Edid {
            width: mode.width,
            height: mode.height,
            refresh_mhz: mode.refresh_mhz,
            reason: "vertical blanking overflows 16-bit timing field",
        });
    }

    let v_total = v_active + v_blank;
    let pclk_num = h_total
        .checked_mul(v_total)
        .and_then(|v| v.checked_mul(refresh_mhz))
        .ok_or(DisplayError::Edid {
            width: mode.width,
            height: mode.height,
            refresh_mhz: mode.refresh_mhz,
            reason: "pixel clock calculation overflowed",
        })?;
    let pclk_10khz = (pclk_num + 5_000_000) / 10_000_000;
    let pclk_10khz = u32::try_from(pclk_10khz).map_err(|_| DisplayError::Edid {
        width: mode.width,
        height: mode.height,
        refresh_mhz: mode.refresh_mhz,
        reason: "pixel clock overflows 32-bit field",
    })?;
    if pclk_10khz == 0 {
        return Err(DisplayError::Edid {
            width: mode.width,
            height: mode.height,
            refresh_mhz: mode.refresh_mhz,
            reason: "pixel clock rounded to zero",
        });
    }

    Ok(CvtTiming {
        h_active: mode.width,
        h_blank: h_blank as u16,
        h_fp: h_fp as u16,
        h_sync: h_sync as u16,
        v_active: mode.height,
        v_blank: v_blank as u16,
        v_fp: 3,
        v_sync: 6,
        pclk_10khz,
    })
}

fn encode_dtd(mode: DisplayMode) -> Result<[u8; 18], DisplayError> {
    if mode.width > MAX_EDID_DIMENSION || mode.height > MAX_EDID_DIMENSION {
        return Err(DisplayError::Edid {
            width: mode.width,
            height: mode.height,
            refresh_mhz: mode.refresh_mhz,
            reason: "dimensions above 4095 do not fit in a 12-bit EDID DTD",
        });
    }

    let t = compute_cvt_rb(mode)?;
    if t.v_blank > 4095 {
        return Err(DisplayError::Edid {
            width: mode.width,
            height: mode.height,
            refresh_mhz: mode.refresh_mhz,
            reason: "vertical blanking overflows 12-bit DTD field",
        });
    }
    let pclk_10khz = u16::try_from(t.pclk_10khz).map_err(|_| DisplayError::Edid {
        width: mode.width,
        height: mode.height,
        refresh_mhz: mode.refresh_mhz,
        reason: "pixel clock exceeds EDID 1.4 maximum (655.35 MHz)",
    })?;

    let mut dtd = [0u8; 18];
    dtd[0..2].copy_from_slice(&pclk_10khz.to_le_bytes());

    dtd[2] = (t.h_active & 0xFF) as u8;
    dtd[3] = (t.h_blank & 0xFF) as u8;
    dtd[4] = (((t.h_active >> 8) & 0x0F) << 4 | ((t.h_blank >> 8) & 0x0F)) as u8;

    dtd[5] = (t.v_active & 0xFF) as u8;
    dtd[6] = (t.v_blank & 0xFF) as u8;
    dtd[7] = (((t.v_active >> 8) & 0x0F) << 4 | ((t.v_blank >> 8) & 0x0F)) as u8;

    dtd[8] = (t.h_fp & 0xFF) as u8;
    dtd[9] = (t.h_sync & 0xFF) as u8;
    dtd[10] = ((t.v_fp & 0x0F) << 4) | (t.v_sync & 0x0F);
    dtd[11] = ((((t.h_fp >> 8) & 0x03) << 6)
        | (((t.h_sync >> 8) & 0x03) << 4)
        | (u16::from(t.v_fp >> 4) << 2)
        | u16::from(t.v_sync >> 4)) as u8;

    // Bytes 12..16: Image size in mm (0 = unspecified) and borders (0).
    // Byte 17: Non-interlaced, normal display, digital separate sync, +H / -V (CVT-RB).
    dtd[17] = 0x1A;

    Ok(dtd)
}

fn encode_standard_timing(mode: DisplayMode) -> Option<[u8; 2]> {
    if !mode.refresh_mhz.is_multiple_of(1000) {
        return None;
    }
    let refresh_hz = mode.refresh_mhz / 1000;
    if !(60..=123).contains(&refresh_hz) {
        return None;
    }
    if !(256..=2288).contains(&mode.width) || !mode.width.is_multiple_of(8) {
        return None;
    }

    let w = u32::from(mode.width);
    let h = u32::from(mode.height);
    let aspect_bits: u8 = if w * 10 == h * 16 {
        0b00 // 16:10
    } else if w * 3 == h * 4 {
        0b01 // 4:3
    } else if w * 4 == h * 5 {
        0b10 // 5:4
    } else if w * 9 == h * 16 {
        0b11 // 16:9
    } else {
        return None;
    };

    let byte0 = ((mode.width / 8) - 31) as u8;
    let byte1 = (aspect_bits << 6) | ((refresh_hz - 60) as u8);
    Some([byte0, byte1])
}

fn encode_displayid_type1(mode: DisplayMode) -> Result<[u8; 20], DisplayError> {
    let t = compute_cvt_rb(mode)?;
    // DisplayID Type I pixel clock is encoded as (pclk_10khz - 1) in 24-bit LE.
    let pclk_minus_one = t.pclk_10khz - 1;
    if pclk_minus_one > 0xFF_FFFF {
        return Err(DisplayError::Edid {
            width: mode.width,
            height: mode.height,
            refresh_mhz: mode.refresh_mhz,
            reason: "pixel clock exceeds DisplayID 24-bit limit",
        });
    }

    let mut d = [0u8; 20];
    let pclk_bytes = pclk_minus_one.to_le_bytes();
    d[0..3].copy_from_slice(&pclk_bytes[0..3]);
    // Byte 3: Flags: preferred=0, non-interlaced, aspect undefined (0).
    d[3] = 0x00;

    // Active/blank/sync values in DisplayID Type I are stored as (value - 1).
    d[4..6].copy_from_slice(&(t.h_active - 1).to_le_bytes());
    d[6..8].copy_from_slice(&(t.h_blank - 1).to_le_bytes());
    // H front porch (bits 0..14) + H sync polarity (+, bit 15 = 1).
    let h_fp_pol = (t.h_fp - 1) | 0x8000;
    d[8..10].copy_from_slice(&h_fp_pol.to_le_bytes());
    d[10..12].copy_from_slice(&(t.h_sync - 1).to_le_bytes());

    d[12..14].copy_from_slice(&(t.v_active - 1).to_le_bytes());
    d[14..16].copy_from_slice(&(t.v_blank - 1).to_le_bytes());
    // V front porch (bits 0..14) + V sync polarity (-, bit 15 = 0).
    d[16..18].copy_from_slice(&u16::from(t.v_fp - 1).to_le_bytes());
    d[18..20].copy_from_slice(&u16::from(t.v_sync - 1).to_le_bytes());
    Ok(d)
}

fn monitor_name_descriptor(name: &str) -> [u8; 18] {
    let mut desc = [0u8; 18];
    // Display descriptor header: 00 00 00 FC 00.
    desc[3] = 0xFC;

    let mut ascii = [0x20u8; 13];
    let mut len = 0usize;
    for ch in name.chars() {
        if len == 13 {
            break;
        }
        if ch.is_ascii_graphic() || ch == ' ' {
            ascii[len] = ch as u8;
            len += 1;
        }
    }
    if len == 0 {
        let fallback = b"LibreTab";
        ascii[..fallback.len()].copy_from_slice(fallback);
        len = fallback.len();
    }
    if len < 13 {
        ascii[len] = b'\n';
    }
    desc[5..18].copy_from_slice(&ascii);
    desc
}

const fn dummy_descriptor() -> [u8; 18] {
    let mut desc = [0u8; 18];
    // Tag 0x10 = Dummy descriptor.
    desc[3] = 0x10;
    desc
}

fn compute_checksum(bytes: &[u8]) -> u8 {
    let sum = bytes.iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
    0u8.wrapping_sub(sum)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(width: u16, height: u16, refresh_mhz: u32) -> DisplayMode {
        DisplayMode {
            width,
            height,
            refresh_mhz,
        }
    }

    fn verify_checksums(edid: &[u8]) {
        assert_eq!(edid.len() % 128, 0);
        for block in edid.chunks_exact(128) {
            let sum = block.iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
            assert_eq!(sum, 0, "block checksum must sum to 0 mod 256");
        }
    }

    #[test]
    fn builds_valid_single_block_edid_for_reference_modes() {
        let preferred = mode(2000, 1200, 60_000);
        let modes = vec![
            preferred,
            mode(1920, 1080, 60_000),
            mode(1600, 960, 60_000),
            mode(1280, 800, 60_000),
        ];
        let edid = build_edid("Tab S6 Lite", &modes, preferred).expect("edid");

        // 3 DTDs + 1 Standard Timing (1280x800@60) fit in a single 128-byte block.
        assert_eq!(edid.len(), 128);
        assert_eq!(
            &edid[0..8],
            &[0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00]
        );
        assert_eq!(edid[18], 1);
        assert_eq!(edid[19], 4);
        assert_eq!(edid[126], 0);
        verify_checksums(&edid);
    }

    #[test]
    fn spills_extra_non_standard_modes_into_displayid_extension() {
        let preferred = mode(2000, 1200, 60_000);
        let modes = vec![
            preferred,
            mode(1600, 960, 60_000),
            mode(1400, 840, 60_000),
            mode(1000, 600, 60_000),
        ];
        let edid = build_edid("LibreTab", &modes, preferred).expect("edid");

        assert_eq!(edid.len(), 256);
        assert_eq!(edid[126], 1);
        assert_eq!(edid[128], 0x70);
        verify_checksums(&edid);
    }

    #[test]
    fn puts_preferred_mode_first_and_deduplicates() {
        let m1 = mode(1920, 1080, 60_000);
        let preferred = mode(2000, 1200, 60_000);
        let edid = build_edid("LibreTab", &[m1, preferred, m1], preferred).expect("edid");

        assert_eq!(edid.len(), 128);
        // First DTD active width (bytes 56 and 58 upper nibble) must be 2000.
        let h_active = u16::from(edid[56]) | (u16::from(edid[58] >> 4) << 8);
        assert_eq!(h_active, 2000);
    }

    #[test]
    fn rejects_empty_or_missing_preferred() {
        let preferred = mode(2000, 1200, 60_000);
        assert!(matches!(
            build_edid("LibreTab", &[], preferred),
            Err(DisplayError::InvalidModeList(_))
        ));
        assert!(matches!(
            build_edid("LibreTab", &[mode(1920, 1080, 60_000)], preferred),
            Err(DisplayError::InvalidModeList(_))
        ));
    }

    #[test]
    fn rejects_dimensions_above_12_bits_or_overclocked_modes() {
        let m4096 = mode(4096, 2160, 60_000);
        assert!(matches!(
            build_edid("LibreTab", &[m4096], m4096),
            Err(DisplayError::Edid { .. })
        ));

        let ultra = mode(3840, 2160, 120_000);
        assert!(matches!(
            build_edid("LibreTab", &[ultra], ultra),
            Err(DisplayError::Edid { .. })
        ));
    }

    #[test]
    #[ignore = "needs edid-decode installed"]
    fn edid_decode_accepts_generated_edid() {
        for modes in [
            vec![
                mode(2000, 1200, 60_000),
                mode(1920, 1080, 60_000),
                mode(1600, 960, 60_000),
                mode(1280, 800, 60_000),
            ],
            vec![
                mode(2000, 1200, 60_000),
                mode(1600, 960, 60_000),
                mode(1400, 840, 60_000),
                mode(1000, 600, 60_000),
            ],
        ] {
            let edid = build_edid("Tab S6 Lite", &modes, modes[0]).expect("edid");
            let mut child = std::process::Command::new("edid-decode")
                .arg("--check")
                .arg("-")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("spawn edid-decode");
            {
                use std::io::Write;
                child
                    .stdin
                    .as_mut()
                    .expect("stdin")
                    .write_all(&edid)
                    .expect("write edid");
            }
            let output = child.wait_with_output().expect("wait edid-decode");
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success()
                    && stdout.contains("EDID conformity: PASS")
                    && !stdout.contains("Warnings:"),
                "edid-decode failed ({}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
                output.status
            );
        }
    }
}
