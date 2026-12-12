//! macOS OSD: a borderless, non-activating `NSPanel` at the status-bar level.
//! It joins every Space, shows above full-screen apps and lets clicks
//! through. Its background is Liquid Glass (`NSGlassEffectView`), which
//! follows the system's appearance, transparency and contrast settings by
//! itself (checked on screen, D4): Tinydial sets no tint and draws no
//! background over it.
//!
//! Lines too long for the bubble scroll with Core Animation: each line is a
//! text layer in a clipping view whose layer is masked by a horizontal
//! gradient (the fades), and the text layer moves at a constant speed.
//! Nothing is redrawn while it moves. The window's alpha and its 4 pt drop
//! at entry are stepped by a timer, only while they run.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::time::Instant;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{msg_send, AllocAnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSBackingStoreType, NSColor, NSFont,
    NSFontAttributeName, NSGlassEffectView, NSGlassEffectViewStyle, NSImage, NSImageAlignment,
    NSImageScaling, NSImageSymbolConfiguration, NSImageView, NSLineBreakMode,
    NSAttributedStringNSExtendedStringDrawing, NSMenu, NSMenuItem, NSPanel, NSScreen,
    NSStringDrawingOptions, NSTextAlignment, NSTextField,
    NSView, NSWindow, NSWindowAnimationBehavior, NSWindowCollectionBehavior,
    NSWindowStyleMask, NSWorkspace,
};
use objc2_core_foundation::CFType;
use objc2_core_graphics::CGColor;
use objc2_foundation::{
    NSArray, NSAttributedString, NSDictionary, NSNumber, NSPoint, NSRect,
    NSRunLoop, NSRunLoopCommonModes, NSSize, NSString, NSTimer,
};
use objc2_quartz_core::{
    kCAAlignmentLeft, kCAFillModeForwards, kCAMediaTimingFunctionLinear, kCATruncationNone,
    CAKeyframeAnimation, CALayer, CAMediaTiming,
    CAMediaTimingFunction, CATextLayer, CATransaction,
};
use tracing::debug;

use super::layout::{self, Frame, Kind, ScrollPlan, Strip, MACOS};
use super::{is_current, OsdContent, OsdIcon, Style, ENTRY_SECS, EXIT_SECS, REDUCED_ENTRY_SECS};
use crate::messages;

/// The bubble drops this far as it appears, with a slight bounce. (The
/// mock-ups also grew it from 96 %: the glass view ignores its layer's
/// transform, so the entry is a fade and this drop.)
const ENTRY_DROP: f64 = 4.0;
/// `NSStatusWindowLevel`: above normal and floating windows.
const STATUS_WINDOW_LEVEL: isize = 25;
/// `NSFontWeight…` values.
const WEIGHT_REGULAR: f64 = 0.0;
const WEIGHT_MEDIUM: f64 = 0.23;
const WEIGHT_SEMIBOLD: f64 = 0.3;
/// Title, message, error.
const FONT_SIZE: f64 = 13.0;
/// Artist, player's name, percentage.
const SMALL_FONT_SIZE: f64 = 12.0;
const ICON_POINT_SIZE: f64 = 15.0;
/// About one key-repeat interval, so a held volume key moves the bar continuously.
const BAR_ANIMATION_SECS: f64 = 0.1;
/// Padding AppKit puts on each side of a label's text.
const LABEL_PADDING: f64 = 2.0;
/// Scrolling lines get this much room above and below for accents and
/// descenders (the fades are horizontal).
const CLIP_SLACK: f64 = 3.0;
/// Fade steps: one per frame at 60 Hz, only while a fade runs.
const FADE_STEP_SECS: f64 = 1.0 / 60.0;

/// A line that scrolls when it overflows. The text is Core Animation text
/// layers, so that all of it is drawn (AppKit draws a label only where it
/// shows at first: the end of a long title never appeared), one per strip
/// of the line ([`layout::strips`]): the fades are the strips' opacities.
///
/// In the glass, AppKit draws a label through a vibrancy filter on its
/// layer. The filter only renders like a native label over a single text
/// layer: a mask, a text drawn into an image, or several layers under one
/// filter turned the title into plain grey (measured on white: 71 against
/// 58 for a native label). So each strip takes its own copy of the filter
/// of an empty AppKit label of the line's colour.
struct Line {
    /// Clips the text.
    clip: Retained<NSView>,
    /// Empty, the size of the clip: AppKit sets its vibrancy filter.
    label: Retained<NSTextField>,
    strips: Vec<StripLayers>,
}

/// One strip of a [`Line`]: a window on the whole text, which moves behind
/// it to scroll. The window carries the vibrancy filter.
struct StripLayers {
    window: Retained<CALayer>,
    text: Retained<CATextLayer>,
    strip: Strip,
}

/// Colours resolved at each show, so that they follow light or dark and
/// the accent colour is read again.
struct Colors {
    /// Under the lines' vibrant appearance in the glass (what AppKit draws
    /// before its vibrancy filter).
    primary: Retained<CGColor>,
    secondary: Retained<CGColor>,
    /// Under the bubble's appearance (the bar is not vibrant).
    track: Retained<CGColor>,
    accent: Retained<CGColor>,
}

