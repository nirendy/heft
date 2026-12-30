use crate::items::{HostReadings, MeterText};
use heft_core::{HostId, Resource};
use heft_ui::meters::{HostStyle, Panel};
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2_app_kit::{
    NSBezierPath, NSColor, NSCompositingOperation, NSFont, NSFontAttributeName, NSFontWeightHeavy,
    NSFontWeightMedium, NSFontWeightSemibold, NSForegroundColorAttributeName, NSGraphicsContext,
    NSImage, NSImageSymbolConfiguration, NSStringDrawing,
};
use objc2_core_graphics::{CGBlendMode, CGContext};
use objc2_foundation::{NSArray, NSDictionary, NSPoint, NSRect, NSSize, NSString};

pub const BAR_HEIGHT: f64 = 22.0;
const MIDDLE: f64 = BAR_HEIGHT / 2.0;
const NAME_MARGIN: f64 = 4.0;
const CAPTION_MIDDLE: f64 = 5.5;
const VALUE_MIDDLE: f64 = 15.2;
const FAINT: f64 = 0.35;
const TILE: NSSize = NSSize::new(19.0, 16.0);
const SMALL_TILE: NSSize = NSSize::new(14.0, 9.5);
const RING_WIDTH: f64 = 21.0;
const RING_RADIUS: f64 = 9.0;
const RING_LINE: f64 = 2.6;
const RING_GAP_DEGREES: f64 = 20.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Slot {
    pub machine: HostId,
    pub meter: Panel,
    pub left: f64,
    pub width: f64,
    pub bottom: f64,
    pub whole_host: bool,
}

pub struct Picture {
    pub image: Retained<NSImage>,
    pub slots: Vec<Slot>,
}

#[derive(Clone, Copy, PartialEq)]
enum Tint {
    Normal,
    Faint,
    Alert,
}

impl Tint {
    fn of_reading(text: &MeterText) -> Self {
        if text.alert {
            Self::Alert
        } else {
            Self::Normal
        }
    }

    fn of_host(host: &HostReadings) -> Self {
        if host.answers && host.readings.iter().any(|(_, text)| text.alert) {
            Self::Alert
        } else {
            Self::of_answer(host)
        }
    }

    fn of_answer(host: &HostReadings) -> Self {
        if host.answers {
            Self::Normal
        } else {
            Self::Faint
        }
    }

    fn color(self) -> Retained<NSColor> {
        match self {
            Self::Normal => NSColor::labelColor(),
            Self::Faint => NSColor::labelColor().colorWithAlphaComponent(FAINT),
            Self::Alert => NSColor::systemRedColor(),
        }
    }
}

struct Text {
    text: Retained<NSString>,
    font: Retained<NSFont>,
    tint: Tint,
}

impl Text {
    fn new(text: &str, size: f64, weight: f64) -> Self {
        Self {
            text: NSString::from_str(text),
            font: NSFont::monospacedDigitSystemFontOfSize_weight(size, weight),
            tint: Tint::Normal,
        }
    }

    fn tinted(mut self, tint: Tint) -> Self {
        self.tint = tint;
        self
    }

    fn style(&self) -> Retained<NSDictionary<NSString, AnyObject>> {
        let color = self.tint.color();
        let keys = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
        let values: [&AnyObject; 2] = [&self.font, &color];
        NSDictionary::from_slices(&keys, &values)
    }

    fn size(&self) -> NSSize {
        unsafe { self.text.sizeWithAttributes(Some(&self.style())) }
    }

    fn draw(&self, left: f64, middle: f64) {
        let at = NSPoint::new(left, middle - self.size().height / 2.0);
        unsafe {
            self.text
                .drawAtPoint_withAttributes(at, Some(&self.style()));
        }
    }
}

enum Mark {
    Text {
        text: Text,
        left: f64,
        middle: f64,
    },
    Symbol {
        image: Retained<NSImage>,
        left: f64,
        middle: f64,
    },
    Tile {
        code: Text,
        frame: NSRect,
        tint: Tint,
    },
    Arc {
        left: f64,
        from: f64,
        to: f64,
        tint: Tint,
        track: bool,
    },
}

