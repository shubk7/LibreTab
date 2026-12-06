//! BGRA/RGBA to planar 4:2:0 conversion.
//!
//! Capture backends hand us 32-bit pixels in one of two byte orders: BGRA
//! (XRGB8888/ARGB8888) or RGBA (XBGR8888/ABGR8888). Both evdi and the GPU
//! compositor can choose either, so both are converted here. H.264 wants 4:2:0
//! YUV. Doing this in Rust instead of swscale keeps the encoder `Send`
//! (swscale's context is not) and avoids an extra frame copy on the hot path.
//!
//! The matrix is BT.709 with limited (video) range, which is what desktop
//! content should be tagged as. Integer coefficients are the standard
//! approximations: luma weights 0.2126/0.7152/0.0722 scaled by 219/255, chroma
//! by 224/255. Alpha is ignored; window contents are always opaque.
//!
//! One pass computes the luma row pair *and* the averaged chroma row from the
//! same two source rows, so the ~9.6 MB capture buffer is read once instead of
//! once per plane. At 2000x1200 this measured 3.2 ms including the copy into
//! the encoder frame, down from 7.4 ms for the three-pass version it replaces
//! (`docs/bench/2026-12-03-evdi-capture-rate.md`).
//!
//! Deliberately single-threaded: a parallel variant (row pairs spread over up
//! to 8 scoped threads) converted 2 ms faster on its own but stalled the
//! hardware encoder's input upload by ~6 ms — the freshly dirtied cache lines
//! from many cores collide with the DMA read — and total encode time went
//! from 5.7 ms to 10.6 ms. The encoder is the wrong place to win a race
//! against the compositor for memory bandwidth.

/// The three destination planes of one YUV420P frame.
pub(crate) struct YuvPlanes<'a> {
    /// Luma, `strides.y * height` bytes.
    pub y: &'a mut [u8],
    /// Blue-difference chroma, `strides.cb * height / 2` bytes.
    pub cb: &'a mut [u8],
    /// Red-difference chroma, `strides.cr * height / 2` bytes.
    pub cr: &'a mut [u8],
}

/// Row strides (bytes per plane row) matching [`YuvPlanes`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct YuvStrides {
    pub y: usize,
    pub cb: usize,
    pub cr: usize,
}

/// Convert a BGRA [`RawFrame`](crate::RawFrame) into the planar 4:2:0 planes.
///
/// `width` and `height` must be even. Each output row is written at
/// `[row * stride, row * stride + real samples)`, so padded destination
/// strides are fine.
pub(crate) fn bgra_to_yuv420(
    source: &crate::RawFrame<'_>,
    planes: &mut YuvPlanes<'_>,
    strides: YuvStrides,
) {
    to_yuv420::<false>(source, planes, strides);
}

/// Convert an RGBA [`RawFrame`](crate::RawFrame) into the planar 4:2:0 planes.
///
/// Same geometry contract as [`bgra_to_yuv420`]; only the red and blue byte
/// offsets differ.
pub(crate) fn rgba_to_yuv420(
    source: &crate::RawFrame<'_>,
    planes: &mut YuvPlanes<'_>,
    strides: YuvStrides,
) {
    to_yuv420::<true>(source, planes, strides);
}

/// `RGBA` is a compile-time switch so the two byte orders share one loop
/// without a per-pixel branch.
fn to_yuv420<const RGBA: bool>(
    source: &crate::RawFrame<'_>,
    planes: &mut YuvPlanes<'_>,
    strides: YuvStrides,
) {
    let width = source.width as usize;
    let height = source.height as usize;
    debug_assert!(width.is_multiple_of(2) && height.is_multiple_of(2));
    let stride = source.stride;

    // One luma row pair and one chroma row per iteration. `width` trims the
    // destination rows to the real pixels; a padded stride may leave slack at
    // the end of each row.
    for (pair, ((y_pair, cb_row), cr_row)) in planes
        .y
        .chunks_mut(2 * strides.y)
        .zip(planes.cb.chunks_mut(strides.cb))
        .zip(planes.cr.chunks_mut(strides.cr))
        .enumerate()
    {
        let row = pair * 2;
        let top = &source.data[row * stride..row * stride + width * 4];
        let bottom = &source.data[(row + 1) * stride..(row + 1) * stride + width * 4];
        let (y_top, y_bottom) = y_pair.split_at_mut(strides.y);
        convert_row_pair::<RGBA>(
            top,
            bottom,
            &mut y_top[..width],
            &mut y_bottom[..width],
            &mut cb_row[..width / 2],
            &mut cr_row[..width / 2],
        );
    }
}