struct Osd {
    panel: Retained<NSPanel>,
    /// The Liquid Glass background, whose corners follow the height.
    glass: Retained<NSGlassEffectView>,
    /// Holds everything, inside the glass.
    content: Retained<NSView>,
    icon: Retained<NSImageView>,
    /// Volume bar: a view hosting two Core Animation layers (track and fill).
    /// The fill is animated by Core Animation so that a held key moves it
    /// smoothly; `NSProgressIndicator` lagged and AppKit's animator did nothing.
    bar: Retained<NSView>,
    track: Retained<CALayer>,
    fill: Retained<CALayer>,
    percent: Retained<NSTextField>,
    /// The message, title or player's name; then the artist.
    lines: [Line; 2],
    /// Errors, on up to three lines.
    error: Retained<NSTextField>,
    /// What the bubble shows: a new volume for the same player keeps its
    /// name's scroll going.
    shown: Option<(Kind, Vec<String>)>,
    /// The scroll in progress: when it started and how long it lasts.
    scroll: Option<(Instant, f64)>,
    /// The bubble currently shows the volume bar (animate only from a shown value).
    showing_volume: bool,
    /// Where the bubble rests; the entry drop ends there.
    origin: NSPoint,
    fade: Option<Fade>,
    /// Steps [`Osd::fade`]; runs only while a fade does.
    fade_timer: Option<Retained<NSTimer>>,
}

/// A change of the window's alpha in progress, stepped by a timer: a show
/// during a fade-out turns it around from the current alpha, and the panel
/// is only ordered out once fully faded.
struct Fade {
    from: f64,
    to: f64,
    started: Instant,
    seconds: f64,
    /// The entry's drop: the window starts this high above its place.
    drop: f64,
    /// For a fade-out: the show it ends. The panel is ordered out at the end
    /// only if no later show came.
    hides: Option<u64>,
}

thread_local! {
    // AppKit objects are main-thread only; the panel is created once and reused.
    static OSD: RefCell<Option<Osd>> = const { RefCell::new(None) };
}

/// Shows `content`; returns how many seconds its scroll still needs.
pub fn show(content: &OsdContent, style: &Style) -> f64 {
    let Some(mtm) = MainThreadMarker::new() else { return 0.0 };
    OSD.with(|cell| {
        let mut slot = cell.borrow_mut();
        let osd = slot.get_or_insert_with(|| Osd::new(mtm));
        osd.update(content, style, mtm)
    })
}

/// Fades the bubble out, unless a show for a later `generation` comes first.
pub fn hide(generation: u64) {
    OSD.with(|cell| {
        if let Some(osd) = cell.borrow_mut().as_mut() {
            osd.fade_out(generation);
        }
    });
}

/// What one update puts on screen.
struct Texts {
    kind: Kind,
    /// One per line used, in order.
    lines: Vec<String>,
}