impl Mark {
    fn draw(&self) {
        match self {
            Self::Text { text, left, middle } => text.draw(*left, *middle),
            Self::Symbol {
                image,
                left,
                middle,
            } => {
                let size = image.size();
                let at = NSPoint::new(*left, middle - size.height / 2.0);
                unsafe {
                    image.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
                        NSRect::new(at, size),
                        NSRect::ZERO,
                        NSCompositingOperation::SourceOver,
                        1.0,
                        true,
                        None,
                    );
                }
            }
            Self::Tile { code, frame, tint } => draw_tile(code, *frame, *tint),
            Self::Arc {
                left,
                from,
                to,
                tint,
                track,
            } => {
                let color = tint.color();
                if *track {
                    color.colorWithAlphaComponent(FAINT).setStroke();
                } else {
                    color.setStroke();
                }
                let path = NSBezierPath::bezierPath();
                path.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle_clockwise(
                    NSPoint::new(left + RING_WIDTH / 2.0, MIDDLE),
                    RING_RADIUS,
                    *from,
                    *to,
                    false,
                );
                path.setLineWidth(RING_LINE);
                path.stroke();
            }
        }
    }
}

fn draw_tile(code: &Text, frame: NSRect, tint: Tint) {
    let Some(context) = NSGraphicsContext::currentContext().map(|context| context.CGContext())
    else {
        return;
    };
    let context = Some(&*context);
    unsafe { CGContext::begin_transparency_layer(context, None) };
    let corner = frame.size.height * 0.26;
    tint.color().setFill();
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(frame, corner, corner).fill();
    if tint != Tint::Alert {
        CGContext::set_blend_mode(context, CGBlendMode::DestinationOut);
    }
    code.draw(
        frame.origin.x + (frame.size.width - code.size().width) / 2.0,
        frame.origin.y + frame.size.height / 2.0,
    );
    CGContext::end_transparency_layer(context);
}

fn symbol(name: &str, points: f64) -> Retained<NSImage> {
    let weight = unsafe { NSFontWeightSemibold };
    let size = NSImageSymbolConfiguration::configurationWithPointSize_weight(points, weight);
    let colors = NSArray::from_retained_slice(&[Tint::Normal.color()]);
    let paint = NSImageSymbolConfiguration::configurationWithPaletteColors(&colors);
    let name = NSString::from_str(name);
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&name, None)
        .and_then(|image| {
            image.imageWithSymbolConfiguration(&size.configurationByApplyingConfiguration(&paint))
        })
        .unwrap_or_else(|| NSImage::initWithSize(NSImage::alloc(), NSSize::ZERO))
}

fn meter_symbol(meter: Panel) -> &'static str {
    match meter {
        Panel::Of(Resource::Cpu) => "cpu",
        Panel::Of(Resource::Memory) => "memorychip",
        Panel::Of(Resource::Disk) => "internaldrive",
        Panel::Of(Resource::Network) => "network",
        Panel::Gpu => "display",
        Panel::Battery => "battery.25",
    }
}

fn pair_width(meter: Panel) -> f64 {
    match meter {
        Panel::Of(Resource::Network) => 62.0,
        _ => 34.0,
    }
}

fn steady_width(meter: Panel, size: f64, weight: f64) -> f64 {
    let usual = match meter {
        Panel::Of(Resource::Network) => "↓ 88.8 M",
        _ => "88%",
    };
    Text::new(usual, size, weight).size().width
}

#[derive(Default)]
struct Sheet {
    marks: Vec<Mark>,
    slots: Vec<Slot>,
    width: f64,
}

impl Sheet {
    fn text(&mut self, text: Text, left: f64, middle: f64) {
        self.marks.push(Mark::Text { text, left, middle });
    }

    fn slot(&mut self, host: &HostReadings, meter: Panel, left: f64) {
        self.push_slot(host, meter, left, false);
    }

    fn host_slot(&mut self, host: &HostReadings, left: f64) {
        if let Some((meter, _)) = host.worst() {
            self.push_slot(host, *meter, left, true);
        }
    }

    fn push_slot(&mut self, host: &HostReadings, meter: Panel, left: f64, whole_host: bool) {
        self.slots.push(Slot {
            machine: host.machine.clone(),
            meter,
            left,
            width: self.width - left,
            bottom: f64::INFINITY,
            whole_host,
        });
    }

    fn name(&mut self, host: &HostReadings) {
        if let Some(name) = &host.name {
            let name = Text::new(name, 11.0, unsafe { NSFontWeightMedium });
            let width = name.size().width.ceil();
            self.text(name, self.width + NAME_MARGIN, MIDDLE);
            self.width += width + 2.0 * NAME_MARGIN;
        }
    }

