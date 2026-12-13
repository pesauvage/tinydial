//! The Windows tray image, as pixels (SPEC §6 *Icône*): the knob of
//! `design/tray/volume/` in the taskbar's colours, at the notification
//! area's size, with the orange warning in place of the knob when
//! [`super::icon_choice`] asks for it (nothing to control, or an action
//! failed while the OSD is off). Pure, so tested on every OS; drawn by
//! [`super::windows`].
//!
//! The images come as one strip per size (`icons/windows-tray/volume-N.png`,
//! see `design/README.md`): black glyphs on transparent, 13 cells of N × N
//! px: `none` (the fixed knob), 0 % to 100 %, then `warning`.

use super::IconChoice;

/// Sizes of the strips, in pixels: 16 px at 100 % to 48 px at 300 %.
pub const SIZES: [u32; 6] = [16, 20, 24, 32, 40, 48];

/// The strips, in the order of [`SIZES`].
pub const STRIPS: [&[u8]; 6] = [
    include_bytes!("../../icons/windows-tray/volume-16.png"),
    include_bytes!("../../icons/windows-tray/volume-20.png"),
    include_bytes!("../../icons/windows-tray/volume-24.png"),
    include_bytes!("../../icons/windows-tray/volume-32.png"),
    include_bytes!("../../icons/windows-tray/volume-40.png"),
    include_bytes!("../../icons/windows-tray/volume-48.png"),
];

/// Cells in a strip.
pub const CELLS: usize = 13;
const WARNING_CELL: usize = 12;

/// The knob, cleared to make room for the warning: its centre and a radius
/// inside the arc, on the 16-unit grid of `design/gen_icons.py` (as on
/// macOS, `tray/macos.rs`).
const KNOB_CENTER: (f64, f64) = (8.0, 8.4);
const KNOB_CLEAR_R: f64 = 6.0;
const GRID: f64 = 16.0;

/// A straight (not premultiplied) RGBA colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ink(pub [u8; 4]);

/// The glyph on a dark taskbar, and on a light one.
pub const WHITE: Ink = Ink([255, 255, 255, 255]);
pub const BLACK: Ink = Ink([0, 0, 0, 255]);
/// The warning, as in the bubble (SPEC §5, D1 mock-ups): on a dark taskbar,
/// and on a light one.
pub const ORANGE_ON_DARK: Ink = Ink([0xFF, 0x9F, 0x0A, 255]);
pub const ORANGE_ON_LIGHT: Ink = Ink([0xFF, 0x95, 0x00, 255]);

/// The strip for a notification area at `dpi`: the smallest at least as big
/// as the icon there (Windows shrinks a bigger one better than it enlarges a
/// smaller one), the biggest past 300 %.
pub fn size_for(dpi: u32) -> u32 {
    let wanted = (16 * dpi.max(96)).div_ceil(96);
    SIZES.into_iter().find(|&size| size >= wanted).unwrap_or(SIZES[SIZES.len() - 1])
}

/// The cell of the volume image: `none`, then 0 % to 100 %.
pub fn volume_cell(choice: IconChoice) -> usize {
    choice.step.map_or(0, |step| usize::from(step.min(10)) + 1)
}

/// Cell `index` of a decoded strip (RGBA, `CELLS` cells of `size` px).
pub fn cell(strip: &[u8], size: u32, index: usize) -> Vec<u8> {
    let size = size as usize;
    let row = size * CELLS * 4;
    let mut out = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        let start = y * row + index * size * 4;
        out.extend_from_slice(strip.get(start..start + size * 4).unwrap_or(&vec![0; size * 4]));
    }
    out
}

/// The image of `choice` from a decoded strip: the glyph in `glyph`, and the
/// warning in `warning` in place of the knob.
pub fn image(strip: &[u8], size: u32, choice: IconChoice, glyph: Ink, warning: Ink) -> Vec<u8> {
    let mut pixels = cell(strip, size, volume_cell(choice));
    tint(&mut pixels, glyph);
    if choice.warning {
        clear_knob(&mut pixels, size);
        let mut sign = cell(strip, size, WARNING_CELL);
        tint(&mut sign, warning);
        over(&mut pixels, &sign);
    }
    pixels
}

/// Gives every pixel `ink`'s colour, its alpha times the ink's (as a
/// template image is drawn).
fn tint(pixels: &mut [u8], ink: Ink) {
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = u16::from(pixel[3]) * u16::from(ink.0[3]) / 255;
        pixel.copy_from_slice(&[ink.0[0], ink.0[1], ink.0[2], alpha as u8]);
    }
}

/// Erases the knob, with an anti-aliased edge.
fn clear_knob(pixels: &mut [u8], size: u32) {
    let unit = f64::from(size) / GRID;
    let (cx, cy, r) = (KNOB_CENTER.0 * unit, KNOB_CENTER.1 * unit, KNOB_CLEAR_R * unit);
    for (i, pixel) in pixels.chunks_exact_mut(4).enumerate() {
        let x = (i % size as usize) as f64 + 0.5;
        let y = (i / size as usize) as f64 + 0.5;
        let distance = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
        // 1 inside the circle, 0 outside, a ramp of one pixel across its edge.
        let inside = (r - distance + 0.5).clamp(0.0, 1.0);
        pixel[3] = (f64::from(pixel[3]) * (1.0 - inside)).round() as u8;
    }
}