impl Osd {
    fn new(mtm: MainThreadMarker) -> Self {
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(280.0, MACOS.heights[0]));
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            frame,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setFloatingPanel(true);
        panel.setHidesOnDeactivate(false);
        panel.setLevel(STATUS_WINDOW_LEVEL);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        panel.setIgnoresMouseEvents(true);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(true);
        // No system ordering animation: after an `orderOut`, it delayed the
        // next appearance by about 0.2 s and swallowed its fade-in.
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);

        let content = NSView::new(mtm);
        // Layer-backed views animate on the render server (bar, scroll).
        content.setWantsLayer(true);
        let glass = NSGlassEffectView::new(mtm);
        glass.setStyle(NSGlassEffectViewStyle::Regular);
        glass.setContentView(Some(&content));
        panel.setContentView(Some(&glass));

        let icon = NSImageView::new(mtm);
        icon.setImageAlignment(NSImageAlignment::AlignLeft);
        icon.setImageScaling(NSImageScaling::ScaleNone);
        icon.setSymbolConfiguration(Some(
            &NSImageSymbolConfiguration::configurationWithPointSize_weight(ICON_POINT_SIZE, WEIGHT_MEDIUM),
        ));
        content.addSubview(&icon);

        let bar = NSView::new(mtm);
        bar.setWantsLayer(true);
        content.addSubview(&bar);
        let track = CALayer::new();
        track.setCornerRadius(MACOS.bar_height / 2.0);
        let fill = CALayer::new();
        fill.setCornerRadius(MACOS.bar_height / 2.0);
        if let Some(host) = bar.layer() {
            host.addSublayer(&track);
            host.addSublayer(&fill);
        }

        let percent = label(mtm, &NSFont::monospacedDigitSystemFontOfSize_weight(SMALL_FONT_SIZE, WEIGHT_MEDIUM));
        percent.setTextColor(Some(&NSColor::secondaryLabelColor()));
        percent.setAlignment(NSTextAlignment::Right);
        content.addSubview(&percent);

        let lines = [Line::new(mtm, &content), Line::new(mtm, &content)];

        let error = NSTextField::wrappingLabelWithString(&NSString::from_str(""), mtm);
        error.setFont(Some(&font(FONT_SIZE, WEIGHT_MEDIUM)));
        error.setTextColor(Some(&NSColor::labelColor()));
        error.setSelectable(false);
        error.setMaximumNumberOfLines(layout::ERROR_MAX_LINES as isize);
        if let Some(cell) = error.cell() {
            cell.setTruncatesLastVisibleLine(true);
        }
        content.addSubview(&error);

        Self {
            panel,
            glass,
            content,
            icon,
            bar,
            track,
            fill,
            percent,
            lines,
            error,
            shown: None,
            scroll: None,
            showing_volume: false,
            origin: NSPoint::new(0.0, 0.0),
            fade: None,
            fade_timer: None,
        }
    }

    fn update(&mut self, content: &OsdContent, style: &Style, mtm: MainThreadMarker) -> f64 {
        let texts = self.texts(content, style);
        let layout = layout::layout(&MACOS, texts.kind, style.width);
        let height = layout.height;
        let visible = self.panel.isVisible();
        // A new volume keeps the player's name scrolling; anything else
        // starts again.
        let same = self.shown.as_ref().is_some_and(|(kind, lines)| *kind == texts.kind && *lines == texts.lines);
        let keep_scroll = visible && same && texts.kind == Kind::VolumeWithPlayer;

        let (symbol_name, tint) = match content {
            OsdContent::Volume { percent, .. } => (volume_symbol(*percent), NSColor::labelColor()),
            OsdContent::Message { icon, .. } | OsdContent::Track { icon, .. } => {
                (message_symbol(*icon), NSColor::labelColor())
            }
            OsdContent::Error(_) => ("exclamationmark.triangle.fill", NSColor::systemOrangeColor()),
        };
        self.icon.setImage(symbol(symbol_name).as_deref());
        self.icon.setContentTintColor(Some(&tint));
        let icon_frame = Frame { width: layout.icon.width + MACOS.gap - 2.0, ..layout.icon };
        self.icon.setFrame(to_rect(&icon_frame, height));

        let colors = self.colors();
        let scale = self.panel.backingScaleFactor();
        let mut overflows = Vec::new();
        for (index, line) in self.lines.iter().enumerate() {
            match (texts.lines.get(index), layout.lines.get(index)) {
                (Some(text), Some(frame)) => {
                    let (size, weight, secondary) = line_style(texts.kind, index);
                    // The empty label's colour sets its vibrancy in the glass.
                    let color = if secondary { NSColor::secondaryLabelColor() } else { NSColor::labelColor() };
                    line.label.setTextColor(Some(&color));
                    let color = if secondary { &colors.secondary } else { &colors.primary };
                    let style = TextStyle { font: font(size, weight), color, scale };
                    overflows.push(line.set(text, &style, frame, height, keep_scroll));
                }
                _ => line.clear(),
            }
        }

        match (content, layout.bar) {
            (OsdContent::Volume { percent, .. }, Some(bar)) => {
                let percent = (*percent).min(100);
                self.set_bar(&bar, height, percent, &colors);
                self.percent.setStringValue(&NSString::from_str(&messages::percent(percent)));
                if let Some(frame) = layout.percent {
                    self.percent.setFrame(label_rect(&frame, height, &self.percent));
                }
                self.percent.setHidden(false);
            }
            _ => {
                self.bar.setHidden(true);
                self.showing_volume = false;
                self.percent.setHidden(true);
            }
        }
        match (content, layout.error) {
            (OsdContent::Error(text), Some(frame)) => {
                self.error.setStringValue(&NSString::from_str(text));
                self.error.setFrame(to_rect(&widened(&frame), height));
                self.error.setHidden(false);
            }
            _ => self.error.setHidden(true),
        }

        let remaining = if keep_scroll {
            self.scroll.map_or(0.0, |(started, total)| total - started.elapsed().as_secs_f64())
        } else {
            let plan = layout::plan_scroll(&overflows, style.scroll_speed, MACOS.fade, reduce_motion());
            self.start_scroll(plan.as_ref());
            plan.map_or(0.0, |plan| plan.total)
        };
        if !keep_scroll {
            debug!("osd: {:?} {:.0}×{:.0}, overflows {overflows:?}, scroll {remaining:.2} s", texts.kind, layout.width, height);
        }
        self.shown = Some((texts.kind, texts.lines));
        self.glass.setCornerRadius(layout.corner_radius);
        self.present(bubble_frame(layout.width, height, mtm));
        remaining.max(0.0)
    }

    /// The kind of bubble and its lines, with the style's options.
    fn texts(&self, content: &OsdContent, style: &Style) -> Texts {
        match content {
            OsdContent::Volume { player, .. } if style.show_player && !player.is_empty() => {
                Texts { kind: Kind::VolumeWithPlayer, lines: vec![player.clone()] }
            }
            OsdContent::Volume { .. } => Texts { kind: Kind::Volume, lines: vec![] },
            OsdContent::Message { text, .. } => Texts { kind: Kind::Message, lines: vec![text.clone()] },
            OsdContent::Track { title, artist: Some(artist), .. } => {
                Texts { kind: Kind::Track, lines: vec![title.clone(), artist.clone()] }
            }
            OsdContent::Track { title, artist: None, .. } => Texts { kind: Kind::Message, lines: vec![title.clone()] },
            OsdContent::Error(text) => {
                let lines = wrapped_lines(text, MACOS.text_width(style.width));
                Texts { kind: Kind::Error(lines.clamp(1, layout::ERROR_MAX_LINES)), lines: vec![] }
            }
        }
    }

    /// Starts the scroll of the lines that overflow, from now; stops it
    /// without a plan.
    fn start_scroll(&mut self, plan: Option<&ScrollPlan>) {
        let Some(plan) = plan else {
            self.scroll = None;
            return;
        };
        for (line, scroll) in self.lines.iter().zip(&plan.lines) {
            if let Some(scroll) = scroll {
                line.animate(plan, scroll);
            }
        }
        self.scroll = Some((Instant::now(), plan.total));
    }

    fn set_bar(&mut self, frame: &Frame, height: f64, percent: u8, colors: &Colors) {
        self.bar.setFrame(to_rect(frame, height));
        self.bar.setHidden(false);

        // Track and colours never animate.
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        let origin = NSPoint::new(0.0, 0.0);
        self.track.setFrame(NSRect::new(origin, NSSize::new(frame.width, frame.height)));
        self.track.setBackgroundColor(Some(&colors.track));
        self.fill.setBackgroundColor(Some(&colors.accent));
        CATransaction::commit();

        // Each change starts from where the fill is on screen, at a constant
        // speed, so successive key repeats chain into one continuous movement.
        let animate = self.showing_volume && self.panel.isVisible() && !reduce_motion();
        CATransaction::begin();
        if animate {
            CATransaction::setAnimationDuration(BAR_ANIMATION_SECS);
            let linear = CAMediaTimingFunction::functionWithName(unsafe { kCAMediaTimingFunctionLinear });
            CATransaction::setAnimationTimingFunction(Some(&linear));
        } else {
            CATransaction::setDisableActions(true);
        }
        let fill_width = frame.width * f64::from(percent) / 100.0;
        self.fill.setFrame(NSRect::new(origin, NSSize::new(fill_width, frame.height)));
        CATransaction::commit();
        self.showing_volume = true;
    }

    /// Dynamic colours, resolved under the right appearance (resolved
    /// outside it, the bar stayed black in dark mode).
    fn colors(&self) -> Colors {
        let (primary, secondary) = resolved(&self.lines[0].label.effectiveAppearance(), || {
            (NSColor::labelColor().CGColor(), NSColor::secondaryLabelColor().CGColor())
        });
        let (track, accent) = resolved(&self.content.effectiveAppearance(), || {
            (NSColor::tertiaryLabelColor().CGColor(), NSColor::controlAccentColor().CGColor())
        });
        Colors { primary, secondary, track, accent }
    }

    /// Puts the bubble on screen at `frame`, with the entry animation if it
    /// was hidden, or fading back in if it was fading out.
    fn present(&mut self, frame: NSRect) {
        let visible = self.panel.isVisible();
        let reduce = reduce_motion();
        self.origin = frame.origin;
        let entering = !visible;
        let drop = if entering && !reduce { ENTRY_DROP } else { 0.0 };
        let placed = NSRect::new(NSPoint::new(frame.origin.x, frame.origin.y + drop), frame.size);
        // Resizing redraws the whole bubble: only do it when the frame changes.
        if entering || self.panel.frame().size != frame.size {
            self.panel.setFrame_display(placed, true);
            // The shadow follows the window's opaque shape, which changes with its size.
            self.panel.invalidateShadow();
        } else if self.fade.as_ref().is_none_or(|fade| fade.drop == 0.0) {
            self.panel.setFrameOrigin(frame.origin);
        }
        if entering {
            self.panel.setAlphaValue(0.0);
        }
        self.panel.orderFrontRegardless();

        if entering {
            let seconds = if reduce { REDUCED_ENTRY_SECS } else { ENTRY_SECS };
            self.start_fade(1.0, seconds, drop, None);
            return;
        }
        let fading_in = self.fade.as_ref().is_some_and(|fade| fade.to >= 1.0);
        if !fading_in && self.panel.alphaValue() < 1.0 {
            // From the current alpha: an interrupted fade-out comes back smoothly.
            self.start_fade(1.0, if reduce { REDUCED_ENTRY_SECS } else { ENTRY_SECS }, 0.0, None);
        }
    }

    fn fade_out(&mut self, generation: u64) {
        if !self.panel.isVisible() {
            return;
        }
        self.start_fade(0.0, EXIT_SECS, 0.0, Some(generation));
    }

    fn start_fade(&mut self, to: f64, seconds: f64, drop: f64, hides: Option<u64>) {
        self.fade = Some(Fade { from: self.panel.alphaValue(), to, started: Instant::now(), seconds, drop, hides });
        if self.fade_timer.is_none() {
            self.fade_timer = Some(start_fade_timer());
        }
    }

    /// One frame of the fade, and of the entry's drop.
    fn step_fade(&mut self) {
        let Some(fade) = &self.fade else {
            self.stop_fade();
            return;
        };
        let t = (fade.started.elapsed().as_secs_f64() / fade.seconds).min(1.0);
        // The entry reaches full opacity early, like the mock-ups; the exit
        // eases out.
        let alpha = if fade.to >= 1.0 { (t * 1.7).min(1.0) } else { t * (2.0 - t) };
        self.panel.setAlphaValue(fade.from + (fade.to - fade.from) * alpha);
        if fade.drop > 0.0 {
            let y = self.origin.y + fade.drop * (1.0 - ease_out_back(t));
            self.panel.setFrameOrigin(NSPoint::new(self.origin.x, y));
        }
        if t < 1.0 {
            return;
        }
        let hides = fade.hides;
        self.stop_fade();
        if hides.is_some_and(is_current) {
            self.panel.orderOut(None);
            for line in &self.lines {
                line.clear();
            }
        }
    }

    fn stop_fade(&mut self) {
        self.fade = None;
        if let Some(timer) = self.fade_timer.take() {
            timer.invalidate();
        }
    }
}

