use chrono::{DateTime, Local};
use egui::Context;
use heft_application::{BrowseRow, RowSource};
use heft_core::HostId;
use heft_core::listing::{Entry, EntryKind};
use heft_ui::tr;
use serde::{Deserialize, Serialize};
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateColumn {
    Modified,
    Created,
    Accessed,
}

impl DateColumn {
    pub const ALL: [Self; 3] = [Self::Modified, Self::Created, Self::Accessed];

    pub fn title(self) -> &'static str {
        match self {
            Self::Modified => tr!(last_changed),
            Self::Created => tr!(date_created),
            Self::Accessed => tr!(last_accessed),
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Self::Modified => tr!(date_changed_hint),
            Self::Created => tr!(date_created_hint),
            Self::Accessed => tr!(date_accessed_hint),
        }
    }

    fn value(self, entry: &Entry) -> Option<i64> {
        let seconds = match self {
            Self::Modified => entry.modified,
            Self::Created => entry.created?,
            Self::Accessed => entry.accessed?,
        };
        (!matches!(seconds, -1 | 0) && DateTime::from_timestamp(seconds, 0).is_some())
            .then_some(seconds)
    }

    pub fn seconds(self, row: &BrowseRow) -> Option<i64> {
        self.value(&row.item()?.entry)
    }
}

pub fn date_text(seconds: Option<i64>, detail: bool) -> String {
    let Some(time) = seconds
        .filter(|&s| !matches!(s, -1 | 0))
        .and_then(|s| DateTime::from_timestamp(s, 0))
    else {
        return "—".into();
    };
    let format = if detail {
        "%Y-%m-%d %H:%M:%S %:z"
    } else {
        "%Y-%m-%d %H:%M"
    };
    time.with_timezone(&Local).format(format).to_string()
}

enum LastOpened {
    Idle,
    Pending(Receiver<Option<i64>>),
    Finished(Option<i64>),
}

pub struct ItemDates {
    host: HostId,
    entry: Entry,
    source: RowSource,
    opened: LastOpened,
}

impl ItemDates {
    pub fn new(host: HostId, entry: Entry, source: RowSource) -> Self {
        Self {
            host,
            entry,
            source,
            opened: LastOpened::Idle,
        }
    }

    fn local_item(&self) -> bool {
        self.host == HostId::LOCAL
            && self.source == RowSource::Live
            && self.entry.identity.is_some()
            && matches!(self.entry.kind, EntryKind::File | EntryKind::Folder)
    }

    pub fn show(&mut self, ctx: &Context) -> bool {
        egui::Modal::new(egui::Id::unique("item_dates"))
            .show(ctx, |ui| {
                ui.set_width(490.0_f32.min(ctx.content_rect().width() * 0.86));
                ui.heading(format!("{} · {}", tr!(item_dates), self.host));
                ui.add(
                    egui::Label::new(egui::RichText::new(&self.entry.path).monospace()).truncate(),
                )
                .on_hover_text(&self.entry.path);
                egui::ScrollArea::vertical()
                    .max_height(ctx.content_rect().height() * 0.67)
                    .show(ui, |ui| {
                        ui.label(if self.source == RowSource::Live {
                            tr!(date_live)
                        } else {
                            tr!(date_snapshot)
                        });
                        ui.small(tr!(date_zone));
                        if self.entry.kind == EntryKind::Folder {
                            ui.strong(tr!(folder_dates));
                        }
                        if matches!(self.entry.kind, EntryKind::Link { .. }) {
                            ui.strong(tr!(link_dates));
                        }
                        for date in DateColumn::ALL {
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.strong(date.title());
                                ui.monospace(date_text(date.value(&self.entry), true));
                            });
                            ui.small(date.help());
                        }
                        if cfg!(target_os = "macos") && self.local_item() {
                            ui.separator();
                            self.spotlight(ui);
                        }
                        ui.separator();
                        ui.strong(tr!(date_warning));
                    });
                if ui.button(tr!(date_close)).clicked() {
                    ui.close();
                }
            })
            .should_close()
    }

    fn spotlight(&mut self, ui: &mut egui::Ui) {
        ui.strong(tr!(date_spotlight));
        ui.small(tr!(date_spotlight_hint));
        if let LastOpened::Pending(rx) = &self.opened {
            match rx.try_recv() {
                Ok(result) => self.opened = LastOpened::Finished(result),
                Err(TryRecvError::Disconnected) => self.opened = LastOpened::Finished(None),
                Err(TryRecvError::Empty) => {
                    ui.label(tr!(date_checking));
                    return;
                }
            }
        }
        if let LastOpened::Finished(result) = self.opened {
            if result.is_some() {
                ui.monospace(date_text(result, true));
            } else {
                ui.label(tr!(date_no_record));
            }
        }
        if ui.button(tr!(date_check)).clicked() {
            let (tx, rx) = mpsc::channel();
            self.opened = LastOpened::Pending(rx);
            let entry = self.entry.clone();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let _ = tx.send(heft_scanner::last_opened(&entry));
                ctx.request_repaint();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_dates_never_invent_a_date_or_query_a_remote_snapshot() {
        for missing in [None, Some(0), Some(-1), Some(i64::MAX)] {
            assert_eq!(date_text(missing, false), "—");
            assert_eq!(date_text(missing, true), "—");
        }
        assert!(date_text(Some(-300_000_000), true).contains("1960"));
        let old = date_text(Some(946728000), true);
        assert!(old.contains("2000") || old.contains("1999"));
        let entry = Entry {
            name: "a".into(),
            path: "/a".into(),
            bytes: 0,
            kind: EntryKind::File,
            identity: Some("1-2-3".parse().unwrap()),
            modified: 1234,
            created: None,
            accessed: None,
        };
        assert!(ItemDates::new(HostId::LOCAL, entry.clone(), RowSource::Live).local_item());
        assert!(
            !ItemDates::new(HostId::ssh("fixture"), entry.clone(), RowSource::Live).local_item()
        );
        assert!(!ItemDates::new(HostId::LOCAL, entry, RowSource::LastScan).local_item());
    }
}
