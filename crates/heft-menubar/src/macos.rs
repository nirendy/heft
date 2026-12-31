use crate::drawing::{BAR_HEIGHT, Picture, Slot, draw};
use crate::items::{HostReadings, Item, MeterText, items_for, text_for};
use crate::popup::POPUP_CORNER;
use crate::unfold::Unfold;
use crate::{Link, Look, OpenPopup, POPUP_ROOM, POPUP_TITLE, popup_id};
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use heft_core::{HostId, Resource};
use heft_ui::meters::{HostStyle, Panel};
use heft_ui::readings::low_battery;
use heft_ui::tr;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationWillTerminateNotification, NSEvent,
    NSEventMask, NSFloatingWindowLevel, NSImage, NSPopUpMenuWindowLevel, NSScreen, NSStatusBar,
    NSStatusBarButton, NSStatusItem, NSWindow, NSWindowCollectionBehavior, NSWorkspace,
};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSPoint, NSRect, NSString, NSUserDefaults,
};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::{Duration, Instant};

const LEAST_WIDTH: f64 = 26.0;
const QUIET_SYMBOL: &str = "gauge.with.dots.needle.33percent";
const POPUP_GAP: f64 = 4.0;
const FIRST_POSITION: f64 = 300.0;
const SCREEN_MARGIN: f64 = 8.0;
const LONGEST_PRESS_SECS: f64 = 1.0;
const PRESS_SLOP: f64 = 6.0;
const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
const REOPEN_EVENT: u32 = u32::from_be_bytes(*b"rapp");

struct Shown {
    item: Retained<NSStatusItem>,
    drawn: Option<Drawn>,
    slots: Vec<Slot>,
    width: f64,
}

#[derive(PartialEq)]
struct Drawn {
    style: HostStyle,
    hosts: Vec<HostReadings>,
    openness: f64,
}

struct Bar {
    link: Arc<Link>,
    target: Retained<ClickTarget>,
    items: BTreeMap<String, Shown>,
    unfolds: BTreeMap<HostId, Unfold>,
    looked: Option<Instant>,
    monitors: Vec<Retained<AnyObject>>,
    heights: BTreeMap<Panel, f64>,
    dismissed: Option<Dismissed>,
    grip: Option<NSPoint>,
    next_refresh: Option<Instant>,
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
                Some(slot) => toggle_popup(&slot),
                None => show_window(),
            }
        }

        #[unsafe(method(willTerminate:))]
        fn will_terminate(&self, _notification: &NSNotification) {
            remove();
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

fn clicked_slot(button: &NSStatusBarButton) -> Option<Slot> {
    let event = NSApplication::sharedApplication(button.mtm()).currentEvent()?;
    let at = button.convertPoint_fromView(event.locationInWindow(), None);
    BAR.with_borrow(|bar| {
        let mut items = bar.as_ref()?.items.values();
        let shown =
            items.find(|shown| shown.item.button(button.mtm()).as_deref() == Some(button))?;
        let room = button.bounds().size;
        let left = at.x - (room.width - shown.width) / 2.0;
        let top = at.y - (room.height - BAR_HEIGHT) / 2.0;
        let under = |slot: &&Slot| left < slot.left + slot.width && top < slot.bottom;
        let slot = shown.slots.iter().find(under).or(shown.slots.last())?;
        Some(slot.clone())
    })
}

pub fn install(link: Arc<Link>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let target = ClickTarget::new(mtm);
    unsafe {
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
            &target,
            sel!(willTerminate:),
            Some(NSApplicationWillTerminateNotification),
            None,
        );
    }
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
        unfolds: BTreeMap::new(),
        looked: None,
        monitors: Vec::new(),
        heights: BTreeMap::new(),
        dismissed: None,
        grip: None,
        next_refresh: None,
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
    unsafe { NSNotificationCenter::defaultCenter().removeObserver(&bar.target) };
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
        let now = Instant::now();
        let looked = bar.looked.replace(now);
        let still = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        let mut next_change: Option<Duration> = None;
        for (place, spec) in wanted.into_iter().rev().enumerate() {
            let hosts = readings_of(&spec, &bar.link, &look);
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
                    drawn: None,
                    slots: Vec::new(),
                    width: 0.0,
                }
            });
            let mut openness = 0.0;
            if let (HostStyle::Unfold, [host]) = (spec.style, &hosts[..]) {
                let unfold = bar.unfolds.entry(host.machine.clone()).or_default();
                if host.answers {
                    unfold.notice(host, now, looked);
                }
                openness = unfold.openness(now);
                if still {
                    openness = openness.ceil();
                }
                next_change = next_change.into_iter().chain(unfold.next_change(now)).min();
            }
            let drawn = Drawn {
                style: spec.style,
                hosts,
                openness,
            };
            if shown.drawn.as_ref() == Some(&drawn) {
                continue;
            }
            let about = NSString::from_str(&tooltip(&drawn.hosts));
            let Picture { image, slots } = if drawn.hosts.is_empty() {
                Picture {
                    image: quiet_image(),
                    slots: Vec::new(),
                }
            } else {
                draw(drawn.style, &drawn.hosts, openness)
            };
            image.setAccessibilityDescription(Some(&about));
            shown.width = image.size().width;
            let width = shown.width.max(LEAST_WIDTH);
            if (shown.item.length() - width).abs() >= 0.5 {
                shown.item.setLength(width);
            }
            if let Some(button) = shown.item.button(mtm) {
                button.setImage(Some(&image));
                button.setToolTip(Some(&about));
            }
            shown.drawn = Some(drawn);
            shown.slots = slots;
        }
        if let Some(wait) = next_change {
            refresh_after(bar, now, wait);
        }
        if bar.link.open.lock().is_some() {
            bar.link.ctx.request_repaint_of(popup_id());
        }
    });
}

