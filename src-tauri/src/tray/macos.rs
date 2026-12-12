//! The tray menu and icon on macOS, in AppKit.
//!
//! `tray-icon` opens the menu of a muda menu on click (`setMenu` then
//! `performClick`), and muda's `ContextMenu` trait is sealed: an empty
//! `muda::Menu` is the container, its `NSMenu` filled with our own items
//! (spike of D2, `D2-REPORT.md`). Their clicks and `menuWillOpen:` reach a
//! [`Handler`] of ours, never Tauri. The icon is set on the status item's
//! button directly, with both pixel densities.
//!
//! macOS 27 hides the images of menu lines by default
//! (`NSMenuItem.preferredImageVisibility`): Tinydial follows it (choice of the
//! user, D2); the orange alert icons, drawn by Tinydial, always show. macOS 26
//! shows them, and has no such property ([`has_image_visibility`]).
//!
//! The volume slider (G1) is a line with a view of ours: a small speaker, an
//! `NSSlider`, a big speaker, as the Sound slider of Control Center. The menu
//! stays open while it is dragged; a refresh does not move it meanwhile.
//!
//! Title, artist and player are lines with views of ours too ([`InfoLine`],
//! G1): they take the menu's width and cut their text with « … », so that a
//! long title does not widen the menu (choice of the user). The menu's width
//! comes from the other lines and the shortcuts' column. So do the alert
//! lines ([`AlertLine`], D6): an error or a missing permission, with the
//! orange icon, on up to 3 lines, clickable; as ordinary lines, they widened
//! the menu by their text, their image column and the shortcuts' column.

use std::cell::RefCell;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, sel, AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityButtonRole, NSAttributedStringNSExtendedStringDrawing, NSAutoresizingMaskOptions,
    NSBezierPath, NSBitmapImageRep, NSColor, NSCompositingOperation, NSControlStateValueOff, NSControlStateValueOn,
    NSEvent, NSEventModifierFlags, NSFont, NSFontAttributeName, NSForegroundColorAttributeName, NSGraphicsContext,
    NSImage, NSImageCacheMode, NSImageSymbolConfiguration, NSImageView, NSLineBreakMode, NSMenu, NSMenuDelegate,
    NSMenuItem, NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSRectFillUsingOperation, NSSlider,
    NSStatusItem, NSStringDrawingOptions, NSTextField, NSView,
};
use objc2_core_graphics::{CGBlendMode, CGContext};
use objc2_foundation::{ns_string, NSArray, NSAttributedString, NSData, NSDictionary, NSPoint, NSRect, NSSize, NSString};
use tauri_plugin_global_shortcut::Shortcut;
use tracing::{debug, warn};

use super::{key_equivalent, IconChoice, MenuSpec, PlayPauseLine, TrayEvent};
use crate::messages::Text;
use crate::shortcuts::label::layout_char;
use crate::shortcuts::Action;

/// Point size of the tray image (`tray-icon` uses 18 pt too).
const ICON_PT: f64 = 18.0;
/// The knob, cleared to make room for the warning: its centre and a radius
/// inside the arc, on the 16-unit grid of `design/gen_icons.py`.
const KNOB_CENTER: (f64, f64) = (8.0, 8.4);
const KNOB_CLEAR_R: f64 = 6.0;
const GRID: f64 = 16.0;

/// The tray images: `none`, then 0 % to 100 % (`design/tray/volume/`,
/// rendered by `rsvg-convert`, see `design/README.md`), at 18 and 36 px.
const VOLUME_IMAGES: [(&[u8], &[u8]); 12] = [
    (include_bytes!("../../icons/tray/none.png"), include_bytes!("../../icons/tray/none@2x.png")),
    (include_bytes!("../../icons/tray/v000.png"), include_bytes!("../../icons/tray/v000@2x.png")),
    (include_bytes!("../../icons/tray/v010.png"), include_bytes!("../../icons/tray/v010@2x.png")),
    (include_bytes!("../../icons/tray/v020.png"), include_bytes!("../../icons/tray/v020@2x.png")),
    (include_bytes!("../../icons/tray/v030.png"), include_bytes!("../../icons/tray/v030@2x.png")),
    (include_bytes!("../../icons/tray/v040.png"), include_bytes!("../../icons/tray/v040@2x.png")),
    (include_bytes!("../../icons/tray/v050.png"), include_bytes!("../../icons/tray/v050@2x.png")),
    (include_bytes!("../../icons/tray/v060.png"), include_bytes!("../../icons/tray/v060@2x.png")),
    (include_bytes!("../../icons/tray/v070.png"), include_bytes!("../../icons/tray/v070@2x.png")),
    (include_bytes!("../../icons/tray/v080.png"), include_bytes!("../../icons/tray/v080@2x.png")),
    (include_bytes!("../../icons/tray/v090.png"), include_bytes!("../../icons/tray/v090@2x.png")),
    (include_bytes!("../../icons/tray/v100.png"), include_bytes!("../../icons/tray/v100@2x.png")),
];
const WARNING_IMAGE: (&[u8], &[u8]) =
    (include_bytes!("../../icons/tray/warning.png"), include_bytes!("../../icons/tray/warning@2x.png"));

/// Menu item tags, mapped to [`TrayEvent`]s.
const TAG_PREVIOUS: isize = 1;
const TAG_PLAY_PAUSE: isize = 2;
const TAG_NEXT: isize = 3;
const TAG_MUTE: isize = 4;
const TAG_SHUFFLE: isize = 5;
const TAG_REPEAT: isize = 6;
const TAG_AUTOMATION: isize = 10;
const TAG_LOCAL_NETWORK: isize = 11;
const TAG_MEDIA_KEYS: isize = 12;
const TAG_SETTINGS: isize = 20;
const TAG_UPDATES: isize = 22;
const TAG_QUIT: isize = 23;

