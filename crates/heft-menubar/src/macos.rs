use crate::items::{Item, MeterText, items_for, text_for};
use crate::popup::POPUP_CORNER;
use crate::{Link, OpenPopup, POPUP_ROOM, POPUP_TITLE, popup_id};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use heft_core::{HostId, Resource};
use heft_ui::meters::Panel;
use heft_ui::readings::low_battery;
use heft_ui::tr;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSColor, NSEvent, NSEventMask,
    NSFloatingWindowLevel, NSFont, NSFontAttributeName, NSFontWeightMedium, NSFontWeightSemibold,
    NSForegroundColorAttributeName, NSImage, NSPopUpMenuWindowLevel, NSScreen, NSStatusBar,
    NSStatusBarButton, NSStatusItem, NSStringDrawing, NSWindow, NSWindowCollectionBehavior,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString, NSUserDefaults};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ptr::NonNull;
use std::sync::Arc;

const BAR_HEIGHT: f64 = 22.0;
const LEAST_WIDTH: f64 = 26.0;
const QUIET_SYMBOL: &str = "gauge.with.dots.needle.33percent";
const NAME_MARGIN: f64 = 4.0;
const POPUP_GAP: f64 = 4.0;
const FIRST_POSITION: f64 = 300.0;
const SCREEN_MARGIN: f64 = 8.0;
const LONGEST_PRESS_SECS: f64 = 1.0;
const PRESS_SLOP: f64 = 6.0;
const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
const REOPEN_EVENT: u32 = u32::from_be_bytes(*b"rapp");

struct Shown {
    item: Retained<NSStatusItem>,
    spec: Item,
    texts: Vec<MeterText>,
    slots: Vec<Slot>,
    fresh: bool,
}

#[derive(Clone, Copy)]
struct Slot {
    meter: Panel,
    left: f64,
    width: f64,
}

struct Bar {
    link: Arc<Link>,
    target: Retained<ClickTarget>,
    items: BTreeMap<String, Shown>,
    monitors: Vec<Retained<AnyObject>>,
    heights: BTreeMap<Panel, f64>,
    dismissed: Option<Dismissed>,
    grip: Option<NSPoint>,
}

#[derive(Clone, Copy)]
struct Press {
    at: f64,
    place: NSPoint,
}

struct Dismissed {
    popup: OpenPopup,
    press: Press,
}

impl Press {
    fn of(event: &NSEvent) -> Self {
        Self {
            at: event.timestamp(),
            place: NSEvent::mouseLocation(),
        }
    }

    fn is_same_as(&self, later: &Self) -> bool {
        let (across, along) = (later.place.x - self.place.x, later.place.y - self.place.y);
        (0.0..LONGEST_PRESS_SECS).contains(&(later.at - self.at))
            && across.hypot(along) < PRESS_SLOP
    }
}

thread_local! {
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HeftMenuBarTarget"]
    struct ClickTarget;

    impl ClickTarget {
        #[unsafe(method(clicked:))]
        fn clicked(&self, sender: &NSStatusBarButton) {
            match clicked_slot(sender) {
                Some((machine, slot)) => toggle_popup(machine, slot),
                None => show_window(),
            }
        }

        #[unsafe(method(reopened:reply:))]
        fn reopened(&self, _event: &AnyObject, _reply: &AnyObject) {
            show_window();
        }
    }
);

