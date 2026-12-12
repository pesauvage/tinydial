//! The drop shadow of the Windows bubble. A layered window has no system
//! shadow, so the bubble draws its own around itself, as in the validated
//! mock-ups (D1: `box-shadow: 0 8px 16px`): a Gaussian blur of the bubble's
//! shape, moved down, and cut out under the bubble like a CSS box shadow.
//! Pure computation on pixels, so it is tested on every platform.

// Only Windows draws it.
#![cfg_attr(not(windows), allow(dead_code))]

/// A shadow as CSS writes it, in pixels at 100 %.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowSpec {
    pub offset_y: f64,
    /// CSS blur radius: twice the Gaussian's standard deviation.
    pub blur: f64,
    /// Opacity of the black, 0–1.
    pub opacity: f64,
}

/// D1, Windows: `0 8px 16px`, at 14 % in light and 30 % in dark.
pub const BUBBLE: ShadowSpec = ShadowSpec { offset_y: 8.0, blur: 16.0, opacity: 0.14 };

/// Room around the bubble for the shadow, in pixels at `scale`: left and
/// right, top, bottom. Three standard deviations hold the visible blur.
pub fn margins(spec: &ShadowSpec, scale: f64) -> (i32, i32, i32) {
    let reach = 1.5 * spec.blur * scale;
    let offset = spec.offset_y * scale;
    let side = reach.ceil() as i32;
    let top = (reach - offset).max(0.0).ceil() as i32;
    let bottom = (reach + offset).ceil() as i32;
    (side, top, bottom)
}

/// The shadow's alpha (0–255), row by row, for a canvas `width` × `height`
/// pixels with the bubble at `(x, y)`, `bubble_width` × `bubble_height`,
/// corners of `radius`, all in pixels. Zero under the bubble.
#[allow(clippy::too_many_arguments)]
pub fn alpha(
    width: usize,
    height: usize,
    (x, y): (f64, f64),
    (bubble_width, bubble_height): (f64, f64),
    radius: f64,
    spec: &ShadowSpec,
    scale: f64,
) -> Vec<u8> {
    let shape = |dy: f64| coverage(width, height, (x, y + dy), (bubble_width, bubble_height), radius);
    let mut shadow = shape(spec.offset_y * scale);
    gaussian_blur(&mut shadow, width, height, spec.blur * scale / 2.0);
    let bubble = shape(0.0);
    shadow
        .iter()
        .zip(&bubble)
        .map(|(s, b)| (s * (1.0 - b) * spec.opacity as f32 * 255.0).round().clamp(0.0, 255.0) as u8)
        .collect()
}

/// How much of each pixel a rounded rectangle covers (0–1), antialiased
/// over one pixel.
pub fn coverage(width: usize, height: usize, (x, y): (f64, f64), (w, h): (f64, f64), radius: f64) -> Vec<f32> {
    let radius = radius.min(w / 2.0).min(h / 2.0).max(0.0);
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    let (hx, hy) = (w / 2.0 - radius, h / 2.0 - radius);
    let mut out = Vec::with_capacity(width * height);
    for row in 0..height {
        for col in 0..width {
            // Signed distance from the pixel's centre to the shape's edge.
            let qx = (col as f64 + 0.5 - cx).abs() - hx;
            let qy = (row as f64 + 0.5 - cy).abs() - hy;
            let outside = qx.max(0.0).hypot(qy.max(0.0));
            let distance = outside + qx.max(qy).min(0.0) - radius;
            out.push((0.5 - distance).clamp(0.0, 1.0) as f32);
        }
    }
    out
}

/// Blurs `pixels` in place with three box blurs, a close approximation of a
/// Gaussian of standard deviation `sigma`.
pub fn gaussian_blur(pixels: &mut [f32], width: usize, height: usize, sigma: f64) {
    if sigma <= 0.0 || width == 0 || height == 0 {
        return;
    }
    let mut scratch = vec![0.0; pixels.len()];
    for radius in box_radii(sigma) {
        box_blur_rows(pixels, &mut scratch, width, height, radius);
        box_blur_columns(&scratch, pixels, width, height, radius);
    }
}

/// Radii of three successive box blurs whose sum approximates a Gaussian
/// (W. Jarosz, « Fast image convolutions »).
fn box_radii(sigma: f64) -> [usize; 3] {
    let n = 3.0;
    let ideal = (12.0 * sigma * sigma / n + 1.0).sqrt();
    let mut lower = ideal.floor() as i64;
    if lower % 2 == 0 {
        lower -= 1;
    }
    let lower = lower.max(1);
    let upper = lower + 2;
    let l = lower as f64;
    let m = ((12.0 * sigma * sigma - n * l * l - 4.0 * n * l - 3.0 * n) / (-4.0 * l - 4.0)).round();
    let mut radii = [0; 3];
    for (i, radius) in radii.iter_mut().enumerate() {
        let size = if (i as f64) < m { lower } else { upper };
        *radius = ((size - 1) / 2) as usize;
    }
    radii
}