fn event_for(tag: isize) -> Option<TrayEvent> {
    Some(match tag {
        TAG_PREVIOUS => TrayEvent::Command(Action::PrevTrack),
        TAG_PLAY_PAUSE => TrayEvent::Command(Action::PlayPause),
        TAG_NEXT => TrayEvent::Command(Action::NextTrack),
        TAG_MUTE => TrayEvent::Command(Action::Mute),
        TAG_SHUFFLE => TrayEvent::Command(Action::Shuffle),
        TAG_REPEAT => TrayEvent::Command(Action::Repeat),
        TAG_AUTOMATION => TrayEvent::AllowAutomation,
        TAG_LOCAL_NETWORK => TrayEvent::AllowLocalNetwork,
        TAG_MEDIA_KEYS => TrayEvent::AllowMediaKeys,
        TAG_SETTINGS => TrayEvent::Settings,
        TAG_UPDATES => TrayEvent::Updates,
        TAG_QUIT => TrayEvent::Quit,
        _ => return None,
    })
}

pub struct HandlerIvars {
    on_event: Box<dyn Fn(TrayEvent)>,
    /// The opening menu was refreshed already (`menuNeedsUpdate:` comes
    /// before `menuWillOpen:`, when AppKit calls it).
    refreshed: std::cell::Cell<bool>,
    /// The slider's last value sent: a continuous slider repeats it.
    volume_sent: std::cell::Cell<Option<u8>>,
}

define_class!(
    /// The target of the menu's items and the delegate of the menu.
    #[unsafe(super(NSObject))]
    #[name = "TinydialTrayMenuHandler"]
    #[thread_kind = MainThreadOnly]
    #[ivars = HandlerIvars]
    pub struct Handler;

    impl Handler {
        #[unsafe(method(menuAction:))]
        fn menu_action(&self, sender: &NSMenuItem) {
            if let Some(event) = event_for(sender.tag()) {
                (self.ivars().on_event)(event);
            }
        }

        #[unsafe(method(volumeChanged:))]
        fn volume_changed(&self, sender: &NSSlider) {
            let value = sender.doubleValue().round().clamp(0.0, 100.0) as u8;
            if self.ivars().volume_sent.replace(Some(value)) != Some(value) {
                (self.ivars().on_event)(TrayEvent::Volume(value));
            }
        }
    }

    unsafe impl NSObjectProtocol for Handler {}

    unsafe impl NSMenuDelegate for Handler {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, _menu: &NSMenu) {
            self.refresh_before_opening();
        }

        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            self.refresh_before_opening();
        }

        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, _menu: &NSMenu) {
            self.ivars().refreshed.set(false);
        }
    }
);

impl Handler {
    fn new(mtm: MainThreadMarker, on_event: Box<dyn Fn(TrayEvent)>) -> Retained<Self> {
        let ivars = HandlerIvars {
            on_event,
            refreshed: std::cell::Cell::new(false),
            volume_sent: std::cell::Cell::new(None),
        };
        let this = mtm.alloc::<Self>().set_ivars(ivars);
        unsafe { msg_send![super(this), init] }
    }

    /// Asks for a refresh and waits for it (at most [`super::MENU_WAIT`]),
    /// so that the menu opens with the current state instead of changing,
    /// line by line, under the eyes (seen by the user in D2). Once per
    /// opening.
    fn refresh_before_opening(&self) {
        if self.ivars().refreshed.replace(true) {
            return;
        }
        let since = super::refresh_count();
        let started = std::time::Instant::now();
        (self.ivars().on_event)(TrayEvent::Opened);
        let fresh = super::wait_for_refresh(since, super::MENU_WAIT);
        super::apply_latest();
        let waited = started.elapsed().as_millis();
        if fresh {
            debug!("tray menu: opens after its refresh ({waited} ms)");
        } else {
            debug!("tray menu: opens with the last state known, refresh still running after {waited} ms");
        }
    }
}

/// The menu's lines that change.
struct Items {
    error: AlertLine,
    automation: AlertLine,
    local_network: AlertLine,
    media_keys: AlertLine,
    track: InfoLine,
    player: InfoLine,
    volume: VolumeLine,
    mute: Retained<NSMenuItem>,
    previous: Retained<NSMenuItem>,
    play_pause: Retained<NSMenuItem>,
    next: Retained<NSMenuItem>,
    shuffle: Retained<NSMenuItem>,
    repeat: Retained<NSMenuItem>,
    /// « Mises à jour… », or what the updater is doing (G3).
    updates: Retained<NSMenuItem>,
}

/// The volume slider's line (SPEC §6, G1).
struct VolumeLine {
    item: Retained<NSMenuItem>,
    slider: Retained<NSSlider>,
    speakers: [Retained<NSImageView>; 2],
}

/// Width of the slider's line when the menu opens; it follows the menu's.
const VOLUME_LINE_WIDTH: f64 = 240.0;
const VOLUME_LINE_HEIGHT: f64 = 28.0;
/// Margins of the line, as the menu's text.
const VOLUME_LINE_INSET: f64 = 14.0;
const SPEAKER_WIDTH: f64 = 20.0;
const SPEAKER_GAP: f64 = 4.0;

fn volume_line(mtm: MainThreadMarker, handler: &Handler) -> VolumeLine {
    let (w, h) = (VOLUME_LINE_WIDTH, VOLUME_LINE_HEIGHT);
    let view = NSView::initWithFrame(mtm.alloc(), NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, h)));
    view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    let speaker = |name: &str, x: f64, mask: NSAutoresizingMaskOptions| {
        let frame = NSRect::new(NSPoint::new(x, 0.0), NSSize::new(SPEAKER_WIDTH, h));
        let image = NSImageView::initWithFrame(mtm.alloc(), frame);
        let config = NSImageSymbolConfiguration::configurationWithPointSize_weight(12.0, 0.0);
        image.setImage(symbol(name).and_then(|i| i.imageWithSymbolConfiguration(&config)).as_deref());
        image.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
        image.setAutoresizingMask(mask);
        view.addSubview(&image);
        image
    };
    let low = speaker("speaker.fill", VOLUME_LINE_INSET, NSAutoresizingMaskOptions::ViewMaxXMargin);
    let high = speaker(
        "speaker.wave.3.fill",
        w - VOLUME_LINE_INSET - SPEAKER_WIDTH,
        NSAutoresizingMaskOptions::ViewMinXMargin,
    );
    let x = VOLUME_LINE_INSET + SPEAKER_WIDTH + SPEAKER_GAP;
    let slider = unsafe {
        NSSlider::sliderWithValue_minValue_maxValue_target_action(0.0, 0.0, 100.0, Some(handler), Some(sel!(volumeChanged:)), mtm)
    };
    slider.setFrame(NSRect::new(NSPoint::new(x, 0.0), NSSize::new(w - 2.0 * x, h)));
    slider.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    slider.setContinuous(true);
    slider.setEnabled(false);
    slider.setAccessibilityLabel(Some(&NSString::from_str(Text::MenuVolume.get())));
    view.addSubview(&slider);
    let item = NSMenuItem::new(mtm);
    item.setView(Some(&view));
    VolumeLine { item, slider, speakers: [low, high] }
}

