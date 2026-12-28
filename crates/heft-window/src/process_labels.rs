use crate::process_rows::{ProcessRow, RowKey};
use egui::text::{LayoutJob, TextWrapping};
use egui::{FontId, Pos2, Rect, Vec2};
use heft_core::resources::TelemetrySnapshot;
use heft_ui::{Cell, Theme, with_alpha};
use parking_lot::RwLock;
use std::collections::HashMap;
use std::io::Read;
use std::num::NonZeroU64;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{LazyLock, mpsc};
use std::time::Duration;

const REFRESH: Duration = Duration::from_secs(5);
const TIME_LIMIT: Duration = Duration::from_secs(10);
const OUTPUT_LIMIT: u64 = 256 * 1024;
const LABEL_LIMIT: usize = 80;
const PADDING: Vec2 = Vec2::new(6.0, 1.0);
const GAP: f32 = 8.0;

type Labels = HashMap<(u32, NonZeroU64), String>;

static LABELS: LazyLock<RwLock<Labels>> = LazyLock::new(|| {
    std::thread::spawn(watch);
    RwLock::default()
});

#[derive(serde::Deserialize)]
struct ProcessLabel {
    pid: u32,
    start_time: NonZeroU64,
    label: String,
}

struct TimedOut;

fn ask(command: &Path) -> Result<Labels, TimedOut> {
    let started = Command::new(command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = started else {
        return Ok(Labels::new());
    };
    let output = child.stdout.take();
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(output) = output {
            let _ = output.take(OUTPUT_LIMIT).read_to_end(&mut text);
        }
        let _ = send.send(text);
    });
    let text = receive.recv_timeout(TIME_LIMIT);
    let _ = child.kill();
    let _ = child.wait();
    let text = text.map_err(|_| TimedOut)?;
    let labels: Vec<ProcessLabel> = serde_json::from_slice(&text).unwrap_or_default();
    Ok(labels
        .into_iter()
        .map(|found| {
            let label = found.label.chars().take(LABEL_LIMIT).collect();
            ((found.pid, found.start_time), label)
        })
        .collect())
}

fn watch() {
    let command = heft_config::directory().join("process-labels");
    while let Ok(labels) = ask(&command) {
        *LABELS.write() = labels;
        std::thread::sleep(REFRESH);
    }
    LABELS.write().clear();
}

pub fn paint(
    cell: &Cell<'_>,
    left: f32,
    row: &ProcessRow,
    sample: &TelemetrySnapshot,
    theme: &Theme,
) {
    let labels = LABELS.read();
    let process = &sample.processes[row.index];
    let label = process
        .start_time
        .filter(|_| matches!(row.key, RowKey::Process(_)))
        .and_then(|started| labels.get(&(process.pid, started)));
    let Some(label) = label else {
        return;
    };
    let name = FontId::proportional(12.5);
    let name = cell
        .painter
        .layout_no_wrap(row.name.clone(), name, theme.text);
    let start = left + name.size().x + GAP;
    let room = cell.rect.right() - start - PADDING.x * 2.0;
    if room < 24.0 {
        return;
    }
    let mut job =
        LayoutJob::simple_singleline(label.clone(), FontId::proportional(11.0), theme.text);
    job.wrap = TextWrapping::truncate_at_width(room);
    let text = cell.painter.layout_job(job);
    let size = text.size() + PADDING * 2.0;
    let pill = Rect::from_min_size(Pos2::new(start, cell.rect.center().y - size.y * 0.5), size);
    cell.painter
        .rect_filled(pill, size.y * 0.5, with_alpha(theme.accent, 0.24));
    cell.painter.galley(pill.min + PADDING, text, theme.text);
}