impl ClickTarget {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

fn clicked_slot(button: &NSStatusBarButton) -> Option<(HostId, Slot)> {
    let event = NSApplication::sharedApplication(button.mtm()).currentEvent()?;
    let at = button.convertPoint_fromView(event.locationInWindow(), None);
    BAR.with_borrow(|bar| {
        let mut items = bar.as_ref()?.items.values();
        let shown =
            items.find(|shown| shown.item.button(button.mtm()).as_deref() == Some(button))?;
        let margin = (button.bounds().size.width - shown.width()) / 2.0;
        let under = |slot: &&Slot| at.x < margin + slot.left + slot.width;
        let slot = shown.slots.iter().find(under).or(shown.slots.last())?;
        Some((shown.spec.machine.clone(), *slot))
    })
}

impl Shown {
    fn width(&self) -> f64 {
        self.slots.last().map_or(0.0, |slot| slot.left + slot.width)
    }
}

pub fn install(link: Arc<Link>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let target = ClickTarget::new(mtm);
    let events: *mut AnyObject =
        unsafe { msg_send![objc2::class!(NSAppleEventManager), sharedAppleEventManager] };
    let _: () = unsafe {
        msg_send![
            events,
            setEventHandler: &*target,
            andSelector: sel!(reopened:reply:),
            forEventClass: CORE_EVENT_CLASS,
            andEventID: REOPEN_EVENT
        ]
    };
    BAR.set(Some(Bar {
        link,
        target,
        items: BTreeMap::new(),
        monitors: Vec::new(),
        heights: BTreeMap::new(),
        dismissed: None,
        grip: None,
    }));
    refresh();
}

fn position_setting(key: &str) -> Retained<NSString> {
    NSString::from_str(&["NSStatusItem", "Preferred", "Position", key].join(" "))
}

fn take_down(key: &str, shown: &Shown) {
    let saved = NSUserDefaults::standardUserDefaults();
    let setting = position_setting(key);
    let place = saved.objectForKey(&setting);
    NSStatusBar::systemStatusBar().removeStatusItem(&shown.item);
    if let Some(place) = place {
        unsafe { saved.setObject_forKey(Some(&place), &setting) };
    }
}

fn suggest_place(key: &str, place: usize) {
    let saved = NSUserDefaults::standardUserDefaults();
    let position = position_setting(key);
    if saved.objectForKey(&position).is_none() {
        saved.setDouble_forKey(FIRST_POSITION + place as f64, &position);
    }
}

pub fn remove() {
    close_popup();
    let Some(bar) = BAR.take() else {
        return;
    };
    for (key, shown) in &bar.items {
        take_down(key, shown);
    }
}

pub fn refresh_soon() {
    DispatchQueue::main().exec_async(refresh);
}

fn refresh() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    BAR.with_borrow_mut(|bar| {
        let Some(bar) = bar else {
            return;
        };
        let look = bar.link.look.lock().clone();
        let open = bar.link.open.lock().clone();
        let held = |machine: &HostId, panel| {
            open.as_ref()
                .is_some_and(|open| open.machine == *machine && open.opened_from == panel)
        };
        let wanted = items_for(
            &look,
            |machine, meter, rule| {
                held(machine, Panel::Of(meter)) || bar.link.feed.shows(machine, meter, rule)
            },
            |machine| {
                held(machine, Panel::Battery)
                    || bar
                        .link
                        .feed
                        .latest(machine)
                        .is_some_and(|s| low_battery(&s.hardware, look.battery_alert_pct))
            },
        );
        let status_bar = NSStatusBar::systemStatusBar();
        bar.items.retain(|key, shown| {
            let kept = wanted.iter().any(|spec| spec.key == *key);
            if !kept {
                take_down(key, shown);
            }
            kept
        });
        for (place, spec) in wanted.into_iter().rev().enumerate() {
            let sample = bar.link.feed.latest(&spec.machine);
            let texts: Vec<MeterText> = spec
                .meters
                .iter()
                .map(|meter| text_for(*meter, sample.as_deref(), &look))
                .collect();
            let shown = bar.items.entry(spec.key.clone()).or_insert_with(|| {
                suggest_place(&spec.key, place);
                let item = status_bar.statusItemWithLength(0.0);
                item.setAutosaveName(Some(&NSString::from_str(&spec.key)));
                if let Some(button) = item.button(mtm) {
                    unsafe {
                        button.setTarget(Some(&bar.target));
                        button.setAction(Some(sel!(clicked:)));
                    }
                }
                Shown {
                    item,
                    spec: spec.clone(),
                    texts: Vec::new(),
                    slots: Vec::new(),
                    fresh: true,
                }
            });
            if !shown.fresh && shown.texts == texts && shown.spec == spec {
                continue;
            }
            let (image, slots) = if spec.meters.is_empty() {
                (quiet_image(), Vec::new())
            } else {
                draw(&spec, &texts)
            };
            let width = image.size().width.max(LEAST_WIDTH);
            if (shown.item.length() - width).abs() >= 0.5 {
                shown.item.setLength(width);
            }
            if let Some(button) = shown.item.button(mtm) {
                button.setImage(Some(&image));
                let tooltip = NSString::from_str(&tooltip(&spec, &texts));
                button.setToolTip(Some(&tooltip));
            }
            (shown.spec, shown.texts, shown.slots) = (spec, texts, slots);
            shown.fresh = false;
        }
        if bar.link.open.lock().is_some() {
            bar.link.ctx.request_repaint_of(popup_id());
        }
    });
}

fn quiet_image() -> Retained<NSImage> {
    let name = NSString::from_str(QUIET_SYMBOL);
    let about = NSString::from_str(tr!(menu_bar_quiet));
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&name, Some(&about))
        .unwrap_or_default()
}