    fn pair(&mut self, host: &HostReadings, meter: Panel, reading: &MeterText) {
        let (medium, semibold) = unsafe { (NSFontWeightMedium, NSFontWeightSemibold) };
        let (left, width) = (self.width, pair_width(meter));
        self.width += width;
        let (caption, value) = (&reading.caption, &reading.value);
        if meter == Panel::Of(Resource::Network) {
            for (text, middle) in [(format!("{caption} ↑"), 5.5), (format!("{value} ↓"), 16.0)]
            {
                let text = Text::new(&text, 9.0, medium);
                let start = self.width - text.size().width - 1.0;
                self.text(text, start, middle);
            }
        } else {
            let caption = Text::new(caption, 7.5, semibold);
            let value = Text::new(value, 12.0, medium).tinted(Tint::of_reading(reading));
            for (text, middle) in [(caption, CAPTION_MIDDLE), (value, VALUE_MIDDLE)] {
                let start = left + (width - text.size().width) / 2.0;
                self.text(text, start, middle);
            }
        }
        self.slot(host, meter, left);
    }

    fn pairs(&mut self, host: &HostReadings) {
        for (meter, reading) in &host.readings {
            self.pair(host, *meter, reading);
        }
    }

    fn tile(&mut self, host: &HostReadings, tint: Tint) {
        self.tile_at(host, tint, TILE, 10.0, (self.width, MIDDLE));
        self.width += TILE.width;
    }

    fn tile_at(
        &mut self,
        host: &HostReadings,
        tint: Tint,
        size: NSSize,
        points: f64,
        (left, middle): (f64, f64),
    ) {
        self.marks.push(Mark::Tile {
            code: Text::new(&host.code, points, unsafe { NSFontWeightHeavy }),
            frame: NSRect::new(NSPoint::new(left, middle - size.height / 2.0), size),
            tint,
        });
    }

    fn symbol(&mut self, name: &str, points: f64, left: f64, middle: f64) -> f64 {
        let image = symbol(name, points);
        let width = image.size().width;
        self.marks.push(Mark::Symbol {
            image,
            left,
            middle,
        });
        width
    }

    fn name_on_top(&mut self, host: &HostReadings) {
        const BETWEEN: f64 = 6.0;
        let (medium, semibold) = unsafe { (NSFontWeightMedium, NSFontWeightSemibold) };
        let name = Text::new(host.name.as_deref().unwrap_or_default(), 8.0, semibold);
        let name_width = name.size().width;
        for (place, (meter, reading)) in host.readings.iter().enumerate() {
            if place > 0 {
                self.width += BETWEEN;
            }
            let left = self.width;
            self.width += self.symbol(meter_symbol(*meter), 9.0, left, VALUE_MIDDLE);
            self.width += 2.0;
            let value = Text::new(&reading.short, 11.5, medium).tinted(Tint::of_reading(reading));
            let width = steady_width(*meter, 11.5, medium).max(value.size().width);
            self.text(value, self.width, VALUE_MIDDLE);
            self.width += width;
            self.slot(host, *meter, left);
        }
        let spare = (name_width - self.width).max(0.0) / 2.0;
        for mark in &mut self.marks {
            if let Mark::Text { left, .. } | Mark::Symbol { left, .. } = mark {
                *left += spare;
            }
        }
        for slot in &mut self.slots {
            slot.left += spare;
        }
        self.width = self.width.max(name_width);
        self.text(name, (self.width - name_width) / 2.0, 5.0);
    }