/// A greyed line of text drawn by Tinydial: the title and the artist, or the
/// player and its hint (SPEC §6, G1). Its view takes the menu's width and
/// cuts the text with « … »; it asks the menu for [`INFO_MIN_WIDTH`] only,
/// or the hint's width, so that it never sets the menu's width otherwise.
struct InfoLine {
    item: Retained<NSMenuItem>,
    view: Retained<NSView>,
    icon: Option<Retained<NSImageView>>,
    title: Retained<NSTextField>,
    subtitle: Retained<NSTextField>,
    /// Where the text starts when the menu shows its column of check marks.
    text_x: f64,
    /// The width asked of the menu, the subtitle shown and the column of
    /// check marks, last laid out.
    laid_out: std::cell::Cell<Option<(f64, bool, bool)>>,
}

/// Where the menu's own titles start, from the left of a line's view, and
/// the margin on the right: measured on macOS 27, images hidden.
const INFO_TEXT_X: f64 = 27.5;
const INFO_RIGHT: f64 = 16.0;
/// The column of check marks: the menu shows it only while a line is
/// checked, and its titles move left by this much without it (macOS 27).
const INFO_STATE_COLUMN: f64 = 13.5;
/// The menu lays a view out a little narrower than itself (~5 pt on macOS
/// 27): added to a width that must not be cut.
const INFO_WHOLE_SLACK: f64 = 8.0;
/// With the images of macOS 26: the image, then the text. Not measured (no
/// such Mac in G1): to check there.
const INFO_IMAGE_X: f64 = 26.0;
const INFO_IMAGE_WIDTH: f64 = 18.0;
const INFO_TEXT_X_WITH_IMAGE: f64 = 50.0;
/// Below the slider's line: the menu's width never comes from these lines.
const INFO_MIN_WIDTH: f64 = 160.0;
const INFO_TITLE_HEIGHT: f64 = 22.0;
const INFO_SUBTITLE_HEIGHT: f64 = 15.0;
/// The subtitle sits this much above its band's centre, as the menu's own.
const INFO_SUBTITLE_RAISE: f64 = 3.5;
const INFO_SUBTITLE_FONT_SIZE: f64 = 11.0;

fn info_line(mtm: MainThreadMarker, image: &str, images_shown: bool) -> InfoLine {
    let view = NSView::initWithFrame(
        mtm.alloc(),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(INFO_MIN_WIDTH, INFO_TITLE_HEIGHT)),
    );
    view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    let icon = images_shown.then(|| {
        let icon = NSImageView::initWithFrame(mtm.alloc(), NSRect::ZERO);
        icon.setImage(symbol(image).as_deref());
        icon.setContentTintColor(Some(&NSColor::tertiaryLabelColor()));
        view.addSubview(&icon);
        icon
    });
    let label = |font: &NSFont| {
        let label = NSTextField::labelWithString(ns_string!(""), mtm);
        label.setFont(Some(font));
        label.setTextColor(Some(&NSColor::tertiaryLabelColor()));
        label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        label.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
        view.addSubview(&label);
        label
    };
    let title = label(&NSFont::menuFontOfSize(0.0));
    let subtitle = label(&NSFont::menuFontOfSize(INFO_SUBTITLE_FONT_SIZE));
    subtitle.setHidden(true);
    let item = NSMenuItem::new(mtm);
    item.setView(Some(&view));
    item.setEnabled(false);
    let text_x = if images_shown { INFO_TEXT_X_WITH_IMAGE } else { INFO_TEXT_X };
    InfoLine { item, view, icon, title, subtitle, text_x, laid_out: std::cell::Cell::new(None) }
}

impl InfoLine {
    /// Shows `title` and `subtitle`, cut to the menu's width when `whole_subtitle`
    /// is false; else the subtitle asks for its whole width (the hint under
    /// « Aucun lecteur trouvé », to be read whole, may widen the menu).
    /// `state_column`: a line of the menu is checked, so its titles start
    /// after the check marks' column.
    fn set(&self, title: &str, subtitle: Option<&str>, whole_subtitle: bool, state_column: bool) {
        let text_x = self.text_x(state_column);
        self.title.setStringValue(&NSString::from_str(title));
        self.subtitle.setStringValue(&NSString::from_str(subtitle.unwrap_or("")));
        self.subtitle.setHidden(subtitle.is_none());
        let min_width = if whole_subtitle && subtitle.is_some() {
            let text = self.subtitle.intrinsicContentSize().width.ceil();
            (text_x + text + INFO_RIGHT + INFO_WHOLE_SLACK).max(INFO_MIN_WIDTH)
        } else {
            INFO_MIN_WIDTH
        };
        self.lay_out(min_width, subtitle.is_some(), state_column);
    }

    fn text_x(&self, state_column: bool) -> f64 {
        self.text_x - if state_column { 0.0 } else { INFO_STATE_COLUMN }
    }

    /// Sizes the view and places its parts. Only when the size changes: the
    /// menu has stretched the view to its width meanwhile.
    fn lay_out(&self, min_width: f64, subtitle: bool, state_column: bool) {
        if self.laid_out.get() == Some((min_width, subtitle, state_column)) {
            return;
        }
        self.laid_out.set(Some((min_width, subtitle, state_column)));
        let text_x = self.text_x(state_column);
        let height = INFO_TITLE_HEIGHT + if subtitle { INFO_SUBTITLE_HEIGHT } else { 0.0 };
        self.view.setFrameSize(NSSize::new(min_width, height));
        let text_width = (min_width - text_x - INFO_RIGHT).max(0.0);
        // Not flipped: y goes up from the bottom; each text centred in its band.
        let place = |view: &NSView, x: f64, width: f64, band_y: f64, band_height: f64, own_height: f64| {
            let y = band_y + ((band_height - own_height) / 2.0).round();
            view.setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(width, own_height)));
        };
        let title_y = height - INFO_TITLE_HEIGHT;
        place(&self.title, text_x, text_width, title_y, INFO_TITLE_HEIGHT, self.title.intrinsicContentSize().height);
        let subtitle_height = self.subtitle.intrinsicContentSize().height;
        place(&self.subtitle, text_x, text_width, INFO_SUBTITLE_RAISE, INFO_SUBTITLE_HEIGHT, subtitle_height);
        if let Some(icon) = &self.icon {
            let image_x = INFO_IMAGE_X - (self.text_x - text_x);
            place(icon, image_x, INFO_IMAGE_WIDTH, title_y, INFO_TITLE_HEIGHT, INFO_TITLE_HEIGHT);
        }
    }
}

