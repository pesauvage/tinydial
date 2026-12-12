//! Geometry and timing of the bubble (SPEC §5), shared by the platforms: the
//! platform measures the text and draws, this module decides the size of
//! the bubble, where each element goes, and how a line too long scrolls.
//! macOS uses [`MACOS`] (points), Windows [`WINDOWS`] (pixels at 100 %,
//! scaled by the screen's DPI): the same layout and the same scroll.

// Each platform uses its own metrics and placement.
#![allow(dead_code)]

/// Sizes of one platform's bubble. All lengths in points (pixels on Windows).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub pad_left: f64,
    pub pad_right: f64,
    /// Room for the icon; a wide glyph may run into [`Metrics::gap`].
    pub icon_box: f64,
    /// Between the icon and the text.
    pub gap: f64,
    /// Bubble height with 1, 2 and 3 lines.
    pub heights: [f64; 3],
    /// Largest corner radius: a capsule up to two lines, then this; or
    /// always this without [`Metrics::capsule`].
    pub max_radius: f64,
    /// macOS: a capsule up to two lines. Windows (Fluent): fixed corners.
    pub capsule: bool,
    /// Line of the title, a message, an error or the player's name.
    pub line: f64,
    /// Line of the artist, under the title.
    pub second_line: f64,
    /// Between the title and the artist.
    pub line_gap: f64,
    pub bar_height: f64,
    /// Between the player's name and the bar under it.
    pub bar_gap: f64,
    /// Room for « 100 % », right-aligned.
    pub percent_width: f64,
    /// Between the bar and the percentage.
    pub percent_gap: f64,
    /// Between the player's name and the percentage on its right.
    pub name_gap: f64,
    /// Width of the fade on the side where a line is cut.
    pub fade: f64,
}

/// macOS, from the validated mock-ups (D1): 15 pt + 20 pt of icon + 10 pt
/// on the left, 16 pt on the right, so 219 pt of text at 280 pt.
pub const MACOS: Metrics = Metrics {
    pad_left: 15.0,
    pad_right: 16.0,
    icon_box: 20.0,
    gap: 10.0,
    heights: [44.0, 56.0, 72.0],
    max_radius: 26.0,
    capsule: true,
    line: 16.0,
    second_line: 15.0,
    line_gap: 1.0,
    bar_height: 5.0,
    bar_gap: 6.0,
    percent_width: 34.0,
    percent_gap: 10.0,
    name_gap: 8.0,
    fade: 12.0,
};

/// Windows 11 (Fluent), from the validated mock-ups (D1, W-1): 14 px +
/// 18 px of icon + 12 px on the left, 16 px on the right, so 220 px of text
/// at 280 px. Segoe UI Variable: 14 px semibold on 18 px lines, the artist
/// and the player's name in 12 px on 16 px lines; 8 px corners.
pub const WINDOWS: Metrics = Metrics {
    pad_left: 14.0,
    pad_right: 16.0,
    icon_box: 18.0,
    gap: 12.0,
    heights: [48.0, 60.0, 78.0],
    max_radius: 8.0,
    capsule: false,
    line: 18.0,
    second_line: 16.0,
    line_gap: 1.0,
    bar_height: 4.0,
    bar_gap: 6.0,
    // « 100 % » in 13 px is about 36 px wide (34 px min. in the mock-ups).
    percent_width: 36.0,
    percent_gap: 12.0,
    name_gap: 8.0,
    fade: 12.0,
};

/// macOS: gap between the bubble and the notch, or the menu bar without one.
pub const MACOS_TOP_MARGIN: f64 = 6.0;

/// Windows: gap between the bubble and the taskbar (the work area's bottom),
/// where Windows 11 shows its own volume.
pub const WINDOWS_BOTTOM_MARGIN: f64 = 12.0;

/// Longest an error gets, in lines (cut with « … » beyond).
pub const ERROR_MAX_LINES: usize = 3;