/// Convert one row pair: two source rows produce two luma rows and one chroma
/// row of averaged samples. The slices hold exactly the real pixels: `y_top`
/// and `y_bottom` are `width` samples, `cb` and `cr` are `width / 2`.
fn convert_row_pair<const RGBA: bool>(
    top: &[u8],
    bottom: &[u8],
    y_top: &mut [u8],
    y_bottom: &mut [u8],
    cb: &mut [u8],
    cr: &mut [u8],
) {
    for (x, (out_cb, out_cr)) in cb.iter_mut().zip(cr.iter_mut()).enumerate() {
        let left = x * 8;
        let (r0, g0, b0) = pixel::<RGBA>(top, left);
        let (r1, g1, b1) = pixel::<RGBA>(top, left + 4);
        let (r2, g2, b2) = pixel::<RGBA>(bottom, left);
        let (r3, g3, b3) = pixel::<RGBA>(bottom, left + 4);
        y_top[x * 2] = luma_of(r0, g0, b0);
        y_top[x * 2 + 1] = luma_of(r1, g1, b1);
        y_bottom[x * 2] = luma_of(r2, g2, b2);
        y_bottom[x * 2 + 1] = luma_of(r3, g3, b3);
        // Round-half-up average of the 2x2 block, matching the per-plane
        // passes this replaced.
        let r = (u32::from(r0) + u32::from(r1) + u32::from(r2) + u32::from(r3) + 2) / 4;
        let g = (u32::from(g0) + u32::from(g1) + u32::from(g2) + u32::from(g3) + 2) / 4;
        let b = (u32::from(b0) + u32::from(b1) + u32::from(b2) + u32::from(b3) + 2) / 4;
        *out_cb = cb_of(r, g, b);
        *out_cr = cr_of(r, g, b);
    }
}

/// Read one 32-bit pixel at `byte` offset, returning `(r, g, b)`.
#[inline]
fn pixel<const RGBA: bool>(row: &[u8], byte: usize) -> (u8, u8, u8) {
    if RGBA {
        (row[byte], row[byte + 1], row[byte + 2])
    } else {
        (row[byte + 2], row[byte + 1], row[byte])
    }
}

#[inline]
fn luma_of(r: u8, g: u8, b: u8) -> u8 {
    let y = 16 + ((47 * u32::from(r) + 157 * u32::from(g) + 16 * u32::from(b) + 128) >> 8);
    // Coefficients sum to 220, so the result is at most 16 + 219 = 235.
    y.min(255) as u8
}

#[inline]
fn cb_of(r: u32, g: u32, b: u32) -> u8 {
    let value = 128 + (((-26 * r as i32) - 87 * g as i32 + 113 * b as i32 + 128) >> 8);
    value.clamp(0, 255) as u8
}