impl Line {
    fn new(mtm: MainThreadMarker, parent: &NSView) -> Self {
        let clip = NSView::new(mtm);
        clip.setWantsLayer(true);
        let label = label(mtm, &font(FONT_SIZE, WEIGHT_SEMIBOLD));
        label.setWantsLayer(true);
        clip.addSubview(&label);
        parent.addSubview(&clip);
        // As many strips at any width: placed at each show.
        let strips = layout::strips(MACOS.text_width(f64::from(crate::config::OSD_WIDTH_MIN)), MACOS.fade)
            .into_iter()
            .map(|(_, _, strip)| {
                let window = CALayer::new();
                window.setMasksToBounds(true);
                let text = CATextLayer::new();
                text.setAlignmentMode(unsafe { kCAAlignmentLeft });
                text.setTruncationMode(unsafe { kCATruncationNone });
                text.setWrapped(false);
                window.addSublayer(&text);
                if let Some(layer) = clip.layer() {
                    layer.addSublayer(&window);
                }
                StripLayers { window, text, strip }
            })
            .collect();
        if let Some(layer) = clip.layer() {
            layer.setMasksToBounds(true);
        }
        Self { clip, label, strips }
    }

    /// Shows `text` in `frame` (top-left based, in a bubble `height` high).
    /// Returns by how much it overflows. With `keep`, the scroll goes on.
    fn set(&self, text: &str, style: &TextStyle<'_>, frame: &Frame, height: f64, keep: bool) -> f64 {
        let clip = Frame { y: frame.y - CLIP_SLACK, height: frame.height + 2.0 * CLIP_SLACK, ..*frame };
        self.clip.setFrame(to_rect(&clip, height));
        self.clip.setHidden(false);
        self.label.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(clip.width, clip.height)));

        // Layers outside AppKit's views animate every change by default.
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        if !keep {
            self.stop();
        }
        let string = NSString::from_str(text);
        // SAFETY: NSFont is toll-free bridged with CTFont.
        let font: &CFType = unsafe { &*(Retained::as_ptr(&style.font).cast::<CFType>()) };
        for layers in &self.strips {
            let text = &layers.text;
            if !keep {
                unsafe { text.setString(Some(&string)) };
            }
            unsafe { text.setFont(Some(font)) };
            text.setFontSize(style.font.pointSize());
            text.setForegroundColor(Some(style.color));
            text.setContentsScale(style.scale);
        }
        let size = self.strips.first().map_or(NSSize::new(0.0, 0.0), |layers| layers.text.preferredFrameSize());
        let overflow = size.width - frame.width;
        // Wide enough for the whole text, centred on the line.
        let size = NSSize::new(size.width.max(frame.width), size.height);
        let y = (clip.height - size.height) / 2.0;
        // The label's vibrancy, set by AppKit for its colour and appearance.
        // AppKit updates it when the window displays: without that first, a
        // line that just changed colour (player's name, then title) took the
        // old one.
        if let Some(window) = self.label.window() {
            window.displayIfNeeded();
        }
        let filter = self.label.layer().and_then(|layer| layer.compositingFilter());
        for (layers, (x, width, strip)) in self.strips.iter().zip(layout::strips(clip.width, MACOS.fade)) {
            layers.window.setFrame(NSRect::new(NSPoint::new(x, 0.0), NSSize::new(width, clip.height)));
            // SAFETY: a compositing filter (a CAFilter or a filter's name)
            // supports NSCopying; each layer gets its own copy.
            let filter: Option<Retained<AnyObject>> = filter.as_ref().map(|filter| unsafe { msg_send![&**filter, copy] });
            unsafe { layers.window.setCompositingFilter(filter.as_deref()) };
            layers.text.setFrame(NSRect::new(NSPoint::new(-x, y), size));
            if !keep {
                layers.text.setOpacity(layout::resting_opacity(strip, overflow) as f32);
            }
        }
        CATransaction::commit();
        overflow
    }

    /// Moves the text by the plan, and its fades with it (see
    /// [`ScrollPlan::opacity`]).
    fn animate(&self, plan: &ScrollPlan, scroll: &layout::LineScroll) {
        let total = plan.total;
        let at = |keys: Vec<(f64, f64)>| keys.into_iter().map(|(t, v)| (t / total, v)).collect::<Vec<_>>();
        let moves = keyframes("transform.translation.x", &at(plan.shift(scroll)), total);
        for layers in &self.strips {
            let fade = keyframes("opacity", &at(plan.opacity(scroll, layers.strip)), total);
            layers.text.addAnimation_forKey(&moves, Some(&NSString::from_str("scroll")));
            layers.text.addAnimation_forKey(&fade, Some(&NSString::from_str("fade")));
        }
    }

    fn stop(&self) {
        for layers in &self.strips {
            layers.text.removeAllAnimations();
        }
    }

    /// Hides the line and lets its text go (each strip keeps a drawing of
    /// it: a few megabytes for long titles).
    fn clear(&self) {
        self.stop();
        self.clip.setHidden(true);
        for layers in &self.strips {
            unsafe { layers.text.setString(None) };
        }
    }
}