/// Draws `top` over `bottom` (straight alpha, source over).
fn over(bottom: &mut [u8], top: &[u8]) {
    for (b, t) in bottom.chunks_exact_mut(4).zip(top.chunks_exact(4)) {
        let ta = f64::from(t[3]) / 255.0;
        let ba = f64::from(b[3]) / 255.0;
        let alpha = ta + ba * (1.0 - ta);
        if alpha <= 0.0 {
            b.copy_from_slice(&[0, 0, 0, 0]);
            continue;
        }
        for c in 0..3 {
            let value = (f64::from(t[c]) * ta + f64::from(b[c]) * ba * (1.0 - ta)) / alpha;
            b[c] = value.round() as u8;
        }
        b[3] = (alpha * 255.0).round() as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(size: u32) -> Vec<u8> {
        let index = SIZES.iter().position(|&s| s == size).unwrap();
        let image = tauri::image::Image::from_bytes(STRIPS[index]).unwrap();
        assert_eq!((image.width(), image.height()), (size * CELLS as u32, size), "strip of {size} px");
        image.rgba().to_vec()
    }

    fn alpha_at(pixels: &[u8], size: u32, x: u32, y: u32) -> u8 {
        pixels[((y * size + x) * 4 + 3) as usize]
    }

    fn coverage(pixels: &[u8]) -> u32 {
        pixels.chunks_exact(4).map(|p| u32::from(p[3])).sum()
    }

    #[test]
    fn windows_icon_sizes_follow_the_scale() {
        let sizes: Vec<u32> = [96, 120, 144, 168, 192, 240, 288, 384, 0].into_iter().map(size_for).collect();
        assert_eq!(sizes, [16, 20, 24, 32, 32, 40, 48, 48, 16]);
    }

    #[test]
    fn every_strip_has_its_thirteen_cells() {
        for size in SIZES {
            let strip = strip(size);
            for index in 0..CELLS {
                let pixels = cell(&strip, size, index);
                assert_eq!(pixels.len(), (size * size * 4) as usize);
                assert!(coverage(&pixels) > 0, "cell {index} of the {size} px strip is empty");
                assert!(pixels.chunks_exact(4).all(|p| p[..3] == [0, 0, 0] || p[3] == 0), "black glyphs");
            }
        }
    }

    #[test]
    fn the_volume_picks_its_cell() {
        let choice = |step| IconChoice { step, warning: false };
        assert_eq!(volume_cell(choice(None)), 0, "the fixed knob");
        assert_eq!(volume_cell(choice(Some(0))), 1);
        assert_eq!(volume_cell(choice(Some(5))), 6);
        assert_eq!(volume_cell(choice(Some(10))), 11);
        // More volume, more of the arc drawn solid: more ink, step by step.
        let strip = strip(32);
        let ink: Vec<u32> = (1..=11).map(|i| coverage(&cell(&strip, 32, i))).collect();
        assert!(ink.windows(2).all(|w| w[0] != w[1]), "each notch differs: {ink:?}");
        assert_ne!(cell(&strip, 32, 0), cell(&strip, 32, 11), "the fixed knob is not 100 %");
    }

    #[test]
    fn the_glyph_takes_the_taskbar_colour() {
        let strip = strip(16);
        let choice = IconChoice { step: Some(5), warning: false };
        let white = image(&strip, 16, choice, WHITE, ORANGE_ON_DARK);
        let black = image(&strip, 16, choice, BLACK, ORANGE_ON_LIGHT);
        assert!(white.chunks_exact(4).all(|p| p[3] == 0 || p[..3] == [255, 255, 255]));
        assert!(black.chunks_exact(4).all(|p| p[3] == 0 || p[..3] == [0, 0, 0]));
        assert_eq!(coverage(&white), coverage(&black), "same shape");
    }

    #[test]
    fn the_warning_replaces_the_knob_and_keeps_the_arc() {
        for size in SIZES {
            let strip = strip(size);
            let plain = image(&strip, size, IconChoice { step: Some(5), warning: false }, WHITE, ORANGE_ON_DARK);
            let warned = image(&strip, size, IconChoice { step: Some(5), warning: true }, WHITE, ORANGE_ON_DARK);
            let orange = warned.chunks_exact(4).filter(|p| p[3] > 128 && p[..3] == [0xFF, 0x9F, 0x0A]).count();
            assert!(orange > (size * size / 20) as usize, "{size} px: an orange sign ({orange} px)");
            // The arc's left end (bottom left, 3.12 13.28 on the grid) is still
            // there, in white.
            let unit = size as f64 / 16.0;
            let (x, y) = ((3.12 * unit) as u32, (13.28 * unit) as u32);
            assert!(alpha_at(&plain, size, x, y) > 0, "{size} px: the arc's end");
            assert_eq!(alpha_at(&warned, size, x, y), alpha_at(&plain, size, x, y), "{size} px: arc kept");
            // Around the sign, inside the arc, the knob is gone: nothing white.
            let white_inside = warned
                .chunks_exact(4)
                .enumerate()
                .filter(|(i, p)| {
                    let (px, py) = ((i % size as usize) as f64 + 0.5, (i / size as usize) as f64 + 0.5);
                    let d = ((px / unit - 8.0).powi(2) + (py / unit - 8.4).powi(2)).sqrt();
                    d < 5.0 && p[3] > 0 && p[..3] == [255, 255, 255]
                })
                .count();
            assert_eq!(white_inside, 0, "{size} px: the knob is cleared");
        }
    }

    #[test]
    fn over_blends_straight_colours() {
        let mut bottom = vec![255, 255, 255, 255, 0, 0, 0, 0];
        over(&mut bottom, &[255, 0, 0, 128, 255, 0, 0, 255]);
        assert_eq!(&bottom[..4], &[255, 127, 127, 255]);
        assert_eq!(&bottom[4..], &[255, 0, 0, 255]);
    }
}
