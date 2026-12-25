use super::{Link, POPUP_TITLE, Reading, read_meter};
use crate::settings::Meter;
use crate::views::meter_popup::POPUP_CORNER;
use block2::RcBlock;
use dispatch2::DispatchQueue;
use heft_application::meters::ProcessSwitch;
use heft_ui::tr;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSColor, NSEvent, NSEventMask, NSFont,
    NSFontAttributeName, NSFontWeightMedium, NSFontWeightSemibold, NSForegroundColorAttributeName,
    NSImage, NSPopUpMenuWindowLevel, NSScreen, NSStatusBar, NSStatusItem, NSStringDrawing,
    NSWindow, NSWindowCollectionBehavior,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString, NSUserDefaults};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ptr::NonNull;
use std::sync::Arc;

const BAR_HEIGHT: f64 = 22.0;
const POPUP_GAP: f64 = 4.0;
const FIRST_POSITION: f64 = 300.0;
const SCREEN_MARGIN: f64 = 8.0;
const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
const REOPEN_EVENT: u32 = u32::from_be_bytes(*b"rapp");

struct Shown {
    item: Retained<NSStatusItem>,
    reading: Option<Reading>,
}

struct Bar {
    link: Arc<Link>,
    processes: ProcessSwitch,
    target: Retained<ClickTarget>,
    items: BTreeMap<Meter, Shown>,
    monitors: Vec<Retained<AnyObject>>,
    heights: BTreeMap<Meter, f64>,
}

thread_local! {
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
}

struct ClickIvars {
    meters: Vec<Meter>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HeftMenuBarTarget"]
    #[ivars = ClickIvars]
    struct ClickTarget;