/// Pause before and after a scroll, in seconds.
pub const SCROLL_PAUSE: f64 = 1.0;
/// A scroll takes at most this long: past it, the speed goes up.
pub const MAX_PASS: f64 = 5.0;
/// With « Reduce motion »: the text fades out, then back in at its end.
pub const REDUCED_FADE: f64 = 0.2;
/// A line scrolls only if it overflows by more than this (rounding).
const OVERFLOW_TOLERANCE: f64 = 0.5;

impl Metrics {
    /// Left edge of the text.
    pub fn text_x(&self) -> f64 {
        self.pad_left + self.icon_box + self.gap
    }

    /// Width of the text in a bubble `width` wide.
    pub fn text_width(&self, width: f64) -> f64 {
        width - self.text_x() - self.pad_right
    }

    /// Height of a bubble of `lines` lines (1 to 3).
    pub fn height(&self, lines: usize) -> f64 {
        self.heights[lines.clamp(1, 3) - 1]
    }

    /// A capsule up to two lines, 26 pt corners at three (macOS); always
    /// the same corners without a capsule (Windows).
    pub fn corner_radius(&self, height: f64) -> f64 {
        if !self.capsule || height > self.heights[1] {
            self.max_radius
        } else {
            height / 2.0
        }
    }
}

/// A rectangle measured from the top-left corner of the bubble.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Frame {
    fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self { x, y, width, height }
    }
}

/// The shape of a bubble.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Icon, bar, percentage.
    Volume,
    /// Icon; the player's name and the percentage, the bar under them.
    VolumeWithPlayer,
    /// Icon and one line: Play, Pause, a title without artist…
    Message,
    /// Icon; the title, the artist under it.
    Track,
    /// Warning icon and a text on this many lines (1 to 3).
    Error(usize),
}

/// Where everything goes in one bubble.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub width: f64,
    pub height: f64,
    pub corner_radius: f64,
    /// The icon is centred vertically in this box, aligned left.
    pub icon: Frame,
    /// Lines that scroll when they overflow: the message or the title, then
    /// the artist; or the player's name.
    pub lines: Vec<Frame>,
    pub bar: Option<Frame>,
    pub percent: Option<Frame>,
    /// The wrapped text of an error.
    pub error: Option<Frame>,
}

/// Lays out a bubble of `kind`, `width` wide.
pub fn layout(m: &Metrics, kind: Kind, width: f64) -> Layout {
    let lines_of = match kind {
        Kind::Volume | Kind::Message => 1,
        Kind::VolumeWithPlayer | Kind::Track => 2,
        Kind::Error(n) => n.clamp(1, ERROR_MAX_LINES),
    };
    let height = m.height(lines_of);
    let x = m.text_x();
    let text = m.text_width(width);
    let percent_x = width - m.pad_right - m.percent_width;
    let mut out = Layout {
        width,
        height,
        corner_radius: m.corner_radius(height),
        icon: Frame::new(m.pad_left, 0.0, m.icon_box, height),
        lines: Vec::new(),
        bar: None,
        percent: None,
        error: None,
    };
    match kind {
        Kind::Volume => {
            out.bar = Some(Frame::new(
                x,
                (height - m.bar_height) / 2.0,
                text - m.percent_gap - m.percent_width,
                m.bar_height,
            ));
            out.percent = Some(Frame::new(percent_x, (height - m.line) / 2.0, m.percent_width, m.line));
        }
        Kind::VolumeWithPlayer => {
            let top = (height - (m.line + m.bar_gap + m.bar_height)) / 2.0;
            out.lines.push(Frame::new(x, top, text - m.name_gap - m.percent_width, m.line));
            out.percent = Some(Frame::new(percent_x, top, m.percent_width, m.line));
            out.bar = Some(Frame::new(x, top + m.line + m.bar_gap, text, m.bar_height));
        }
        Kind::Message => out.lines.push(Frame::new(x, (height - m.line) / 2.0, text, m.line)),
        Kind::Track => {
            let top = (height - (m.line + m.line_gap + m.second_line)) / 2.0;
            out.lines.push(Frame::new(x, top, text, m.line));
            out.lines.push(Frame::new(x, top + m.line + m.line_gap, text, m.second_line));
        }
        Kind::Error(_) => {
            let block = lines_of as f64 * m.line;
            out.error = Some(Frame::new(x, (height - block) / 2.0, text, block));
        }
    }
    out
}