#[inline]
fn cr_of(r: u32, g: u32, b: u32) -> u8 {
    let value = 128 + ((112 * r as i32 - 102 * g as i32 - 10 * b as i32 + 128) >> 8);
    value.clamp(0, 255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PixelFormat, RawFrame};

    /// Convert with freshly allocated, tightly packed planes.
    fn convert(source: &RawFrame<'_>) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let width = source.width as usize;
        let height = source.height as usize;
        let mut y = vec![0u8; width * height];
        let mut cb = vec![0u8; width / 2 * (height / 2)];
        let mut cr = vec![0u8; width / 2 * (height / 2)];
        {
            let mut planes = YuvPlanes {
                y: &mut y,
                cb: &mut cb,
                cr: &mut cr,
            };
            let strides = YuvStrides {
                y: width,
                cb: width / 2,
                cr: width / 2,
            };
            match source.format {
                PixelFormat::Bgra8 => bgra_to_yuv420(source, &mut planes, strides),
                PixelFormat::Rgba8 => rgba_to_yuv420(source, &mut planes, strides),
            }
        }
        (y, cb, cr)
    }

    /// Build a BGRA frame from raw pixels.
    fn frame<'a>(pixels: &'a [u8], width: u32, height: u32, stride: usize) -> RawFrame<'a> {
        RawFrame {
            width,
            height,
            format: PixelFormat::Bgra8,
            stride,
            data: pixels,
            pts_us: 0,
            force_keyframe: false,
        }
    }

    /// Build an RGBA frame from raw pixels.
    fn rgba_frame<'a>(pixels: &'a [u8], width: u32, height: u32, stride: usize) -> RawFrame<'a> {
        RawFrame {
            format: PixelFormat::Rgba8,
            ..frame(pixels, width, height, stride)
        }
    }

    fn solid(width: u32, height: u32, b: u8, g: u8, r: u8) -> Vec<u8> {
        let mut data = Vec::new();
        for _ in 0..width * height {
            data.extend_from_slice(&[b, g, r, 255]);
        }
        data
    }

    fn solid_rgba(width: u32, height: u32, r: u8, g: u8, b: u8) -> Vec<u8> {
        let mut data = Vec::new();
        for _ in 0..width * height {
            data.extend_from_slice(&[r, g, b, 255]);
        }
        data
    }

    #[test]
    fn rgba_matches_bgra_after_channel_swap() {
        let bgra = solid(4, 4, 10, 20, 30);
        let rgba: Vec<u8> = bgra
            .chunks_exact(4)
            .flat_map(|p| [p[2], p[1], p[0], p[3]])
            .collect();
        assert_eq!(
            convert(&frame(&bgra, 4, 4, 16)),
            convert(&rgba_frame(&rgba, 4, 4, 16))
        );
    }

    #[test]
    fn rgba_primary_colours_land_in_the_expected_chroma_quadrants() {
        let red = solid_rgba(4, 4, 255, 0, 0);
        let (_, cb, cr) = convert(&rgba_frame(&red, 4, 4, 16));
        assert!(cb[0] < 128, "red is below neutral Cb, got {}", cb[0]);
        assert!(cr[0] > 200, "red is far above neutral Cr, got {}", cr[0]);
    }

    #[test]
    fn black_and_white_use_limited_range() {
        let black = solid(4, 4, 0, 0, 0);
        let (y, _, _) = convert(&frame(&black, 4, 4, 16));
        assert!(y.iter().all(|&v| v == 16), "black luma is 16");

        let white = solid(4, 4, 255, 255, 255);
        let (y, _, _) = convert(&frame(&white, 4, 4, 16));
        assert!(y.iter().all(|&v| v == 235), "white luma is 235");
    }

    #[test]
    fn neutral_grey_has_neutral_chroma() {
        let grey = solid(4, 4, 128, 128, 128);
        let (_, cb, cr) = convert(&frame(&grey, 4, 4, 16));
        assert!(cb.iter().all(|&v| v.abs_diff(128) <= 1));
        assert!(cr.iter().all(|&v| v.abs_diff(128) <= 1));
    }

    #[test]
    fn primary_colours_land_in_the_expected_chroma_quadrants() {
        let red = solid(4, 4, 0, 0, 255);
        let (_, cb, cr) = convert(&frame(&red, 4, 4, 16));
        assert!(cb[0] < 128, "red is below neutral Cb, got {}", cb[0]);
        assert!(cr[0] > 200, "red is far above neutral Cr, got {}", cr[0]);

        let blue = solid(4, 4, 255, 0, 0);
        let (_, cb, cr) = convert(&frame(&blue, 4, 4, 16));
        assert!(cb[0] > 200, "blue is far above neutral Cb, got {}", cb[0]);
        assert!(cr[0] < 128, "blue is below neutral Cr, got {}", cr[0]);
    }

    #[test]
    fn honours_padded_source_and_destination_strides() {
        // Two 2x2 frames side by side with 4 bytes of padding at the end of
        // each source row, plus 2 bytes of trailing padding in each
        // destination row.
        let width = 2;
        let height = 2;
        let mut data = Vec::new();
        // Row 0 is white, row 1 black, each with four bytes of padding.
        data.extend_from_slice(&[255, 255, 255, 255]);
        data.extend_from_slice(&[255, 255, 255, 255]);
        data.extend_from_slice(&[0xEE, 0xEE, 0xEE, 0xEE]);
        data.extend_from_slice(&[0, 0, 0, 255]);
        data.extend_from_slice(&[0, 0, 0, 255]);
        data.extend_from_slice(&[0xEE, 0xEE, 0xEE, 0xEE]);
        let source = frame(&data, width, height, width as usize * 4 + 4);
        let mut y = vec![0u8; 8];
        // One chroma row of stride 2 for the 2x2 frame.
        let mut cb = vec![0u8; 2];
        let mut cr = vec![0u8; 2];
        bgra_to_yuv420(
            &source,
            &mut YuvPlanes {
                y: &mut y,
                cb: &mut cb,
                cr: &mut cr,
            },
            YuvStrides { y: 4, cb: 2, cr: 2 },
        );
        assert_eq!(&y[..2], &[235, 235]);
        assert_eq!(&y[4..6], &[16, 16]);
    }

    #[test]
    fn tiny_frame_keeps_exact_values() {
        // height 2 is a single row pair; a padded destination stride must
        // still be honoured, and pure red keeps its exact chroma values.
        let red = solid(2, 2, 0, 0, 255);
        let source = frame(&red, 2, 2, 8);
        let mut y = vec![0u8; 4];
        // One chroma sample for the 2x2 frame.
        let mut cb = vec![0u8; 1];
        let mut cr = vec![0u8; 1];
        bgra_to_yuv420(
            &source,
            &mut YuvPlanes {
                y: &mut y,
                cb: &mut cb,
                cr: &mut cr,
            },
            YuvStrides { y: 2, cb: 1, cr: 1 },
        );
        assert_eq!(y, [63, 63, 63, 63]);
        assert_eq!(cb, [102]);
        assert_eq!(cr, [240]);
    }

    #[test]
    fn every_luma_row_pair_gets_its_own_source_rows() {
        // A 4-row gradient: each luma row must match its own source row, not
        // a neighbour's (this is what the row-pair chunking protects).
        let width = 4u32;
        let height = 4u32;
        let mut data = Vec::new();
        for row in 0..height {
            for _ in 0..width {
                data.extend_from_slice(&[0, (row * 60) as u8, 255, 255]);
            }
        }
        let (y, _, _) = convert(&frame(&data, width, height, width as usize * 4));
        // Luma of (r=255, g=row*60, b=0) for rows 0..4: every row of 4
        // samples must match its own source row.
        let expect = |row: u32| luma_of(255, (row * 60) as u8, 0);
        let expected: Vec<u8> = (0..4)
            .flat_map(|row| [expect(row), expect(row), expect(row), expect(row)])
            .collect();
        assert_eq!(y, expected);
    }
}