/// How a line's text looks.
struct TextStyle<'a> {
    font: Retained<NSFont>,
    color: &'a CGColor,
    /// The screen's backing scale, for sharp text.
    scale: f64,
}

/// Size, weight and colour (secondary or not) of line `index` in a bubble
/// of `kind`.
fn line_style(kind: Kind, index: usize) -> (f64, f64, bool) {
    match (kind, index) {
        (Kind::VolumeWithPlayer, _) => (SMALL_FONT_SIZE, WEIGHT_MEDIUM, true),
        (_, 0) => (FONT_SIZE, WEIGHT_SEMIBOLD, false),
        _ => (SMALL_FONT_SIZE, WEIGHT_REGULAR, true),
    }
}

/// `make`'s result, computed with `appearance` as the drawing appearance.
fn resolved<T>(appearance: &NSAppearance, make: impl Fn() -> T) -> T {
    let out = RefCell::new(None);
    let block = RcBlock::new(|| *out.borrow_mut() = Some(make()));
    appearance.performAsCurrentDrawingAppearance(&block);
    drop(block);
    out.into_inner().unwrap_or_else(&make)
}

/// A keyframe animation of numbers, `(time 0–1, value)`, over `total`
/// seconds, linear between keys, kept at its end.
fn keyframes(key: &str, keys: &[(f64, f64)], total: f64) -> Retained<CAKeyframeAnimation> {
    let (times, values): (Vec<f64>, Vec<f64>) = keys.iter().copied().unzip();
    let values: Vec<Retained<NSNumber>> = values.into_iter().map(NSNumber::new_f64).collect();
    let values: Vec<&AnyObject> = values.iter().map(|v| v.as_ref()).collect();
    timed_animation(key, &times, &NSArray::from_slice(&values), total)
}