fn tooltip(spec: &Item, texts: &[MeterText]) -> String {
    if spec.meters.is_empty() {
        return tr!(menu_bar_quiet).to_owned();
    }
    let mut lines: Vec<String> = spec.name.iter().cloned().collect();
    for (meter, text) in spec.meters.iter().zip(texts) {
        let value = &text.value;
        lines.push(format!(
            tr!(meter_tooltip_fmt),
            meter = meter.label(),
            value = value
        ));
    }
    lines.join("\n")
}

fn width_of(meter: Panel) -> f64 {
    match meter {
        Panel::Of(Resource::Network) => 62.0,
        _ => 34.0,
    }
}

#[derive(Clone, Copy)]
enum Place {
    Left,
    Center,
    Right,
}

struct Line {
    text: Retained<NSString>,
    font: Retained<NSFont>,
    top: f64,
    alert: bool,
    slot: (f64, f64),
    place: Place,
}

impl Line {
    fn new(text: &str, (size, weight): (f64, f64), top: f64, slot: (f64, f64)) -> Self {
        Self {
            text: NSString::from_str(text),
            font: NSFont::monospacedDigitSystemFontOfSize_weight(size, weight),
            top,
            alert: false,
            slot,
            place: Place::Center,
        }
    }

    fn style(&self) -> Retained<NSDictionary<NSString, AnyObject>> {
        let color = if self.alert {
            NSColor::systemRedColor()
        } else {
            NSColor::labelColor()
        };
        let keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
        let values: [&AnyObject; 2] = [&self.font, &color];
        NSDictionary::from_slices(&keys, &values)
    }

    fn size(&self) -> NSSize {
        unsafe { self.text.sizeWithAttributes(Some(&self.style())) }
    }

    fn draw(&self) {
        let (left, width) = self.slot;
        let spare = width - self.size().width;
        let left = match self.place {
            Place::Left => left,
            Place::Center => left + spare / 2.0,
            Place::Right => left + spare - 1.0,
        };
        let at = NSPoint::new(left, self.top);
        unsafe {
            self.text
                .drawAtPoint_withAttributes(at, Some(&self.style()));
        }
    }
}

fn draw(spec: &Item, texts: &[MeterText]) -> (Retained<NSImage>, Vec<Slot>) {
    let (medium, semibold) = unsafe { (NSFontWeightMedium, NSFontWeightSemibold) };
    let mut lines = Vec::new();
    let mut width = 0.0;
    if let Some(name) = &spec.name {
        let mut line = Line::new(name, (11.0, medium), 0.0, (NAME_MARGIN, 0.0));
        let size = line.size();
        line.top = (BAR_HEIGHT - size.height) / 2.0;
        line.place = Place::Left;
        width = size.width.ceil() + 2.0 * NAME_MARGIN;
        lines.push(line);
    }
    let mut slots = Vec::new();
    for (meter, text) in spec.meters.iter().zip(texts) {
        let slot = (width, width_of(*meter));
        let mut pair = if *meter == Panel::Of(Resource::Network) {
            let (up, down) = (&text.caption, &text.value);
            [
                Line::new(&format!("{up} ↑"), (9.0, medium), 0.0, slot),
                Line::new(&format!("{down} ↓"), (9.0, medium), 10.5, slot),
            ]
        } else {
            [
                Line::new(&text.caption, (7.5, semibold), 1.0, slot),
                Line::new(&text.value, (12.0, medium), 8.0, slot),
            ]
        };
        if *meter == Panel::Of(Resource::Network) {
            pair.iter_mut().for_each(|line| line.place = Place::Right);
        }
        pair[1].alert = text.alert;
        lines.extend(pair);
        slots.push(Slot {
            meter: *meter,
            left: slot.0,
            width: slot.1,
        });
        width += slot.1;
    }
    let block = RcBlock::new(move |_: NSRect| {
        lines.iter().for_each(Line::draw);
        Bool::YES
    });
    let size = NSSize::new(width, BAR_HEIGHT);
    let image = NSImage::imageWithSize_flipped_drawingHandler(size, true, &block);
    image.setTemplate(!texts.iter().any(|text| text.alert));
    (image, slots)
}

fn window(mtm: MainThreadMarker, popup: bool) -> Option<Retained<NSWindow>> {
    NSApplication::sharedApplication(mtm)
        .windows()
        .into_iter()
        .find(|window| {
            let title = window.title().to_string();
            if popup {
                title == POPUP_TITLE
            } else {
                title == tr!(heft_multi_lens_resource_explorer)
            }
        })
}