/// macOS: how far below the top of the screen the bubble's top edge goes,
/// given the notch's safe-area inset (0 without a notch) and the menu bar's
/// height (0 when it hides itself): under whichever reaches lower.
pub fn macos_top_offset(notch: f64, menu_bar: f64) -> f64 {
    notch.max(menu_bar).max(0.0) + MACOS_TOP_MARGIN
}

/// A rectangle of the screen in pixels: left, top, right, bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Windows: the top-left corner of a bubble `width` × `height` pixels, in
/// the middle of the work area (the screen without the taskbar), `margin`
/// pixels above its bottom (W-1). The taskbar may sit on any side
/// (Windows 10): the bubble stays at the bottom of what is left.
pub fn windows_origin(work: ScreenRect, width: i32, height: i32, margin: i32) -> (i32, i32) {
    let x = work.left + (work.right - work.left - width) / 2;
    let y = work.bottom - margin - height;
    (x, y.max(work.top))
}

/// How one line scrolls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineScroll {
    /// How far the text moves left, in points.
    pub distance: f64,
    /// How long it moves (with « Reduce motion »: how long it is faded).
    pub duration: f64,
    /// How long the fade on each side takes to appear or go: the time to
    /// move by [`Metrics::fade`], at most half the move.
    pub edge: f64,
}

/// The scroll of a bubble's lines (SPEC §5 *Défilement*): together, at the
/// same speed, once, after a pause; the shorter waits for the longer.
#[derive(Debug, Clone, PartialEq)]
pub struct ScrollPlan {
    /// One per line: `None` for a line that fits.
    pub lines: Vec<Option<LineScroll>>,
    /// Points per second, raised so that no move exceeds [`MAX_PASS`].
    pub speed: f64,
    pub reduce_motion: bool,
    /// From the start to the end of the last pause, in seconds.
    pub total: f64,
}

impl ScrollPlan {
    /// When the moves start, from the start of the plan.
    pub fn start(&self) -> f64 {
        SCROLL_PAUSE
    }

    /// How far `line`'s text is moved over the plan, as `(seconds, points)`
    /// keys, linear in between. With « Reduce motion », it jumps while
    /// faded out.
    pub fn shift(&self, line: &LineScroll) -> Vec<(f64, f64)> {
        let start = self.start();
        let (from, to) = if self.reduce_motion {
            let swap = start + REDUCED_FADE;
            (swap, swap)
        } else {
            (start, start + line.duration)
        };
        vec![(0.0, 0.0), (from, 0.0), (to, -line.distance), (self.total, -line.distance)]
    }

    /// Opacity of `strip` of `line` over the plan, as `(seconds, opacity)`
    /// keys, linear in between. The fade on the right shows first, both
    /// while the text moves, the one on the left at the end. With « Reduce
    /// motion », the text fades out, and back in at its end, fades swapped.
    pub fn opacity(&self, line: &LineScroll, strip: Strip) -> Vec<(f64, f64)> {
        let start = self.start();
        let total = self.total;
        if self.reduce_motion {
            let (before, after) = match strip {
                Strip::Left(level) => (1.0, level),
                Strip::Middle => (1.0, 1.0),
                Strip::Right(level) => (level, 1.0),
            };
            let swap = start + REDUCED_FADE;
            return vec![(0.0, before), (start, before), (swap, 0.0), (swap + REDUCED_FADE, after), (total, after)];
        }
        let end = start + line.duration;
        match strip {
            Strip::Left(level) => vec![(0.0, 1.0), (start, 1.0), (start + line.edge, level), (total, level)],
            Strip::Middle => vec![(0.0, 1.0), (total, 1.0)],
            Strip::Right(level) => vec![(0.0, level), (end - line.edge, level), (end, 1.0), (total, 1.0)],
        }
    }
}