    fn stack(&mut self, hosts: &[HostReadings]) {
        const COLUMN_GAP: f64 = 7.0;
        const SYMBOL_ROOM: f64 = 15.0;
        let semibold = unsafe { NSFontWeightSemibold };
        for (place, column) in hosts.chunks(2).enumerate() {
            if place > 0 {
                self.width += COLUMN_GAP;
            }
            let left = self.width;
            let first_slot = self.slots.len();
            for (row, host) in column.iter().enumerate() {
                let Some((meter, reading)) = host.worst() else {
                    continue;
                };
                let middle = match (column.len(), row) {
                    (1, _) => MIDDLE,
                    (_, 0) => 5.5,
                    _ => 16.5,
                };
                self.tile_at(host, Tint::of_answer(host), SMALL_TILE, 7.0, (left, middle));
                let after = left + SMALL_TILE.width + 2.0;
                self.symbol(meter_symbol(*meter), 7.5, after, middle);
                let value = Text::new(&reading.short, 9.5, semibold);
                let value = value.tinted(Tint::of_reading(reading));
                let width = steady_width(*meter, 9.5, semibold).max(value.size().width);
                self.text(value, after + SYMBOL_ROOM, middle);
                self.width = self.width.max(after + SYMBOL_ROOM + width);
                self.host_slot(host, left);
            }
            let width = self.width - left;
            let slots = &mut self.slots[first_slot..];
            slots.iter_mut().for_each(|slot| slot.width = width);
            if let [above, _] = slots {
                above.bottom = MIDDLE;
            }
        }
    }

    fn ring(&mut self, host: &HostReadings) {
        let left = self.width;
        let step = 360.0 / host.readings.len().max(1) as f64;
        let gap = if host.readings.len() > 1 {
            RING_GAP_DEGREES
        } else {
            0.0
        };
        for (place, (_, reading)) in host.readings.iter().enumerate() {
            let from = -90.0 + step * place as f64 + gap / 2.0;
            let tint = Tint::of_reading(reading);
            for (share, track) in [(1.0, true), (f64::from(reading.level), false)] {
                if share > 0.0 {
                    self.marks.push(Mark::Arc {
                        left,
                        from,
                        to: from + (step - gap) * share,
                        tint,
                        track,
                    });
                }
            }
        }
        let code = Text::new(&host.code, 7.5, unsafe { NSFontWeightHeavy });
        let code = code.tinted(Tint::of_answer(host));
        let start = left + (RING_WIDTH - code.size().width) / 2.0;
        self.text(code, start, MIDDLE);
        self.width += RING_WIDTH;
        self.host_slot(host, left);
    }

    fn unfold(&mut self, host: &HostReadings, openness: f64) {
        let left = self.width;
        self.tile(host, Tint::of_host(host));
        self.host_slot(host, left);
        if openness <= 0.0 {
            return;
        }
        let folded = self.width;
        self.name(host);
        let urgent = host.readings.iter().any(|(_, text)| text.alert);
        for (meter, reading) in &host.readings {
            if reading.alert || !urgent {
                self.pair(host, *meter, reading);
            }
        }
        self.width = folded + (self.width - folded) * openness;
    }

    fn finish(self) -> Picture {
        let colored = self.marks.iter().any(|mark| match mark {
            Mark::Text { text, .. } => text.tint == Tint::Alert,
            Mark::Tile { tint, .. } | Mark::Arc { tint, .. } => *tint == Tint::Alert,
            Mark::Symbol { .. } => false,
        });
        let marks = self.marks;
        let block = block2::RcBlock::new(move |_: NSRect| {
            marks.iter().for_each(Mark::draw);
            Bool::YES
        });
        let size = NSSize::new(self.width.ceil(), BAR_HEIGHT);
        let image = NSImage::imageWithSize_flipped_drawingHandler(size, true, &block);
        image.setTemplate(!colored);
        Picture {
            image,
            slots: self.slots,
        }
    }
}

pub fn draw(style: HostStyle, hosts: &[HostReadings], openness: f64) -> Picture {
    let mut sheet = Sheet::default();
    match (style, hosts) {
        (HostStyle::NameBeside, [host]) => {
            sheet.name(host);
            sheet.pairs(host);
        }
        (HostStyle::NameOnTop, [host]) => sheet.name_on_top(host),
        (HostStyle::Letters, [host]) => {
            sheet.tile(host, Tint::Normal);
            sheet.width += NAME_MARGIN;
            sheet.pairs(host);
        }
        (HostStyle::Machine, [host]) => {
            let name = if host.has_battery {
                "laptopcomputer"
            } else {
                "server.rack"
            };
            sheet.width += sheet.symbol(name, 14.0, 0.0, MIDDLE) + NAME_MARGIN;
            sheet.pairs(host);
        }
        (HostStyle::Rings, [host]) => sheet.ring(host),
        (HostStyle::Unfold, [host]) => sheet.unfold(host, openness),
        _ => sheet.stack(hosts),
    }
    sheet.finish()
}