struct Tray {
    mtm: MainThreadMarker,
    status_item: Retained<NSStatusItem>,
    menu: Retained<NSMenu>,
    items: Items,
    /// `none`, then 0 % to 100 %: template images.
    volume_images: Vec<Retained<NSImage>>,
    /// The same with the orange warning in place of the knob, made on demand.
    warning_images: Vec<Option<Retained<NSImage>>>,
    shown_icon: Option<IconChoice>,
    shown_spec: Option<MenuSpec>,
    // Kept alive: the menu holds its delegate and targets weakly.
    _handler: Retained<Handler>,
    _container: muda::Menu,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
    /// What came before [`install`]: applied by it.
    static PENDING: RefCell<(Option<(MenuSpec, IconChoice)>, Option<Vec<(Action, Shortcut)>>)> =
        const { RefCell::new((None, None)) };
}

fn symbol(name: &str) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
}

/// `NSMenuItem.preferredImageVisibility` exists: macOS 27, which hides the
/// images of menu lines by default. macOS 26 has neither.
fn has_image_visibility(item: &NSMenuItem) -> bool {
    unsafe { msg_send![item, respondsToSelector: sel!(setPreferredImageVisibility:)] }
}

/// The orange alert symbol (SPEC §6: « une icône d'alerte orange »).
fn alert_image() -> Option<Retained<NSImage>> {
    let image = symbol("exclamationmark.triangle.fill")?;
    let colors = NSArray::from_retained_slice(&[NSColor::systemOrangeColor()]);
    let config = NSImageSymbolConfiguration::configurationWithPaletteColors(&colors);
    image.imageWithSymbolConfiguration(&config)
}

fn new_item(mtm: MainThreadMarker, title: &str, image: &str, tag: Option<(isize, &Handler)>) -> Retained<NSMenuItem> {
    let action = tag.map(|_| sel!(menuAction:));
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(mtm.alloc(), &NSString::from_str(title), action, ns_string!(""))
    };
    if let Some((tag, handler)) = tag {
        unsafe { item.setTarget(Some(handler)) };
        item.setTag(tag);
    }
    item.setImage(symbol(image).as_deref());
    item
}

/// The most lines an alert line shows; the last one ends with « … » beyond.
const ALERT_MAX_LINES: f64 = 3.0;
/// Without the image column (macOS 27): the icon in the column of check
/// marks while the menu shows it, the text where the menu's titles start;
/// else the icon there and the text this much further.
const ALERT_TEXT_AFTER_ICON: f64 = 20.0;
const ALERT_ICON_SIZE: f64 = 14.0;
const ALERT_ICON_GAP: f64 = 2.0;
/// The padding of an AppKit label, which the other lines' text has.
const ALERT_TEXT_PADDING: f64 = 2.0;
/// The highlight of a line under the mouse, as the menu's own: inset from
/// the view's sides, and its corners.
const ALERT_HIGHLIGHT_INSET: f64 = 5.0;
const ALERT_HIGHLIGHT_RADIUS: f64 = 5.0;
/// Above and below the text, and the height of one line: as the menu's own
/// clickable lines (measured on macOS 27: 24 pt, its highlight too).
const ALERT_VERTICAL_PADDING: f64 = 4.0;
const ALERT_MIN_HEIGHT: f64 = 24.0;

pub struct AlertIvars {
    text: RefCell<String>,
    clickable: std::cell::Cell<bool>,
    /// Where the icon and the text start.
    icon_x: std::cell::Cell<f64>,
    text_x: std::cell::Cell<f64>,
    icon: Option<Retained<NSImage>>,
}

define_class!(
    /// The view of an alert line, drawn by Tinydial (D6): the orange icon,
    /// the text wrapped to the menu's width, and the menu's highlight under
    /// the mouse. A click sends the line's action, as a menu line does.
    #[unsafe(super(NSView))]
    #[name = "TinydialTrayAlertView"]
    #[thread_kind = MainThreadOnly]
    #[ivars = AlertIvars]
    pub struct AlertView;

    impl AlertView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let ivars = self.ivars();
            let bounds = self.bounds();
            let highlighted = ivars.clickable.get() && self.enclosingMenuItem().is_some_and(|item| item.isHighlighted());
            if highlighted {
                let rect = NSRect::new(
                    NSPoint::new(ALERT_HIGHLIGHT_INSET, 0.0),
                    NSSize::new((bounds.size.width - 2.0 * ALERT_HIGHLIGHT_INSET).max(0.0), bounds.size.height),
                );
                NSColor::controlAccentColor().setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, ALERT_HIGHLIGHT_RADIUS, ALERT_HIGHLIGHT_RADIUS)
                    .fill();
            }
            if let Some(icon) = &ivars.icon {
                let line = alert_line_height().max(ALERT_MIN_HEIGHT - 2.0 * ALERT_VERTICAL_PADDING);
                let y = ALERT_VERTICAL_PADDING + ((line - ALERT_ICON_SIZE) / 2.0).round();
                let rect = NSRect::new(NSPoint::new(ivars.icon_x.get(), y), NSSize::new(ALERT_ICON_SIZE, ALERT_ICON_SIZE));
                // SAFETY: no hints are passed.
                unsafe {
                    icon.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
                        rect,
                        NSRect::ZERO,
                        NSCompositingOperation::SourceOver,
                        1.0,
                        true,
                        None,
                    );
                }
            }
            let color = if highlighted {
                NSColor::selectedMenuItemTextColor()
            } else if ivars.clickable.get() {
                NSColor::labelColor()
            } else {
                NSColor::tertiaryLabelColor()
            };
            let text_x = ivars.text_x.get();
            let width = (bounds.size.width - text_x - INFO_RIGHT).max(0.0);
            let rect = NSRect::new(
                NSPoint::new(text_x, ALERT_VERTICAL_PADDING),
                NSSize::new(width, bounds.size.height - 2.0 * ALERT_VERTICAL_PADDING),
            );
            alert_text(&ivars.text.borrow(), &color).drawWithRect_options_context(rect, alert_drawing(), None);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            if !self.ivars().clickable.get() {
                return;
            }
            let Some(item) = self.enclosingMenuItem() else { return };
            // SAFETY: the menu is read on the main thread, where it lives.
            let Some(menu) = (unsafe { item.menu() }) else { return };
            menu.cancelTracking();
            menu.performActionForItemAtIndex(menu.indexOfItem(&item));
        }
    }
);