    impl ClickTarget {
        #[unsafe(method(clicked:))]
        fn clicked(&self, sender: &AnyObject) {
            let tag: isize = unsafe { msg_send![sender, tag] };
            let meter = usize::try_from(tag)
                .ok()
                .and_then(|index| self.ivars().meters.get(index).copied());
            if let Some(meter) = meter {
                toggle_popup(meter);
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
        let this = Self::alloc(mtm).set_ivars(ClickIvars {
            meters: Meter::ALL.to_vec(),
        });
        unsafe { msg_send![super(this), init] }
    }
}

pub fn install(link: Arc<Link>, processes: ProcessSwitch) {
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
    suggest_order();
    BAR.set(Some(Bar {
        link,
        processes,
        target,
        items: BTreeMap::new(),
        monitors: Vec::new(),
        heights: BTreeMap::new(),
    }));
    refresh();
}

fn saved_name(meter: Meter) -> String {
    format!("heft-{meter:?}")
}

fn suggest_order() {
    let saved = NSUserDefaults::standardUserDefaults();
    for (index, meter) in Meter::ALL.into_iter().rev().enumerate() {
        let name = saved_name(meter);
        let key = ["NSStatusItem", "Preferred", "Position", &name].join(" ");
        let key = NSString::from_str(&key);
        if saved.objectForKey(&key).is_none() {
            saved.setDouble_forKey(FIRST_POSITION + index as f64, &key);
        }
    }
}

pub fn remove() {
    close_popup();
    let Some(bar) = BAR.take() else {
        return;
    };
    let status_bar = NSStatusBar::systemStatusBar();
    for shown in bar.items.values() {
        status_bar.removeStatusItem(&shown.item);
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
        let status_bar = NSStatusBar::systemStatusBar();
        bar.items.retain(|meter, shown| {
            let wanted = look.meters.contains(meter);
            if !wanted {
                status_bar.removeStatusItem(&shown.item);
            }
            wanted
        });
        let latest = bar.link.readings.lock().latest.clone();
        for (tag, meter) in Meter::ALL.into_iter().enumerate().rev() {
            if !look.meters.contains(&meter) {
                continue;
            }
            let shown = bar.items.entry(meter).or_insert_with(|| {
                let item = status_bar.statusItemWithLength(width_of(meter));
                item.setAutosaveName(Some(&NSString::from_str(&saved_name(meter))));
                if let Some(button) = item.button(mtm) {
                    button.setTag(tag as isize);
                    unsafe {
                        button.setTarget(Some(&bar.target));
                        button.setAction(Some(sel!(clicked:)));
                    }
                }
                Shown {
                    item,
                    reading: None,
                }
            });
            let reading = read_meter(meter, latest.as_deref(), &look);
            if shown.reading.as_ref() == Some(&reading) {
                continue;
            }
            if let Some(button) = shown.item.button(mtm) {
                button.setImage(Some(&draw(meter, &reading)));
                let tooltip = format!(
                    tr!(meter_tooltip_fmt),
                    meter = meter.label(),
                    value = reading.value
                );
                button.setToolTip(Some(&NSString::from_str(&tooltip)));
            }
            shown.reading = Some(reading);
        }
        if bar.link.open.lock().is_some() {
            bar.link.repaint_popup();
        }
    });
}

fn width_of(meter: Meter) -> f64 {
    match meter {
        Meter::Cpu | Meter::Memory | Meter::Disk => 34.0,
        Meter::Network => 62.0,
    }
}

struct Line {
    text: Retained<NSString>,
    font: Retained<NSFont>,
    top: f64,
    alert: bool,
}

fn draw(meter: Meter, reading: &Reading) -> Retained<NSImage> {
    let line = |text: &str, size: f64, weight: f64, top: f64, alert: bool| Line {
        text: NSString::from_str(text),
        font: NSFont::monospacedDigitSystemFontOfSize_weight(size, weight),
        top,
        alert,
    };
    let (medium, semibold) = unsafe { (NSFontWeightMedium, NSFontWeightSemibold) };
    let right_aligned = meter == Meter::Network;
    let lines = if right_aligned {
        [
            line(&format!("{} ↑", reading.caption), 9.0, medium, 0.0, false),
            line(&format!("{} ↓", reading.value), 9.0, medium, 10.5, false),
        ]
    } else {
        [
            line(&reading.caption, 7.5, semibold, 1.0, false),
            line(&reading.value, 12.0, medium, 8.0, reading.alert),
        ]
    };
    let width = width_of(meter);
    let block = RcBlock::new(move |_: NSRect| {
        for line in &lines {
            let color = if line.alert {
                NSColor::systemRedColor()
            } else {
                NSColor::labelColor()
            };
            let keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
            let values: [&AnyObject; 2] = [&line.font, &color];
            let attributes = NSDictionary::from_slices(&keys, &values);
            let size = unsafe { line.text.sizeWithAttributes(Some(&attributes)) };
            let left = if right_aligned {
                width - size.width - 1.0
            } else {
                (width - size.width) / 2.0
            };
            unsafe {
                line.text
                    .drawAtPoint_withAttributes(NSPoint::new(left, line.top), Some(&attributes));
            }
        }
        Bool::YES
    });
    let image =
        NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(width, BAR_HEIGHT), true, &block);
    image.setTemplate(!reading.alert);
    image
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

fn anchor(mtm: MainThreadMarker, meter: Meter) -> Option<NSRect> {
    BAR.with_borrow(|bar| {
        let button = bar.as_ref()?.items.get(&meter)?.item.button(mtm)?;
        Some(button.window()?.frame())
    })
}

fn toggle_popup(meter: Meter) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let open = BAR.with_borrow(|bar| bar.as_ref().and_then(|bar| *bar.link.open.lock()));
    if open == Some(meter) {
        close_popup();
        return;
    }
    let (Some(popup), Some(anchor)) = (window(mtm, true), anchor(mtm, meter)) else {
        return;
    };
    let height = BAR.with_borrow_mut(|bar| {
        let bar = bar.as_mut()?;
        *bar.link.open.lock() = Some(meter);
        bar.processes
            .set(matches!(meter, Meter::Cpu | Meter::Memory));
        bar.heights.get(&meter).copied()
    });
    let mut frame = popup.frame();
    frame.size.height = height.unwrap_or(frame.size.height);
    let bounds = NSScreen::screens(mtm)
        .into_iter()
        .map(|screen| screen.frame())
        .find(|screen| {
            anchor.origin.x >= screen.origin.x
                && anchor.origin.x < screen.origin.x + screen.size.width
                && anchor.origin.y >= screen.origin.y
                && anchor.origin.y <= screen.origin.y + screen.size.height
        });
    let middle = anchor.origin.x + anchor.size.width / 2.0;
    let mut left = middle - frame.size.width / 2.0;
    if let Some(screen) = bounds {
        let right_edge = screen.origin.x + screen.size.width - SCREEN_MARGIN;
        left = left
            .min(right_edge - frame.size.width)
            .max(screen.origin.x + SCREEN_MARGIN);
    }
    frame.origin = NSPoint::new(left, anchor.origin.y - POPUP_GAP - frame.size.height);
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
            bar.link.repaint_popup();
        }
    });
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
    let elsewhere = RcBlock::new(|_: NonNull<NSEvent>| close_popup());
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

pub fn close_popup() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let was_open = BAR.with_borrow(|bar| {
        let bar = bar.as_ref()?;
        let open = bar.link.open.lock().take();
        bar.processes.set(false);
        open
    });
    if was_open.is_none() {
        return;
    }
    stop_watching();
    if let Some(popup) = window(mtm, true) {
        popup.orderOut(None);
    }
}

pub fn fit_popup(height: f32) {
    let height = f64::from(height.ceil());
    DispatchQueue::main().exec_async(move || {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        BAR.with_borrow_mut(|bar| {
            if let Some(bar) = bar
                && let Some(meter) = *bar.link.open.lock()
            {
                bar.heights.insert(meter, height);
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