fn timed_animation(key: &str, times: &[f64], values: &NSArray, total: f64) -> Retained<CAKeyframeAnimation> {
    let animation = CAKeyframeAnimation::animationWithKeyPath(Some(&NSString::from_str(key)));
    unsafe { animation.setValues(Some(values)) };
    animation.setKeyTimes(Some(&numbers(times)));
    animation.setDuration(total);
    animation.setFillMode(unsafe { kCAFillModeForwards });
    animation.setRemovedOnCompletion(false);
    animation
}

fn numbers(values: &[f64]) -> Retained<NSArray<NSNumber>> {
    let numbers: Vec<Retained<NSNumber>> = values.iter().map(|&v| NSNumber::new_f64(v)).collect();
    NSArray::from_retained_slice(&numbers)
}

/// Overshoots a little before settling: the entry's bounce.
fn ease_out_back(t: f64) -> f64 {
    const C1: f64 = 1.25;
    const C3: f64 = C1 + 1.0;
    1.0 + C3 * (t - 1.0).powi(3) + C1 * (t - 1.0).powi(2)
}

fn label(mtm: MainThreadMarker, font: &NSFont) -> Retained<NSTextField> {
    let label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
    label.setFont(Some(font));
    label.setTextColor(Some(&NSColor::labelColor()));
    label.setLineBreakMode(NSLineBreakMode::ByClipping);
    label
}

fn font(size: f64, weight: f64) -> Retained<NSFont> {
    NSFont::systemFontOfSize_weight(size, weight)
}

/// A label's frame for a text box: AppKit pads the text by 2 pt on each side.
fn widened(frame: &Frame) -> Frame {
    Frame { x: frame.x - LABEL_PADDING, width: frame.width + 2.0 * LABEL_PADDING, ..*frame }
}