fn quiet_image() -> Retained<NSImage> {
    let name = NSString::from_str(QUIET_SYMBOL);
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&name, None).unwrap_or_default()
}

fn refresh_after(bar: &mut Bar, now: Instant, wait: Duration) {
    let at = now + wait;
    if bar.next_refresh.is_some_and(|next| next <= at) {
        return;
    }
    let work = move || {
        BAR.with_borrow_mut(|bar| {
            if let Some(bar) = bar {
                bar.next_refresh.take_if(|next| *next == at);
            }
        });
        refresh();
    };
    let planned = DispatchTime::try_from(wait)
        .is_ok_and(|when| DispatchQueue::main().after(when, work).is_ok());
    if planned {
        bar.next_refresh = Some(at);
    }
}

fn readings_of(spec: &Item, link: &Link, look: &Look) -> Vec<HostReadings> {
    let hosts = spec.hosts.iter().map(|host| {
        let sample = link.feed.latest(&host.machine);
        let read = |meter: &Panel| (*meter, text_for(*meter, sample.as_deref(), look));
        HostReadings {
            machine: host.machine.clone(),
            name: host.name.clone(),
            code: host.code.clone(),
            answers: sample.is_some(),
            has_battery: link.feed.has_battery(&host.machine),
            readings: host.meters.iter().map(read).collect(),
        }
    });
    hosts.collect()
}

fn tooltip(hosts: &[HostReadings]) -> String {
    if hosts.is_empty() {
        return tr!(menu_bar_quiet).to_owned();
    }
    let about = hosts.iter().map(|host| {
        let mut lines: Vec<String> = host.name.iter().cloned().collect();
        lines.extend(host.readings.iter().map(|(meter, text)| {
            format!(
                tr!(meter_tooltip_fmt),
                meter = meter.label(),
                value = full_value(*meter, text)
            )
        }));
        lines.join("\n")
    });
    about.collect::<Vec<_>>().join("\n\n")
}

fn full_value(meter: Panel, text: &MeterText) -> String {
    match meter {
        Panel::Of(Resource::Network) => format!("↑ {} ↓ {}", text.caption, text.value),
        _ => text.value.clone(),
    }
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

fn anchor(mtm: MainThreadMarker, slot: &Slot) -> Option<NSRect> {
    BAR.with_borrow(|bar| {
        let mut items = bar.as_ref()?.items.values();
        let shown = items.find(|shown| shown.slots.contains(slot))?;
        let mut frame = shown.item.button(mtm)?.window()?.frame();
        let margin = (frame.size.width - shown.width) / 2.0;
        frame.origin.x += margin + slot.left;
        frame.size.width = slot.width;
        Some(frame)
    })
}

fn toggle_popup(slot: &Slot) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let (machine, meter) = (&slot.machine, slot.meter);
    let opened_here = |open: &OpenPopup| {
        open.machine == *machine && (slot.whole_host || open.opened_from == meter)
    };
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
    let (Some(popup), Some(anchor)) = (window(mtm, true), anchor(mtm, slot)) else {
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
        bar.link.feed.read_processes_of(Some(machine));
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