fn alert_drawing() -> NSStringDrawingOptions {
    NSStringDrawingOptions::UsesLineFragmentOrigin | NSStringDrawingOptions::TruncatesLastVisibleLine
}

/// `text` in the menu's font and `color`, wrapped by words.
fn alert_text(text: &str, color: &NSColor) -> Retained<NSAttributedString> {
    let style = NSMutableParagraphStyle::new();
    style.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    let font = NSFont::menuFontOfSize(0.0);
    let keys: [&NSString; 3] = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName] };
    let values: [&AnyObject; 3] = [font.as_ref(), color.as_ref(), style.as_ref()];
    let attributes = NSDictionary::<NSString, AnyObject>::from_slices(&keys, &values);
    unsafe {
        NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &NSString::from_str(text), Some(&attributes))
    }
}

/// One line of the menu's font.
fn alert_line_height() -> f64 {
    alert_text("A", &NSColor::labelColor())
        .boundingRectWithSize_options_context(NSSize::new(1000.0, 1000.0), alert_drawing(), None)
        .size
        .height
        .ceil()
}

/// An alert line above the header (SPEC §6): the last error, or a missing
/// permission (clickable). Its view takes the menu's width, as [`InfoLine`],
/// and wraps its text on up to [`ALERT_MAX_LINES`] lines.
struct AlertLine {
    item: Retained<NSMenuItem>,
    view: Retained<AlertView>,
    images_shown: bool,
    /// The text, the menu's width and the column of check marks, last laid out.
    laid_out: RefCell<Option<(String, f64, bool)>>,
}

fn alert_line(mtm: MainThreadMarker, title: &str, tag: Option<(isize, &Handler)>, images_shown: bool) -> AlertLine {
    let ivars = AlertIvars {
        text: RefCell::new(title.to_owned()),
        clickable: std::cell::Cell::new(tag.is_some()),
        icon_x: std::cell::Cell::new(0.0),
        text_x: std::cell::Cell::new(0.0),
        icon: alert_image(),
    };
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(INFO_MIN_WIDTH, INFO_TITLE_HEIGHT));
    let view: Retained<AlertView> = unsafe { msg_send![super(mtm.alloc::<AlertView>().set_ivars(ivars)), initWithFrame: frame] };
    view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    view.setAccessibilityElement(true);
    if tag.is_some() {
        view.setAccessibilityRole(Some(unsafe { NSAccessibilityButtonRole }));
    }
    view.setAccessibilityLabel(Some(&NSString::from_str(title)));
    // No title nor image: with a view, AppKit still sizes the menu by them.
    let item = new_item(mtm, "", "", tag);
    item.setImage(None);
    item.setView(Some(&view));
    item.setEnabled(tag.is_some());
    item.setHidden(true);
    AlertLine { item, view, images_shown, laid_out: RefCell::new(None) }
}

impl AlertLine {
    /// Shows `text`, wrapped to `menu_width` (the menu's width without the
    /// alert lines). `state_column`: as [`InfoLine::set`].
    fn set(&self, text: &str, menu_width: f64, state_column: bool) {
        let key = (text.to_owned(), menu_width, state_column);
        if self.laid_out.borrow().as_ref() == Some(&key) {
            return;
        }
        *self.laid_out.borrow_mut() = Some(key);
        let ivars = self.view.ivars();
        let column = if state_column { 0.0 } else { INFO_STATE_COLUMN };
        let (icon_x, text_x) = if self.images_shown {
            (INFO_IMAGE_X - column, INFO_TEXT_X_WITH_IMAGE - column)
        } else if state_column {
            (INFO_TEXT_X - ALERT_ICON_GAP - ALERT_ICON_SIZE, INFO_TEXT_X)
        } else {
            (INFO_TEXT_X - column, INFO_TEXT_X - column + ALERT_TEXT_AFTER_ICON)
        };
        let text_x = text_x + ALERT_TEXT_PADDING;
        ivars.icon_x.set(icon_x);
        ivars.text_x.set(text_x);
        *ivars.text.borrow_mut() = text.to_owned();
        self.view.setAccessibilityLabel(Some(&NSString::from_str(text)));
        // The menu lays the view out a little narrower than itself.
        let width = (menu_width - INFO_WHOLE_SLACK - text_x - INFO_RIGHT).max(40.0);
        let line = alert_line_height();
        let text_height = alert_text(text, &NSColor::labelColor())
            .boundingRectWithSize_options_context(NSSize::new(width, 10_000.0), alert_drawing(), None)
            .size
            .height
            .ceil()
            .clamp(line, line * ALERT_MAX_LINES);
        let height = (text_height + 2.0 * ALERT_VERTICAL_PADDING).max(ALERT_MIN_HEIGHT);
        self.view.setFrameSize(NSSize::new(INFO_MIN_WIDTH, height));
        self.view.setNeedsDisplay(true);
    }
}

/// A template image with the 18 and 36 px renderings.
fn template_image(one_x: &[u8], two_x: &[u8]) -> Retained<NSImage> {
    let size = NSSize::new(ICON_PT, ICON_PT);
    let image = NSImage::initWithSize(NSImage::alloc(), size);
    for bytes in [one_x, two_x] {
        if let Some(rep) = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(bytes)) {
            rep.setSize(size);
            image.addRepresentation(&rep);
        }
    }
    image.setTemplate(true);
    image
}