/// The value at `t` of `(time, value)` keys, linear in between, held before
/// the first key and after the last.
pub fn value_at(keys: &[(f64, f64)], t: f64) -> f64 {
    let Some(&(first_t, first)) = keys.first() else { return 1.0 };
    if t <= first_t {
        return first;
    }
    for pair in keys.windows(2) {
        let ((t0, v0), (t1, v1)) = (pair[0], pair[1]);
        if t <= t1 {
            if t1 - t0 <= f64::EPSILON {
                return v1;
            }
            return v0 + (v1 - v0) * (t - t0) / (t1 - t0);
        }
    }
    keys.last().map_or(1.0, |&(_, v)| v)
}

/// Opacity of a line's text at three places, for a platform that draws the
/// fades as a gradient rather than strips (Windows): at its left edge, in
/// the middle, and at its right edge. The fades go linearly from an edge to
/// the middle over [`Metrics::fade`]. They match the strips' opacities
/// ([`ScrollPlan::opacity`]), which are linear in the strip's level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeOpacity {
    pub left: f64,
    pub middle: f64,
    pub right: f64,
}

impl EdgeOpacity {
    /// No fade.
    pub const NONE: EdgeOpacity = EdgeOpacity { left: 1.0, middle: 1.0, right: 1.0 };

    /// Before any scroll, in a line that overflows by `overflow` points.
    pub fn resting(overflow: f64) -> Self {
        EdgeOpacity {
            left: resting_opacity(Strip::Left(0.0), overflow),
            middle: 1.0,
            right: resting_opacity(Strip::Right(0.0), overflow),
        }
    }

    /// `seconds` into `plan`, for `line`.
    pub fn during(plan: &ScrollPlan, line: &LineScroll, seconds: f64) -> Self {
        let at = |strip| value_at(&plan.opacity(line, strip), seconds);
        EdgeOpacity { left: at(Strip::Left(0.0)), middle: at(Strip::Middle), right: at(Strip::Right(0.0)) }
    }
}

/// Width of a strip of the fades. A line is drawn as strips of its text,
/// each with its own opacity, rather than under a gradient mask: on macOS,
/// a mask turns the glass's vibrant text into plain grey.
pub const FADE_STRIP: f64 = 1.0;

/// A vertical strip of a line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Strip {
    /// In the fade on the left, with its opacity while the fade shows.
    Left(f64),
    /// Between the fades: always opaque.
    Middle,
    /// In the fade on the right, with its opacity while the fade shows.
    Right(f64),
}

/// Cuts a line `width` wide, with fades `fade` wide, into strips from left
/// to right, as `(x, width, strip)`. Always as many strips for one `fade`.
pub fn strips(width: f64, fade: f64) -> Vec<(f64, f64, Strip)> {
    let count = (fade / FADE_STRIP).round().max(1.0);
    let step = fade.min(width / 2.0) / count;
    let n = count as usize;
    // Clear at the edge, opaque inwards: each strip takes its middle's level.
    let level = |k: usize| (k as f64 + 0.5) / count;
    let left = (0..n).map(|k| (k as f64 * step, step, Strip::Left(level(k))));
    let middle = std::iter::once((count * step, width - 2.0 * count * step, Strip::Middle));
    let right = (0..n).rev().map(|k| (width - (k as f64 + 1.0) * step, step, Strip::Right(level(k))));
    left.chain(middle).chain(right).collect()
}

/// Opacity of `strip` before any scroll, in a line that overflows by
/// `overflow` points: the fade on the right shows if the text is cut.
pub fn resting_opacity(strip: Strip, overflow: f64) -> f64 {
    match strip {
        Strip::Right(level) if overflow > OVERFLOW_TOLERANCE => level,
        _ => 1.0,
    }
}

