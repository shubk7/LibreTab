//! BGRA to planar 4:2:0 conversion.
//!
//! Capture backends hand us 32-bit BGRA and H.264 wants 4:2:0 YUV. Doing this
//! in Rust instead of swscale keeps the encoder `Send` (swscale's context is
//! not) and avoids an extra frame copy on the hot path.
//!
//! The matrix is BT.709 with limited (video) range, which is what desktop
//! content should be tagged as. Integer coefficients are the standard
//! approximations: luma weights 0.2126/0.7152/0.0722 scaled by 219/255, chroma
//! by 224/255. Alpha is ignored; window contents are always opaque.

/// Which chroma plane [`fill_chroma`] writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chroma {
    /// Blue-difference chroma.
    Cb,
    /// Red-difference chroma.
    Cr,
}

/// Convert the BGRA luma plane into limited-range BT.709 `Y`.
pub(crate) fn fill_y(source: &crate::RawFrame<'_>, y: &mut [u8], stride: usize) {
    let width = source.width as usize;
    let height = source.height as usize;
    for row in 0..height {
        let src = &source.data[row * source.stride..row * source.stride + width * 4];
        let dst = &mut y[row * stride..row * stride + width];
        for (pixel, out) in src.chunks_exact(4).zip(dst.iter_mut()) {
            *out = luma(pixel[2], pixel[1], pixel[0]);
        }
    }
}

/// Convert the BGRA chroma planes into limited-range BT.709 `Cb` or `Cr`.
///
/// `width` and `height` must be even; each output sample averages a 2x2 block.
pub(crate) fn fill_chroma(
    source: &crate::RawFrame<'_>,
    plane: &mut [u8],
    stride: usize,
    chroma: Chroma,
) {
    let width = source.width as usize;
    let height = source.height as usize;
    debug_assert!(width.is_multiple_of(2) && height.is_multiple_of(2));
    for row in 0..height / 2 {
        let top = &source.data[row * 2 * source.stride..(row * 2 + 1) * source.stride];
        let bottom = &source.data[(row * 2 + 1) * source.stride..(row * 2 + 2) * source.stride];
        let dst = &mut plane[row * stride..row * stride + width / 2];
        for (x, out) in dst.iter_mut().enumerate() {
            let left = x * 8;
            let right = left + 4;
            let (r, g, b) = average2x2(top, bottom, left, right);
            *out = match chroma {
                Chroma::Cb => cb(r, g, b),
                Chroma::Cr => cr(r, g, b),
            };
        }
    }
}

fn average2x2(top: &[u8], bottom: &[u8], left: usize, right: usize) -> (u32, u32, u32) {
    let r = (u32::from(top[left + 2])
        + u32::from(top[right + 2])
        + u32::from(bottom[left + 2])
        + u32::from(bottom[right + 2])
        + 2)
        / 4;
    let g = (u32::from(top[left + 1])
        + u32::from(top[right + 1])
        + u32::from(bottom[left + 1])
        + u32::from(bottom[right + 1])
        + 2)
        / 4;
    let b = (u32::from(top[left])
        + u32::from(top[right])
        + u32::from(bottom[left])
        + u32::from(bottom[right])
        + 2)
        / 4;
    (r, g, b)
}

#[inline]
fn luma(r: u8, g: u8, b: u8) -> u8 {
    let y = 16 + ((47 * u32::from(r) + 157 * u32::from(g) + 16 * u32::from(b) + 128) >> 8);
    // Coefficients sum to 220, so the result is at most 16 + 219 = 235.
    y.min(255) as u8
}

#[inline]
fn cb(r: u32, g: u32, b: u32) -> u8 {
    let value = 128 + (((-26 * r as i32) - 87 * g as i32 + 113 * b as i32 + 128) >> 8);
    value.clamp(0, 255) as u8
}

#[inline]
fn cr(r: u32, g: u32, b: u32) -> u8 {
    let value = 128 + ((112 * r as i32 - 102 * g as i32 - 10 * b as i32 + 128) >> 8);
    value.clamp(0, 255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PixelFormat, RawFrame};

    /// Build a BGRA frame from a per-pixel colour function.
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

    fn solid(width: u32, height: u32, b: u8, g: u8, r: u8) -> Vec<u8> {
        let mut data = Vec::new();
        for _ in 0..width * height {
            data.extend_from_slice(&[b, g, r, 255]);
        }
        data
    }

    #[test]
    fn black_and_white_use_limited_range() {
        let black = solid(4, 4, 0, 0, 0);
        let white = solid(4, 4, 255, 255, 255);
        let source = frame(&black, 4, 4, 16);
        let mut y = vec![0u8; 16];
        fill_y(&source, &mut y, 4);
        assert!(y.iter().all(|&v| v == 16), "black luma is 16");

        let source = frame(&white, 4, 4, 16);
        fill_y(&source, &mut y, 4);
        assert!(y.iter().all(|&v| v == 235), "white luma is 235");
    }

    #[test]
    fn neutral_grey_has_neutral_chroma() {
        let grey = solid(4, 4, 128, 128, 128);
        let source = frame(&grey, 4, 4, 16);
        let mut cb_plane = vec![0u8; 4];
        let mut cr_plane = vec![0u8; 4];
        fill_chroma(&source, &mut cb_plane, 2, Chroma::Cb);
        fill_chroma(&source, &mut cr_plane, 2, Chroma::Cr);
        assert!(cb_plane.iter().all(|&v| v.abs_diff(128) <= 1));
        assert!(cr_plane.iter().all(|&v| v.abs_diff(128) <= 1));
    }

    #[test]
    fn primary_colours_land_in_the_expected_chroma_quadrants() {
        let red = solid(4, 4, 0, 0, 255);
        let blue = solid(4, 4, 255, 0, 0);
        let mut cb = vec![0u8; 4];
        let mut cr = vec![0u8; 4];

        let source = frame(&red, 4, 4, 16);
        fill_chroma(&source, &mut cb, 2, Chroma::Cb);
        fill_chroma(&source, &mut cr, 2, Chroma::Cr);
        assert!(cb[0] < 128, "red is below neutral Cb, got {}", cb[0]);
        assert!(cr[0] > 200, "red is far above neutral Cr, got {}", cr[0]);

        let source = frame(&blue, 4, 4, 16);
        fill_chroma(&source, &mut cb, 2, Chroma::Cb);
        fill_chroma(&source, &mut cr, 2, Chroma::Cr);
        assert!(cb[0] > 200, "blue is far above neutral Cb, got {}", cb[0]);
        assert!(cr[0] < 128, "blue is below neutral Cr, got {}", cr[0]);
    }

    #[test]
    fn honours_padded_source_and_destination_strides() {
        // Two 2x2 frames side by side with 4 bytes of padding at the end of
        // each row, plus 4 bytes of trailing padding in the destination.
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
        fill_y(&source, &mut y, 4);
        assert_eq!(&y[..2], &[235, 235]);
        assert_eq!(&y[4..6], &[16, 16]);
    }
}