/// Draws `image` in `rect` in `color`, as a template image is drawn: the
/// colour's alpha multiplies the image's (`SourceIn`), so that `labelColor`
/// gives the grey of the menu bar's template icons, not black.
fn draw_tinted(image: &NSImage, rect: NSRect, color: &NSColor) {
    let tinted = {
        let image = image.retain();
        let color = color.retain();
        let draw = RcBlock::new(move |r: NSRect| -> Bool {
            image.drawInRect(r);
            color.setFill();
            NSRectFillUsingOperation(r, NSCompositingOperation::SourceIn);
            Bool::YES
        });
        NSImage::imageWithSize_flipped_drawingHandler(rect.size, false, &draw)
    };
    tinted.drawInRect(rect);
}

/// The volume image with the orange warning in place of the knob (choice of
/// the user, D2). Not a template image: drawn at each display, in the menu
/// bar's label colour, so that it follows its appearance.
fn warning_image(volume: &NSImage, warning: &NSImage) -> Retained<NSImage> {
    let volume = volume.retain();
    let warning = warning.retain();
    let draw = RcBlock::new(move |rect: NSRect| -> Bool {
        draw_tinted(&volume, rect, &NSColor::labelColor());
        if let Some(context) = NSGraphicsContext::currentContext() {
            let cg: Retained<CGContext> = context.CGContext();
            let unit = rect.size.width / GRID;
            let (cx, cy) = KNOB_CENTER;
            let r = KNOB_CLEAR_R * unit;
            // Not flipped: y goes up from the bottom.
            let center = (rect.origin.x + cx * unit, rect.origin.y + rect.size.height - cy * unit);
            CGContext::save_g_state(Some(&cg));
            CGContext::set_blend_mode(Some(&cg), CGBlendMode::Clear);
            CGContext::fill_ellipse_in_rect(
                Some(&cg),
                objc2_core_foundation::CGRect::new(
                    objc2_core_foundation::CGPoint::new(center.0 - r, center.1 - r),
                    objc2_core_foundation::CGSize::new(2.0 * r, 2.0 * r),
                ),
            );
            CGContext::restore_g_state(Some(&cg));
        }
        draw_tinted(&warning, rect, &NSColor::systemOrangeColor());
        Bool::YES
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(ICON_PT, ICON_PT), false, &draw);
    image.setCacheMode(NSImageCacheMode::Never);
    image.setTemplate(false);
    image
}

pub fn install(tray: &tauri::tray::TrayIcon, on_event: Box<dyn Fn(TrayEvent) + Send>) -> tauri::Result<()> {
    tray.with_inner_tray_icon(move |inner| {
        let Some(mtm) = MainThreadMarker::new() else {
            warn!("tray menu: not on the main thread");
            return;
        };
        let Some(status_item) = inner.ns_status_item() else {
            warn!("tray menu: no status item");
            return;
        };
        let container = muda::Menu::new();
        let Some(menu) = (unsafe { Retained::retain(muda::ContextMenu::ns_menu(&container).cast::<NSMenu>()) }) else {
            warn!("tray menu: no NSMenu");
            return;
        };
        let handler = Handler::new(mtm, on_event);
        let h = &*handler;
        menu.setAutoenablesItems(false);
        menu.setDelegate(Some(ProtocolObject::from_ref(h)));

        // macOS 27 hides the images of menu lines (see the module's doc):
        // the lines drawn by Tinydial do the same.
        let images_shown = !has_image_visibility(&NSMenuItem::new(mtm));
        let items = Items {
            error: alert_line(mtm, "", None, images_shown),
            automation: alert_line(mtm, Text::AllowAutomation.get(), Some((TAG_AUTOMATION, h)), images_shown),
            local_network: alert_line(mtm, Text::AllowLocalNetwork.get(), Some((TAG_LOCAL_NETWORK, h)), images_shown),
            media_keys: alert_line(mtm, Text::AllowMediaKeys.get(), Some((TAG_MEDIA_KEYS, h)), images_shown),
            track: info_line(mtm, "music.note", images_shown),
            player: info_line(mtm, "hifispeaker", images_shown),
            previous: new_item(mtm, Text::Previous.get(), "backward.fill", Some((TAG_PREVIOUS, h))),
            play_pause: new_item(mtm, Text::Play.get(), "play.fill", Some((TAG_PLAY_PAUSE, h))),
            next: new_item(mtm, Text::Next.get(), "forward.fill", Some((TAG_NEXT, h))),
            volume: volume_line(mtm, h),
            mute: new_item(mtm, Text::MenuMute.get(), "speaker.slash", Some((TAG_MUTE, h))),
            shuffle: new_item(mtm, Text::Shuffle.get(), "shuffle", Some((TAG_SHUFFLE, h))),
            repeat: new_item(mtm, Text::Repeat.get(), "repeat", Some((TAG_REPEAT, h))),
            updates: new_item(mtm, Text::Updates.get(), "arrow.down.circle", Some((TAG_UPDATES, h))),
        };
        items.track.item.setHidden(true);
        items.player.set(Text::Searching.get(), None, false, false);
        for item in [&items.mute, &items.previous, &items.play_pause, &items.next, &items.shuffle, &items.repeat] {
            item.setEnabled(false);
        }
        let settings = new_item(mtm, Text::Settings.get(), "gearshape", Some((TAG_SETTINGS, h)));
        settings.setKeyEquivalent(ns_string!(","));
        let quit = new_item(mtm, Text::Quit.get(), "power", Some((TAG_QUIT, h)));
        quit.setKeyEquivalent(ns_string!("q"));
        for item in
            [&items.error.item, &items.automation.item, &items.local_network.item, &items.media_keys.item, &items.track.item, &items.player.item]
        {
            menu.addItem(item);
        }
        menu.addItem(&items.volume.item);
        menu.addItem(&items.mute);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        for item in [&items.previous, &items.play_pause, &items.next] {
            menu.addItem(item);
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&items.shuffle);
        menu.addItem(&items.repeat);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&settings);
        menu.addItem(&items.updates);
        menu.addItem(&quit);

        let volume_images: Vec<_> = VOLUME_IMAGES.iter().map(|(one, two)| template_image(one, two)).collect();
        inner.set_menu(Some(Box::new(container.clone())));
        let tray = Tray {
            mtm,
            status_item,
            menu: menu.clone(),
            items,
            warning_images: vec![None; volume_images.len()],
            volume_images,
            shown_icon: None,
            shown_spec: None,
            _handler: handler,
            _container: container,
        };
        TRAY.with(|t| *t.borrow_mut() = Some(tray));
        let (spec, shortcuts) = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
        if let Some(shortcuts) = shortcuts {
            set_shortcuts(shortcuts);
        }
        if let Some((spec, icon)) = spec {
            apply(spec, icon);
        }
        debug!("tray menu installed");
    })
}