/// Plans the scroll of lines that overflow their frame by `overflows`
/// points (text width minus frame width). `None` if all lines fit.
pub fn plan_scroll(overflows: &[f64], speed: f64, fade: f64, reduce_motion: bool) -> Option<ScrollPlan> {
    let longest = overflows.iter().copied().fold(0.0, f64::max);
    if longest <= OVERFLOW_TOLERANCE {
        return None;
    }
    let speed = speed.max(longest / MAX_PASS);
    let lines = overflows
        .iter()
        .map(|&over| {
            (over > OVERFLOW_TOLERANCE).then(|| {
                let duration = if reduce_motion { 2.0 * REDUCED_FADE } else { over / speed };
                LineScroll { distance: over, duration, edge: (fade / speed).min(duration / 2.0) }
            })
        })
        .collect();
    let moving = if reduce_motion { 2.0 * REDUCED_FADE } else { longest / speed };
    Some(ScrollPlan { lines, speed, reduce_motion, total: SCROLL_PAUSE + moving + SCROLL_PAUSE })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn text_width_matches_the_mockups() {
        assert_eq!(MACOS.text_width(280.0), 219.0);
        assert_eq!(MACOS.text_width(260.0), 199.0);
        assert_eq!(MACOS.text_width(400.0), 339.0);
    }

    #[test]
    fn heights_and_corners() {
        assert_eq!(layout(&MACOS, Kind::Volume, 280.0).height, 44.0);
        assert_eq!(layout(&MACOS, Kind::Message, 280.0).height, 44.0);
        assert_eq!(layout(&MACOS, Kind::Track, 280.0).height, 56.0);
        assert_eq!(layout(&MACOS, Kind::VolumeWithPlayer, 280.0).height, 56.0);
        let errors: Vec<(f64, f64)> = (1..=4)
            .map(|n| layout(&MACOS, Kind::Error(n), 280.0))
            .map(|l| (l.height, l.corner_radius))
            .collect();
        assert_eq!(errors, [(44.0, 22.0), (56.0, 28.0), (72.0, 26.0), (72.0, 26.0)]);
    }

    #[test]
    fn every_bubble_has_the_same_width() {
        for kind in [Kind::Volume, Kind::VolumeWithPlayer, Kind::Message, Kind::Track, Kind::Error(3)] {
            assert_eq!(layout(&MACOS, kind, 300.0).width, 300.0);
        }
    }

    #[test]
    fn volume_bar_and_percent() {
        let l = layout(&MACOS, Kind::Volume, 280.0);
        assert_eq!(l.bar, Some(Frame::new(45.0, 19.5, 175.0, 5.0)));
        assert_eq!(l.percent, Some(Frame::new(230.0, 14.0, 34.0, 16.0)));
        assert!(l.lines.is_empty());

        let l = layout(&MACOS, Kind::VolumeWithPlayer, 280.0);
        assert_eq!(l.lines, [Frame::new(45.0, 14.5, 177.0, 16.0)]);
        assert_eq!(l.percent, Some(Frame::new(230.0, 14.5, 34.0, 16.0)));
        assert_eq!(l.bar, Some(Frame::new(45.0, 36.5, 219.0, 5.0)));
    }

    #[test]
    fn title_and_artist_are_centred_together() {
        let l = layout(&MACOS, Kind::Track, 280.0);
        assert_eq!(l.lines, [Frame::new(45.0, 12.0, 219.0, 16.0), Frame::new(45.0, 29.0, 219.0, 15.0)]);
        let l = layout(&MACOS, Kind::Message, 280.0);
        assert_eq!(l.lines, [Frame::new(45.0, 14.0, 219.0, 16.0)]);
    }

    #[test]
    fn error_text_is_centred() {
        assert_eq!(layout(&MACOS, Kind::Error(1), 280.0).error, Some(Frame::new(45.0, 14.0, 219.0, 16.0)));
        assert_eq!(layout(&MACOS, Kind::Error(3), 260.0).error, Some(Frame::new(45.0, 12.0, 199.0, 48.0)));
    }

    #[test]
    fn under_the_notch_or_the_menu_bar() {
        // MacBook with a notch: the safe area and the menu bar are as high.
        assert_eq!(macos_top_offset(37.0, 37.0), 43.0);
        // External screen: no notch, a 24 pt menu bar.
        assert_eq!(macos_top_offset(0.0, 24.0), 30.0);
        // Menu bar hidden (full screen, or « hide automatically »).
        assert_eq!(macos_top_offset(37.0, 0.0), 43.0, "still under the notch");
        assert_eq!(macos_top_offset(0.0, 0.0), 6.0);
    }

    #[test]
    fn windows_metrics_match_the_mockups() {
        assert_eq!(WINDOWS.text_width(280.0), 220.0, "L - 60 in the mock-ups");
        let heights: Vec<f64> = [Kind::Volume, Kind::Track, Kind::Error(3)]
            .into_iter()
            .map(|kind| layout(&WINDOWS, kind, 280.0).height)
            .collect();
        assert_eq!(heights, [48.0, 60.0, 78.0]);
        for kind in [Kind::Volume, Kind::Track, Kind::Error(2), Kind::Error(3)] {
            assert_eq!(layout(&WINDOWS, kind, 280.0).corner_radius, 8.0, "Fluent corners, {kind:?}");
        }
        let l = layout(&WINDOWS, Kind::Track, 280.0);
        assert_eq!(l.lines, [Frame::new(44.0, 12.5, 220.0, 18.0), Frame::new(44.0, 31.5, 220.0, 16.0)]);
        let l = layout(&WINDOWS, Kind::VolumeWithPlayer, 280.0);
        assert_eq!(l.lines, [Frame::new(44.0, 16.0, 176.0, 18.0)]);
        assert_eq!(l.bar, Some(Frame::new(44.0, 40.0, 220.0, 4.0)));
        let l = layout(&WINDOWS, Kind::Volume, 280.0);
        assert_eq!(l.bar, Some(Frame::new(44.0, 22.0, 172.0, 4.0)));
        assert_eq!(l.percent, Some(Frame::new(228.0, 15.0, 36.0, 18.0)));
        assert_eq!(layout(&WINDOWS, Kind::Error(3), 280.0).error, Some(Frame::new(44.0, 12.0, 220.0, 54.0)));
    }

    #[test]
    fn above_the_taskbar_in_the_middle() {
        // 1920 × 1080 at 100 %, a 48 px taskbar at the bottom (Windows 11).
        let work = ScreenRect { left: 0, top: 0, right: 1920, bottom: 1032 };
        assert_eq!(windows_origin(work, 280, 48, 12), (820, 972));
        // A second screen on the left, at 150 %, taskbar on the left (Windows 10).
        let work = ScreenRect { left: -2560 + 72, top: 0, right: 0, bottom: 1440 };
        assert_eq!(windows_origin(work, 420, 90, 18), (-1454, 1332));
        // Absurdly small work area: never above its top.
        let work = ScreenRect { left: 0, top: 100, right: 300, bottom: 120 };
        assert_eq!(windows_origin(work, 280, 48, 12).1, 100);
    }

    #[test]
    fn values_between_keys() {
        let keys = [(0.0, 1.0), (1.0, 1.0), (3.0, 0.0), (4.0, 0.0)];
        assert_eq!(value_at(&keys, -1.0), 1.0);
        assert_eq!(value_at(&keys, 0.5), 1.0);
        assert_eq!(value_at(&keys, 2.0), 0.5);
        assert_eq!(value_at(&keys, 9.0), 0.0);
        // A jump: two keys at the same time.
        let jump = [(0.0, 0.0), (1.2, 0.0), (1.2, -70.0), (2.4, -70.0)];
        assert_eq!(value_at(&jump, 1.2), 0.0);
        assert_eq!(value_at(&jump, 1.3), -70.0);
        assert_eq!(value_at(&[], 1.0), 1.0);
    }

    #[test]
    fn edge_opacities_follow_the_strips() {
        assert_eq!(EdgeOpacity::resting(40.0), EdgeOpacity { left: 1.0, middle: 1.0, right: 0.0 });
        assert_eq!(EdgeOpacity::resting(0.2), EdgeOpacity::NONE);
        let plan = plan_scroll(&[70.0], 35.0, 12.0, false).unwrap();
        let line = plan.lines[0].unwrap();
        let at = |t| EdgeOpacity::during(&plan, &line, t);
        assert_eq!(at(0.0), EdgeOpacity { left: 1.0, middle: 1.0, right: 0.0 }, "start shown, end cut");
        assert_eq!(at(2.0), EdgeOpacity { left: 0.0, middle: 1.0, right: 0.0 }, "both fades while moving");
        assert_eq!(at(4.0), EdgeOpacity { left: 0.0, middle: 1.0, right: 1.0 }, "end shown, start cut");
        // A strip's opacity is linear in its level: the gradient matches it.
        for t in [0.2, 1.1, 1.3, 2.9, 3.5] {
            let edges = at(t);
            for level in [0.25, 0.5, 0.75] {
                let strip = value_at(&plan.opacity(&line, Strip::Left(level)), t);
                assert!(close(strip, edges.left + (edges.middle - edges.left) * level), "left {level} at {t}");
                let strip = value_at(&plan.opacity(&line, Strip::Right(level)), t);
                assert!(close(strip, edges.right + (edges.middle - edges.right) * level), "right {level} at {t}");
            }
        }
        let reduced = plan_scroll(&[70.0], 35.0, 12.0, true).unwrap();
        let line = reduced.lines[0].unwrap();
        let mid = EdgeOpacity::during(&reduced, &line, 1.2);
        assert_eq!(mid.middle, 0.0, "the text is faded out while it jumps");
    }

    #[test]
    fn nothing_scrolls_when_everything_fits() {
        assert_eq!(plan_scroll(&[], 35.0, 12.0, false), None);
        assert_eq!(plan_scroll(&[0.0, -40.0], 35.0, 12.0, false), None);
        assert_eq!(plan_scroll(&[0.4], 35.0, 12.0, false), None, "rounding");
    }

    #[test]
    fn scrolls_at_the_set_speed_with_pauses() {
        let plan = plan_scroll(&[70.0], 35.0, 12.0, false).unwrap();
        assert_eq!(plan.speed, 35.0);
        let line = plan.lines[0].unwrap();
        assert!(close(line.duration, 2.0));
        assert!(close(line.edge, 12.0 / 35.0));
        assert!(close(plan.total, 4.0));
        assert_eq!(plan.start(), 1.0);
    }

    #[test]
    fn a_long_move_speeds_up_to_last_five_seconds() {
        let plan = plan_scroll(&[350.0], 35.0, 12.0, false).unwrap();
        assert!(close(plan.speed, 70.0));
        assert!(close(plan.lines[0].unwrap().duration, 5.0));
        assert!(close(plan.total, 7.0), "the longest a title bubble stays");
    }

    #[test]
    fn title_and_artist_move_at_the_same_speed() {
        let plan = plan_scroll(&[140.0, 35.0], 35.0, 12.0, false).unwrap();
        let (title, artist) = (plan.lines[0].unwrap(), plan.lines[1].unwrap());
        assert!(close(title.duration, 4.0));
        assert!(close(artist.duration, 1.0), "the shorter waits for the longer");
        assert!(close(plan.total, 6.0));

        let plan = plan_scroll(&[0.0, 50.0], 35.0, 12.0, false).unwrap();
        assert_eq!(plan.lines[0], None, "a line that fits stays");
        assert!(plan.lines[1].is_some());
    }

    #[test]
    fn a_short_move_fades_its_edges_over_half_of_it() {
        let plan = plan_scroll(&[6.0], 35.0, 12.0, false).unwrap();
        let line = plan.lines[0].unwrap();
        assert!(close(line.edge, line.duration / 2.0));
    }

    #[test]
    fn reduced_motion_fades_to_the_end_instead() {
        let plan = plan_scroll(&[350.0, 20.0], 35.0, 12.0, true).unwrap();
        assert!(plan.reduce_motion);
        for line in plan.lines.iter().flatten() {
            assert!(close(line.duration, 0.4));
        }
        assert_eq!(plan.lines[0].unwrap().distance, 350.0);
        assert!(close(plan.total, 2.4));
    }

    #[test]
    fn strips_cover_the_line_with_fades_at_both_ends() {
        let strips = strips(219.0, 12.0);
        assert_eq!(strips.len(), 25);
        let mut x = 0.0;
        for &(at, width, _) in &strips {
            assert!(close(at, x), "side by side");
            x += width;
        }
        assert!(close(x, 219.0));
        assert_eq!(strips[12], (12.0, 195.0, Strip::Middle));
        assert_eq!(strips[0], (0.0, 1.0, Strip::Left(0.5 / 12.0)), "nearly clear at the edge");
        assert_eq!(strips[11].2, Strip::Left(11.5 / 12.0));
        assert_eq!(strips[24], (218.0, 1.0, Strip::Right(0.5 / 12.0)));
        assert_eq!(strips[13].2, Strip::Right(11.5 / 12.0));
        assert_eq!(super::strips(400.0, 12.0).len(), 25, "the same strips at any width");
    }

    #[test]
    fn only_a_cut_line_shows_a_fade_at_rest() {
        let right = Strip::Right(0.25);
        assert_eq!(resting_opacity(right, 40.0), 0.25);
        assert_eq!(resting_opacity(right, 0.4), 1.0, "rounding");
        assert_eq!(resting_opacity(right, -10.0), 1.0);
        assert_eq!(resting_opacity(Strip::Left(0.25), 40.0), 1.0, "the start shows");
        assert_eq!(resting_opacity(Strip::Middle, 40.0), 1.0);
    }

    #[test]
    fn fades_follow_the_scroll() {
        let plan = plan_scroll(&[70.0], 35.0, 12.0, false).unwrap();
        let line = plan.lines[0].unwrap();
        let edge = 12.0 / 35.0;
        assert_eq!(plan.shift(&line), [(0.0, 0.0), (1.0, 0.0), (3.0, -70.0), (4.0, -70.0)]);
        assert_eq!(plan.opacity(&line, Strip::Middle), [(0.0, 1.0), (4.0, 1.0)]);
        assert_eq!(plan.opacity(&line, Strip::Left(0.5)), [(0.0, 1.0), (1.0, 1.0), (1.0 + edge, 0.5), (4.0, 0.5)]);
        assert_eq!(plan.opacity(&line, Strip::Right(0.5)), [(0.0, 0.5), (3.0 - edge, 0.5), (3.0, 1.0), (4.0, 1.0)]);
    }

    #[test]
    fn reduced_motion_swaps_the_fades_while_hidden() {
        let plan = plan_scroll(&[70.0], 35.0, 12.0, true).unwrap();
        let line = plan.lines[0].unwrap();
        assert_eq!(plan.shift(&line), [(0.0, 0.0), (1.2, 0.0), (1.2, -70.0), (2.4, -70.0)]);
        let keys = |strip| plan.opacity(&line, strip).into_iter().map(|(t, o)| ((t * 10.0).round() / 10.0, o)).collect::<Vec<_>>();
        assert_eq!(keys(Strip::Middle), [(0.0, 1.0), (1.0, 1.0), (1.2, 0.0), (1.4, 1.0), (2.4, 1.0)]);
        assert_eq!(keys(Strip::Left(0.5)), [(0.0, 1.0), (1.0, 1.0), (1.2, 0.0), (1.4, 0.5), (2.4, 0.5)]);
        assert_eq!(keys(Strip::Right(0.5)), [(0.0, 0.5), (1.0, 0.5), (1.2, 0.0), (1.4, 1.0), (2.4, 1.0)]);
    }
}