/// A one-line label in `frame`, centred vertically.
fn label_rect(frame: &Frame, height: f64, label: &NSTextField) -> NSRect {
    let line = label.fittingSize().height;
    to_rect(&Frame { y: frame.y + (frame.height - line) / 2.0, height: line, ..widened(frame) }, height)
}

/// A top-left based frame as an AppKit rectangle in a bubble `height` high.
fn to_rect(frame: &Frame, height: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(frame.x, height - frame.y - frame.height),
        NSSize::new(frame.width, frame.height),
    )
}

/// How many lines `text` takes in the error's font, `width` points wide.
/// Uses AppKit's text layout, which is safe off the main thread.
pub(crate) fn wrapped_lines(text: &str, width: f64) -> usize {
    let font = font(FONT_SIZE, WEIGHT_MEDIUM);
    let measure = |text: &str| {
        let key: &NSString = unsafe { NSFontAttributeName };
        let attributes = NSDictionary::<NSString, AnyObject>::from_slices(&[key], &[font.as_ref()]);
        let string = unsafe {
            NSAttributedString::initWithString_attributes(
                NSAttributedString::alloc(),
                &NSString::from_str(text),
                Some(&attributes),
            )
        };
        string
            .boundingRectWithSize_options_context(
                NSSize::new(width, 10_000.0),
                NSStringDrawingOptions::UsesLineFragmentOrigin,
                None,
            )
            .size
            .height
    };
    let line = measure("A");
    if line <= 0.0 {
        return 1;
    }
    ((measure(text) / line).round() as usize).max(1)
}

/// Repeating timer on the main run loop that steps the fade.
fn start_fade_timer() -> Retained<NSTimer> {
    let step = RcBlock::new(|_timer: NonNull<NSTimer>| {
        OSD.with(|cell| {
            // Skips a frame rather than panic if the OSD is being updated.
            if let Ok(mut slot) = cell.try_borrow_mut() {
                if let Some(osd) = slot.as_mut() {
                    osd.step_fade();
                }
            }
        });
    });
    // SAFETY: the timer is only added to the main run loop, so the block runs
    // on the main thread, where the OSD lives.
    let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(FADE_STEP_SECS, true, &step) };
    // Common modes: the fade goes on while the tray menu is open.
    unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
    timer
}

/// System Settings → Accessibility → Display → Reduce motion. Read at each
/// show, so a change applies to the next bubble.
fn reduce_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// Top centre of the screen where macOS shows its own volume bubble, 6 pt
/// under the notch, or under the menu bar without one
/// ([`layout::macos_top_offset`]). That screen is `NSScreen.mainScreen`: the
/// screen of the window that receives keyboard events, whichever app owns
/// it, and on the Desktop the screen last clicked; not the mouse's (SPEC §5,
/// D6). Tinydial, never active itself, still reads it live.
fn bubble_frame(width: f64, height: f64, mtm: MainThreadMarker) -> NSRect {
    let screen = NSScreen::mainScreen(mtm).or_else(|| NSScreen::screens(mtm).firstObject());
    let Some(screen) = screen else {
        return NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height));
    };
    let frame = screen.frame();
    debug!(
        "osd: on the screen at ({:.0}, {:.0}), {:.0}×{:.0}",
        frame.origin.x, frame.origin.y, frame.size.width, frame.size.height
    );
    let top = frame.origin.y + frame.size.height;
    let notch = screen.safeAreaInsets().top;
    let visible = screen.visibleFrame();
    let menu_bar = top - (visible.origin.y + visible.size.height);
    let offset = layout::macos_top_offset(notch, menu_bar);
    NSRect::new(
        NSPoint::new(
            (frame.origin.x + (frame.size.width - width) / 2.0).round(),
            (top - offset - height).round(),
        ),
        NSSize::new(width, height),
    )
}

fn symbol(name: &str) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
}

/// Discrete glyphs, shown left-aligned and unscaled: the speaker stays put
/// and the waves appear one by one. (A variable symbol would grey out the
/// inactive waves instead of hiding them.)
fn volume_symbol(percent: u8) -> &'static str {
    match percent {
        0 => "speaker.fill",
        1..=33 => "speaker.wave.1.fill",
        34..=66 => "speaker.wave.2.fill",
        _ => "speaker.wave.3.fill",
    }
}

fn message_symbol(icon: OsdIcon) -> &'static str {
    match icon {
        OsdIcon::Play => "play.fill",
        OsdIcon::Pause => "pause.fill",
        OsdIcon::Next => "forward.fill",
        OsdIcon::Previous => "backward.fill",
        OsdIcon::Muted => "speaker.slash.fill",
        OsdIcon::Shuffle => "shuffle",
        OsdIcon::Repeat => "repeat",
        OsdIcon::Update => "arrow.down.circle",
    }
}

// ---- `--osd-remote` (dev): known backgrounds and a system reference ----

thread_local! {
    static BACKDROP: RefCell<Option<Retained<NSWindow>>> = const { RefCell::new(None) };
}