/// Shows `spec` and `icon`. On the main thread.
pub fn apply(spec: MenuSpec, icon: IconChoice) {
    TRAY.with(|t| match t.borrow_mut().as_mut() {
        Some(tray) => tray.apply(spec, icon),
        None => PENDING.with(|p| p.borrow_mut().0 = Some((spec, icon))),
    });
}

/// Dev tool (`--tray-remote`): opens the menu as a click does, and closes
/// it after `seconds`. On the main thread; returns when the menu closes.
/// Meanwhile, writes to `report` the menu's windows and the status item's
/// frame, in points from the top left of the screen, for `screencapture`:
/// `menu NUMBER X Y W H` and `icon X Y W H`.
pub fn open_menu(seconds: f64, report: std::path::PathBuf) {
    let Some((status_item, menu, button)) = TRAY.with(|t| {
        t.borrow().as_ref().and_then(|t| Some((t.status_item.clone(), t.menu.clone(), t.status_item.button(t.mtm)?)))
    }) else {
        return;
    };
    let close = {
        let menu = menu.clone();
        RcBlock::new(move |_: std::ptr::NonNull<objc2_foundation::NSTimer>| menu.cancelTracking())
    };
    let mtm = MainThreadMarker::from(&*menu);
    let icon_frame = button.window().map(|w| w.frame());
    let locate = RcBlock::new(move |_: std::ptr::NonNull<objc2_foundation::NSTimer>| {
        let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        let screen_h = objc2_app_kit::NSScreen::mainScreen(mtm).map_or(0.0, |s| s.frame().size.height);
        let mut lines = Vec::new();
        for window in app.windows() {
            // NSPopUpMenuWindowLevel is 101.
            if window.isVisible() && window.level() >= 101 {
                let f = window.frame();
                let top = screen_h - f.origin.y - f.size.height;
                lines.push(format!("menu {} {} {} {} {}", window.windowNumber(), f.origin.x, top, f.size.width, f.size.height));
            }
        }
        if let Some(f) = icon_frame {
            let top = screen_h - f.origin.y - f.size.height;
            lines.push(format!("icon {} {} {} {}", f.origin.x, top, f.size.width, f.size.height));
        }
        let _ = std::fs::write(&report, lines.join("\n") + "\n");
    });
    unsafe {
        let run_loop = objc2_foundation::NSRunLoop::mainRunLoop();
        let timer = objc2_foundation::NSTimer::timerWithTimeInterval_repeats_block(seconds, false, &close);
        run_loop.addTimer_forMode(&timer, objc2_foundation::NSRunLoopCommonModes);
        let timer = objc2_foundation::NSTimer::timerWithTimeInterval_repeats_block(0.4, false, &locate);
        run_loop.addTimer_forMode(&timer, objc2_foundation::NSRunLoopCommonModes);
    }
    status_item.setMenu(Some(&menu));
    unsafe { button.performClick(None) };
    status_item.setMenu(None);
}

/// Dev tool (`--tray-remote`): writes to `report` the status item's frame,
/// in points from the top left of the screen: `icon X Y W H`, then the
/// menu's size as AppKit lays it out, without opening it: `size W H`. The
/// image shown goes next to it (extension `.png`), for when a menu bar
/// manager hides the icon from `screencapture`.
pub fn locate_icon(report: std::path::PathBuf) {
    TRAY.with(|t| {
        let Some(tray) = t.borrow().as_ref().map(|t| (t.mtm, t.status_item.button(t.mtm), t.menu.size())) else {
            return;
        };
        let (mtm, Some(button), menu) = tray else { return };
        let png = button
            .image()
            .and_then(|image| image.TIFFRepresentation())
            .and_then(|tiff| NSBitmapImageRep::imageRepWithData(&tiff))
            .and_then(|rep| unsafe {
                rep.representationUsingType_properties(
                    objc2_app_kit::NSBitmapImageFileType::PNG,
                    &objc2_foundation::NSDictionary::new(),
                )
            });
        if let Some(png) = png {
            let _ = std::fs::write(report.with_extension("png"), png.to_vec());
        }
        let screen_h = objc2_app_kit::NSScreen::mainScreen(mtm).map_or(0.0, |s| s.frame().size.height);
        if let Some(f) = button.window().map(|w| w.frame()) {
            let top = screen_h - f.origin.y - f.size.height;
            let _ = std::fs::write(
                &report,
                format!(
                    "icon {} {} {} {}\nsize {} {}\n",
                    f.origin.x, top, f.size.width, f.size.height, menu.width, menu.height
                ),
            );
        }
    });
}

/// Dev tool (`--tray-remote drift LINE`): switches a check line on screen
/// only, its menu content unchanged.
pub fn drift(line: &str) {
    TRAY.with(|t| {
        let Some(tray) = t.borrow().as_ref().map(|t| (t.items.mute.clone(), t.items.shuffle.clone(), t.items.repeat.clone()))
        else {
            return;
        };
        let item = match line {
            "mute" => tray.0,
            "shuffle" => tray.1,
            "repeat" => tray.2,
            _ => return warn!("tray remote: unknown line {line:?}"),
        };
        let on = item.state() == NSControlStateValueOn;
        item.setState(if on { NSControlStateValueOff } else { NSControlStateValueOn });
    });
}