fn anchor(mtm: MainThreadMarker, machine: &HostId, slot: Slot) -> Option<NSRect> {
    BAR.with_borrow(|bar| {
        let mut items = bar.as_ref()?.items.values();
        let holds = |shown: &&Shown| {
            shown.spec.machine == *machine && shown.spec.meters.contains(&slot.meter)
        };
        let shown = items.find(holds)?;
        let mut frame = shown.item.button(mtm)?.window()?.frame();
        let margin = (frame.size.width - shown.width()) / 2.0;
        frame.origin.x += margin + slot.left;
        frame.size.width = slot.width;
        Some(frame)
    })
}

fn toggle_popup(machine: HostId, slot: Slot) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let meter = slot.meter;
    let opened_here = |open: &OpenPopup| open.machine == machine && open.opened_from == meter;
    let press = NSApplication::sharedApplication(mtm)
        .currentEvent()
        .map(|event| Press::of(&event));
    let (open, dismissed) = BAR.with_borrow_mut(|bar| {
        bar.as_mut().map_or((None, None), |bar| {
            (bar.link.open.lock().clone(), bar.dismissed.take())
        })
    });
    if open.as_ref().is_some_and(opened_here) {
        close_popup();
        return;
    }
    let closed_by_this_press = dismissed.zip(press).is_some_and(|(dismissed, press)| {
        opened_here(&dismissed.popup) && dismissed.press.is_same_as(&press)
    });
    if closed_by_this_press {
        return;
    }
    let (Some(popup), Some(anchor)) = (window(mtm, true), anchor(mtm, &machine, slot)) else {
        return;
    };
    let screen = NSScreen::screens(mtm)
        .into_iter()
        .map(|screen| (screen.frame(), screen.visibleFrame()))
        .find(|(screen, _)| {
            anchor.origin.x >= screen.origin.x
                && anchor.origin.x < screen.origin.x + screen.size.width
                && anchor.origin.y >= screen.origin.y
                && anchor.origin.y <= screen.origin.y + screen.size.height
        });
    let top = anchor.origin.y - POPUP_GAP;
    let room = screen.map_or(f64::from(POPUP_ROOM), |(_, visible)| {
        top - visible.origin.y - SCREEN_MARGIN
    });
    let height = BAR.with_borrow_mut(|bar| {
        let bar = bar.as_mut()?;
        *bar.link.open.lock() = Some(OpenPopup {
            machine: machine.clone(),
            opened_from: meter,
            panel: meter,
            pinned: false,
        });
        bar.grip = None;
        *bar.link.room.lock() = room as f32;
        bar.link.feed.read_processes_of(Some(&machine));
        bar.heights.get(&meter).copied()
    });
    let mut frame = popup.frame();
    frame.size.height = height.unwrap_or(frame.size.height).min(room);
    let middle = anchor.origin.x + anchor.size.width / 2.0;
    let mut left = middle - frame.size.width / 2.0;
    if let Some((screen, _)) = screen {
        let right_edge = screen.origin.x + screen.size.width - SCREEN_MARGIN;
        left = left
            .min(right_edge - frame.size.width)
            .max(screen.origin.x + SCREEN_MARGIN);
    }
    frame.origin = NSPoint::new(left, top - frame.size.height);
    popup.setLevel(NSPopUpMenuWindowLevel);
    popup.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    popup.setExcludedFromWindowsMenu(true);
    round_corners(&popup);
    popup.setFrame_display(frame, true);
    popup.orderFrontRegardless();
    watch_outside_clicks();
    BAR.with_borrow(|bar| {
        if let Some(bar) = bar {
            bar.link.load_disk_for_lens();
            bar.link.ctx.request_repaint_of(popup_id());
        }
    });
}

pub fn grab_popup() {
    let Some(popup) = MainThreadMarker::new().and_then(|mtm| window(mtm, true)) else {
        return;
    };
    let (mouse, origin) = (NSEvent::mouseLocation(), popup.frame().origin);
    BAR.with_borrow_mut(|bar| {
        let Some(bar) = bar else {
            return;
        };
        bar.grip = Some(NSPoint::new(mouse.x - origin.x, mouse.y - origin.y));
        if let Some(open) = &mut *bar.link.open.lock() {
            open.pinned = true;
        }
    });
    popup.setLevel(NSFloatingWindowLevel);
    stop_watching();
}