/// Forces the bubble light (`Some(false)`), dark (`Some(true)`), or back to
/// the system appearance (`None`). Only to compare: the bubble follows the
/// system.
pub fn remote_appearance(dark: Option<bool>) {
    OSD.with(|cell| {
        if let Some(osd) = cell.borrow().as_ref() {
            let appearance = dark.and_then(|dark| {
                NSAppearance::appearanceNamed(unsafe {
                    if dark { NSAppearanceNameDarkAqua } else { NSAppearanceNameAqua }
                })
            });
            osd.panel.setAppearance(appearance.as_deref());
        }
    });
}

/// A band under the bubble, as a known background: `white`, `black`, an
/// image file, or `none` to remove it. It covers the top 150 pt of the
/// screen, 1000 pt wide, and lets clicks through.
pub fn remote_backdrop(kind: &str) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    BACKDROP.with(|cell| {
        if let Some(old) = cell.borrow_mut().take() {
            old.orderOut(None);
        }
        if kind == "none" {
            return;
        }
        let Some(screen) = NSScreen::mainScreen(mtm) else { return };
        let frame = screen.frame();
        let size = NSSize::new(1000.0, 150.0);
        let rect = NSRect::new(
            NSPoint::new(
                frame.origin.x + (frame.size.width - size.width) / 2.0,
                frame.origin.y + frame.size.height - size.height,
            ),
            size,
        );
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setLevel(3); // floating: above apps, under the bubble
        window.setIgnoresMouseEvents(true);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        match kind {
            "white" => window.setBackgroundColor(Some(&NSColor::whiteColor())),
            "black" => window.setBackgroundColor(Some(&NSColor::blackColor())),
            path => {
                let image = NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(path));
                let view = NSImageView::new(mtm);
                view.setImage(image.as_deref());
                view.setImageScaling(NSImageScaling::ScaleAxesIndependently);
                window.setContentView(Some(&view));
            }
        }
        window.orderFrontRegardless();
        *cell.borrow_mut() = Some(window);
    });
}

/// Pops a system menu next to the bubble for `seconds`, as a reference of
/// the system's glass. Blocks the main thread meanwhile (menu tracking).
pub fn remote_menu(seconds: f64) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    for title in ["Menu système de référence", "Deuxième élément", "Troisième élément"] {
        let item = NSMenuItem::new(mtm);
        item.setTitle(&NSString::from_str(title));
        item.setEnabled(true);
        menu.addItem(&item);
    }
    let anchor = OSD.with(|cell| cell.borrow().as_ref().map(|osd| osd.panel.frame()));
    let Some(anchor) = anchor else { return };
    let at = NSPoint::new(anchor.origin.x + anchor.size.width + 24.0, anchor.origin.y + anchor.size.height);
    let target = menu.clone();
    let close = RcBlock::new(move |_timer: NonNull<NSTimer>| target.cancelTracking());
    let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(seconds, false, &close) };
    unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
    menu.popUpMenuPositioningItem_atLocation_inView(None, at, None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{Lang, Text, BUBBLE_ERRORS};

    /// SPEC §5, E-1: every bubble message fits on 2 lines at the default
    /// width and on 3 at the minimum, measured with the system font, in
    /// both languages.
    #[test]
    fn messages_fit_the_bubble() {
        for lang in Lang::ALL {
            for message in BUBBLE_ERRORS.map(|text| text.in_lang(lang)) {
                let at_default = wrapped_lines(message, MACOS.text_width(280.0));
                let at_minimum = wrapped_lines(message, MACOS.text_width(260.0));
                assert!(at_default <= 2, "« {message} » takes {at_default} lines at 280 pt");
                assert!(at_minimum <= 3, "« {message} » takes {at_minimum} lines at 260 pt");
            }
        }
    }

    /// The other messages hold on one line, even in the narrowest bubble:
    /// they never scroll (G1 added Mute, Shuffle and Repeat).
    #[test]
    fn short_messages_fit_on_one_line() {
        let messages = [
            Text::Playing,
            Text::Paused,
            Text::StartOfTrack,
            Text::Next,
            Text::Previous,
            Text::Muted,
            Text::ShuffleOn,
            Text::ShuffleOff,
            Text::RepeatOn,
            Text::RepeatOff,
        ];
        for lang in Lang::ALL {
            for message in messages.map(|text| text.in_lang(lang)) {
                assert_eq!(wrapped_lines(message, MACOS.text_width(260.0)), 1, "« {message} » at 260 pt");
            }
        }
    }

    #[test]
    fn the_old_permission_message_was_too_long() {
        let old = "Autorisez SCVC à contrôler Spotify : Réglages Système → Confidentialité et sécurité → Automatisation";
        assert!(wrapped_lines(old, MACOS.text_width(280.0)) > 2);
        assert_eq!(wrapped_lines("Spotify ne répond pas", MACOS.text_width(280.0)), 1);
    }

    #[test]
    fn entry_bounce_ends_in_place() {
        assert!(ease_out_back(0.0).abs() < 1e-9);
        assert!((ease_out_back(1.0) - 1.0).abs() < 1e-9);
        assert!((0..=10).map(|i| ease_out_back(f64::from(i) / 10.0)).any(|v| v > 1.0), "overshoots");
    }
}