/// Shows the shortcuts next to their commands. On the main thread.
pub fn set_shortcuts(shortcuts: Vec<(Action, Shortcut)>) {
    TRAY.with(|t| match t.borrow().as_ref() {
        Some(tray) => {
            let items = &tray.items;
            for (action, item) in [
                (Action::Mute, &items.mute),
                (Action::PrevTrack, &items.previous),
                (Action::PlayPause, &items.play_pause),
                (Action::NextTrack, &items.next),
                (Action::Shuffle, &items.shuffle),
                (Action::Repeat, &items.repeat),
            ] {
                let key = shortcuts.iter().find(|(a, _)| *a == action).and_then(|(_, s)| key_equivalent(s, layout_char));
                match key {
                    Some(key) => {
                        let mut mask = NSEventModifierFlags::empty();
                        for (on, flag) in [
                            (key.control, NSEventModifierFlags::Control),
                            (key.option, NSEventModifierFlags::Option),
                            (key.command, NSEventModifierFlags::Command),
                            (key.shift, NSEventModifierFlags::Shift),
                        ] {
                            if on {
                                mask |= flag;
                            }
                        }
                        item.setKeyEquivalent(&NSString::from_str(&key.key));
                        item.setKeyEquivalentModifierMask(mask);
                    }
                    None => item.setKeyEquivalent(ns_string!("")),
                }
            }
            // The shortcuts' column changes the menu's width.
            if let Some(spec) = &tray.shown_spec {
                tray.lay_out_alerts(spec);
            }
        }
        None => PENDING.with(|p| p.borrow_mut().1 = Some(shortcuts)),
    });
}

impl Tray {
    fn apply(&mut self, spec: MenuSpec, icon: IconChoice) {
        if self.shown_spec.as_ref() != Some(&spec) {
            self.apply_menu(&spec);
            self.shown_spec = Some(spec);
        } else {
            self.fix_checks(&spec);
        }
        if self.shown_icon != Some(icon) {
            self.apply_icon(icon);
            self.shown_icon = Some(icon);
        }
    }

    /// Sets back a check line that no longer shows `spec`'s state
    /// ([`super::drifted_checks`]), with a warning: the menu is applied only
    /// when its content changes, so such a check would stay.
    fn fix_checks(&self, spec: &MenuSpec) {
        let items = &self.items;
        let lines = [&items.mute, &items.shuffle, &items.repeat];
        let shown = lines.map(|item| item.state() == NSControlStateValueOn);
        for (line, wanted) in super::drifted_checks(spec, shown) {
            warn!("tray menu: the {line} line was {}, set back", if wanted { "unchecked" } else { "checked" });
            let item = match line {
                "mute" => &items.mute,
                "shuffle" => &items.shuffle,
                _ => &items.repeat,
            };
            item.setState(if wanted { NSControlStateValueOn } else { NSControlStateValueOff });
        }
    }

    fn apply_menu(&self, spec: &MenuSpec) {
        let items = &self.items;
        let set_title = |item: &NSMenuItem, title: &str| item.setTitle(&NSString::from_str(title));

        let state_column = spec.muted || spec.shuffle || spec.repeat;
        items.track.item.setHidden(spec.track.is_none());
        if let Some(track) = &spec.track {
            items.track.set(&track.title, track.artist.as_deref(), false, state_column);
        }
        items.player.set(&spec.player, spec.player_hint, true, state_column);

        let volume = &items.volume;
        volume.slider.setEnabled(spec.volume_enabled);
        for speaker in &volume.speakers {
            speaker.setAlphaValue(if spec.volume_enabled { 1.0 } else { 0.35 });
        }
        // Not under the finger: a refresh does not move a slider being dragged.
        if NSEvent::pressedMouseButtons() & 1 == 0 {
            volume.slider.setDoubleValue(f64::from(spec.volume));
            self._handler.ivars().volume_sent.set(None);
        }
        let check = |on: bool| if on { NSControlStateValueOn } else { NSControlStateValueOff };
        items.mute.setEnabled(spec.mute_enabled);
        items.mute.setState(check(spec.muted));
        items.shuffle.setEnabled(spec.shuffle_enabled);
        items.shuffle.setState(check(spec.shuffle));
        items.repeat.setEnabled(spec.repeat_enabled);
        items.repeat.setState(check(spec.repeat));

        items.previous.setEnabled(spec.previous_enabled);
        items.next.setEnabled(spec.next_enabled);
        items.play_pause.setEnabled(spec.play_pause_enabled);
        let (title, image) = match spec.play_pause {
            PlayPauseLine::Play => (Text::Play.get(), "play.fill"),
            PlayPauseLine::Pause => (Text::Pause.get(), "pause.fill"),
        };
        set_title(&items.play_pause, title);
        items.play_pause.setImage(symbol(image).as_deref());

        set_title(&items.updates, &spec.updates.title());
        items.updates.setEnabled(spec.updates.enabled());
        self.lay_out_alerts(spec);
    }

    /// The alert lines, last: they wrap to the width that the other lines
    /// give the menu (their views ask for less).
    fn lay_out_alerts(&self, spec: &MenuSpec) {
        let items = &self.items;
        let state_column = spec.muted || spec.shuffle || spec.repeat;
        let lines = [
            (&items.error, spec.error.as_deref()),
            (&items.automation, spec.allow_automation.then(|| Text::AllowAutomation.get())),
            (&items.local_network, spec.allow_local_network.then(|| Text::AllowLocalNetwork.get())),
            (&items.media_keys, spec.allow_media_keys.then(|| Text::AllowMediaKeys.get())),
        ];
        for (line, _) in &lines {
            line.item.setHidden(true);
        }
        let width = self.menu.size().width;
        for (line, text) in lines {
            if let Some(text) = text {
                line.set(text, width, state_column);
                line.item.setHidden(false);
            }
        }
    }

    fn apply_icon(&mut self, icon: IconChoice) {
        let index = icon.step.map_or(0, |step| usize::from(step.min(10)) + 1);
        let image = if icon.warning {
            let volume = &self.volume_images[index];
            self.warning_images[index]
                .get_or_insert_with(|| {
                    let (one, two) = WARNING_IMAGE;
                    warning_image(volume, &template_image(one, two))
                })
                .clone()
        } else {
            self.volume_images[index].clone()
        };
        match self.status_item.button(self.mtm) {
            Some(button) => button.setImage(Some(&image)),
            None => warn!("tray icon: the status item has no button"),
        }
        debug!("tray icon: {}{}", icon.step.map_or("no volume".into(), |s| format!("{} %", u16::from(s) * 10)), if icon.warning { ", warning" } else { "" });
    }
}