/// A box blur of each row, from `src` into `dst`; outside is transparent.
fn box_blur_rows(src: &[f32], dst: &mut [f32], width: usize, height: usize, radius: usize) {
    let scale = 1.0 / (2 * radius + 1) as f32;
    for row in 0..height {
        let line = &src[row * width..(row + 1) * width];
        let out = &mut dst[row * width..(row + 1) * width];
        let mut sum: f32 = line.iter().take(radius + 1).sum();
        for col in 0..width {
            out[col] = sum * scale;
            if col + radius + 1 < width {
                sum += line[col + radius + 1];
            }
            if col >= radius {
                sum -= line[col - radius];
            }
        }
    }
}

/// A box blur of each column, from `src` into `dst`.
fn box_blur_columns(src: &[f32], dst: &mut [f32], width: usize, height: usize, radius: usize) {
    let scale = 1.0 / (2 * radius + 1) as f32;
    for col in 0..width {
        let at = |row: usize| src[row * width + col];
        let mut sum: f32 = (0..=radius.min(height - 1)).map(at).sum();
        for row in 0..height {
            dst[row * width + col] = sum * scale;
            if row + radius + 1 < height {
                sum += at(row + radius + 1);
            }
            if row >= radius {
                sum -= at(row - radius);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn margins_hold_the_blur() {
        assert_eq!(margins(&BUBBLE, 1.0), (24, 16, 32));
        assert_eq!(margins(&BUBBLE, 1.5), (36, 24, 48));
    }

    #[test]
    fn coverage_is_one_inside_zero_outside_and_soft_on_the_edge() {
        let c = coverage(20, 10, (2.0, 2.0), (16.0, 6.0), 3.0);
        assert_eq!(c[5 * 20 + 10], 1.0, "inside");
        assert_eq!(c[0], 0.0, "outside");
        assert_eq!(c[2 * 20 + 2], 0.0, "the rounded corner is cut");
        let square = coverage(20, 10, (2.0, 2.0), (16.0, 6.0), 1.0);
        assert!(square[5 * 20 + 1] == 0.0 && square[5 * 20 + 2] == 1.0, "a pixel-aligned edge is sharp");
        let half = coverage(4, 4, (1.5, 0.0), (2.0, 4.0), 0.0);
        assert!((half[4 + 1] - 0.5).abs() < 1e-6, "half a pixel covered");
    }

    #[test]
    fn blur_keeps_the_total_and_spreads() {
        let (w, h) = (41, 41);
        let mut pixels = vec![0.0; w * h];
        pixels[20 * w + 20] = 1.0;
        gaussian_blur(&mut pixels, w, h, 4.0);
        let total: f32 = pixels.iter().sum();
        assert!((total - 1.0).abs() < 1e-4, "{total}");
        assert!(pixels[20 * w + 20] < 0.05, "the peak spreads");
        assert!(pixels[20 * w + 24] > 0.0, "one sigma away");
        assert!((pixels[20 * w + 16] - pixels[20 * w + 24]).abs() < 1e-6, "symmetric");
    }

    #[test]
    fn box_radii_match_the_sigma() {
        // Variance of a box of radius r: r (r + 1) / 3; three add up.
        for sigma in [2.0, 4.0, 8.0, 12.0] {
            let variance: f64 = box_radii(sigma).iter().map(|&r| (r * (r + 1)) as f64 / 3.0).sum();
            assert!((variance.sqrt() - sigma).abs() < 0.6, "sigma {sigma}: {}", variance.sqrt());
        }
    }

    #[test]
    fn shadow_is_below_and_outside_the_bubble() {
        let (side, top, bottom) = margins(&BUBBLE, 1.0);
        let (bw, bh) = (280.0, 48.0);
        let width = 280 + 2 * side as usize;
        let height = 48 + (top + bottom) as usize;
        let a = alpha(width, height, (f64::from(side), f64::from(top)), (bw, bh), 8.0, &BUBBLE, 1.0);
        let at = |x: usize, y: usize| a[y * width + x];
        let centre = width / 2;
        assert_eq!(at(centre, top as usize + 24), 0, "nothing under the bubble");
        let below = at(centre, top as usize + 48 + 4);
        let above = at(centre, top as usize - 4);
        assert!(below > above, "darker below ({below}) than above ({above})");
        assert!(below <= (0.14 * 255.0_f64).ceil() as u8);
        assert_eq!(at(0, 0), 0, "faded out at the margin");
        assert_eq!(at(centre, height - 1), 0);
    }
}