pub fn move_popup() {
    let grip = BAR.with_borrow(|bar| bar.as_ref()?.grip);
    let popup = MainThreadMarker::new().and_then(|mtm| window(mtm, true));
    let (Some(grip), Some(popup)) = (grip, popup) else {
        return;
    };
    let mouse = NSEvent::mouseLocation();
    popup.setFrameOrigin(NSPoint::new(mouse.x - grip.x, mouse.y - grip.y));
}

fn round_corners(popup: &NSWindow) {
    let Some(view) = popup.contentView() else {
        return;
    };
    view.setWantsLayer(true);
    unsafe {
        let layer: *mut AnyObject = msg_send![&*view, layer];
        if !layer.is_null() {
            let _: () = msg_send![layer, setCornerRadius: f64::from(POPUP_CORNER)];
            let _: () = msg_send![layer, setMasksToBounds: true];
        }
    }
}

fn watch_outside_clicks() {
    let mask = NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown;
    let elsewhere = RcBlock::new(|event: NonNull<NSEvent>| {
        let press = Press::of(unsafe { event.as_ref() });
        let Some(popup) = close_popup() else {
            return;
        };
        BAR.with_borrow_mut(|bar| {
            if let Some(bar) = bar {
                bar.dismissed = Some(Dismissed { popup, press });
            }
        });
    });
    let here = RcBlock::new(|event: NonNull<NSEvent>| -> *mut NSEvent {
        if let Some(mtm) = MainThreadMarker::new() {
            let clicked = unsafe { event.as_ref() }.window(mtm);
            let popup = window(mtm, true);
            let on_meter = clicked.as_ref().is_some_and(|clicked| {
                BAR.with_borrow(|bar| {
                    bar.as_ref().is_some_and(|bar| {
                        bar.items.values().any(|shown| {
                            shown
                                .item
                                .button(mtm)
                                .and_then(|button| button.window())
                                .as_ref()
                                == Some(clicked)
                        })
                    })
                })
            });
            if clicked != popup && !on_meter {
                close_popup();
            }
        }
        event.as_ptr()
    });
    let monitors = [
        NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &elsewhere),
        unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &here) },
    ];
    stop_watching();
    BAR.with_borrow_mut(|bar| {
        if let Some(bar) = bar {
            bar.monitors.extend(monitors.into_iter().flatten());
        }
    });
}

fn stop_watching() {
    let monitors = BAR.with_borrow_mut(|bar| {
        bar.as_mut()
            .map(|bar| std::mem::take(&mut bar.monitors))
            .unwrap_or_default()
    });
    for monitor in monitors {
        unsafe { NSEvent::removeMonitor(&monitor) };
    }
}

pub fn dismiss_popup() {
    close_popup();
}

fn close_popup() -> Option<OpenPopup> {
    let mtm = MainThreadMarker::new()?;
    let was_open = BAR.with_borrow(|bar| {
        let bar = bar.as_ref()?;
        let open = bar.link.open.lock().take();
        bar.link.feed.read_processes_of(None);
        open
    });
    was_open.as_ref()?;
    stop_watching();
    if let Some(popup) = window(mtm, true) {
        popup.orderOut(None);
    }
    was_open
}

pub fn fit_popup(height: f32) {
    let height = f64::from(height.ceil());
    DispatchQueue::main().exec_async(move || {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        BAR.with_borrow_mut(|bar| {
            if let Some(bar) = bar
                && let Some(open) = &*bar.link.open.lock()
            {
                bar.heights.insert(open.panel, height);
            }
        });
        let Some(popup) = window(mtm, true) else {
            return;
        };
        let mut frame = popup.frame();
        if (frame.size.height - height).abs() >= 1.0 {
            frame.origin.y += frame.size.height - height;
            frame.size.height = height;
            popup.setFrame_display(frame, true);
        }
        popup.invalidateShadow();
    });
}

pub fn show_window() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    if let Some(window) = window(mtm, false) {
        if window.isMiniaturized() {
            window.deminiaturize(None);
        }
        window.makeKeyAndOrderFront(None);
    }
    app.activate();
}

pub fn hide_window() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    if let Some(window) = window(mtm, false) {
        window.orderOut(None);
    }
    leave_dock();
}

pub fn leave_dock() {
    if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    }
}

pub fn quit() {
    DispatchQueue::main().exec_async(|| {
        if let Some(mtm) = MainThreadMarker::new() {
            NSApplication::sharedApplication(mtm).terminate(None);
        }
    });
}
