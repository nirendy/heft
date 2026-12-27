use crate::theme::Theme;
use crate::{IconKind, Segment, tr};
use egui::Color32;
use heft_core::Resource;
use heft_core::resources::{MemoryPressure, TelemetrySnapshot};

pub struct Part<Amount> {
    pub label: &'static str,
    pub amount: Amount,
    pub share: f32,
    pub color: Color32,
}

pub fn segments<Amount>(parts: &[Part<Amount>]) -> Vec<Segment> {
    let segment = |part: &Part<Amount>| Segment {
        share: part.share,
        color: part.color,
    };
    parts.iter().map(segment).collect()
}

pub fn resource_icon(resource: Resource) -> IconKind {
    match resource {
        Resource::Disk => IconKind::Disk,
        Resource::Cpu => IconKind::Cpu,
        Resource::Memory => IconKind::Memory,
        Resource::Network => IconKind::Network,
    }
}

pub fn resource_color(resource: Resource, theme: &Theme) -> Color32 {
    match resource {
        Resource::Disk | Resource::Cpu => theme.accent,
        Resource::Memory => theme.accent2,
        Resource::Network => theme.ok,
    }
}

pub fn cpu_parts(sample: &TelemetrySnapshot, theme: &Theme) -> Vec<Part<f32>> {
    let part = |label, amount: f32, color| Part {
        label,
        amount,
        share: amount / 100.0,
        color,
    };
    match sample.details.user_pct.zip(sample.details.system_pct) {
        Some((user, system)) => vec![
            part(tr!(popup_user), user, theme.accent),
            part(tr!(popup_system), system, theme.accent2),
        ],
        None => vec![part(tr!(popup_used), sample.cpu.total_pct, theme.accent)],
    }
}

pub fn memory_parts(sample: &TelemetrySnapshot, theme: &Theme) -> Vec<Part<u64>> {
    let used = sample.memory.used_bytes;
    let total = sample.memory.total_bytes.max(1) as f64;
    let part = |label, amount: u64, color| Part {
        label,
        amount,
        share: (amount as f64 / total) as f32,
        color,
    };
    let details = &sample.details;
    let Some((wired, compressed)) = details.wired_bytes.zip(details.compressed_bytes) else {
        return vec![part(tr!(popup_used), used, theme.accent2)];
    };
    let app = used.saturating_sub(wired).saturating_sub(compressed);
    vec![
        part(tr!(popup_app_memory), app, theme.accent2),
        part(tr!(popup_wired), wired, theme.accent),
        part(tr!(popup_compressed), compressed, theme.warn),
    ]
}

pub fn pressure_text(sample: &TelemetrySnapshot) -> Option<String> {
    let level = match sample.memory.pressure? {
        MemoryPressure::Normal => tr!(popup_pressure_normal),
        MemoryPressure::Warning => tr!(popup_pressure_warning),
        MemoryPressure::Critical => tr!(popup_pressure_critical),
    };
    let free = sample.details.memory_free_pct.filter(|free| *free <= 100);
    Some(match free {
        Some(free) => format!(tr!(popup_pressure_fmt), level = level, pct = 100 - free),
        None => level.to_owned(),
    })
}

pub fn uptime_text(seconds: u64) -> String {
    let minutes = seconds / 60;
    let (days, hours) = (minutes / 1440, minutes / 60 % 24);
    if days > 0 {
        format!(tr!(popup_days_fmt), days, hours)
    } else if hours > 0 {
        format!(tr!(popup_hours_fmt), hours, minutes % 60)
    } else {
        format!(tr!(popup_minutes_fmt), minutes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uptime_names_its_two_largest_units() {
        for (seconds, text) in [
            (59, "0m"),
            (3_700, "1h 1m"),
            (86_399, "23h 59m"),
            (273_600, "3d 4h"),
        ] {
            assert_eq!(uptime_text(seconds), text);
        }
    }

    #[test]
    fn used_memory_is_divided_only_when_every_part_is_known() {
        let theme = crate::theme_for(crate::ThemeKind::Obsidian);
        let mut sample = TelemetrySnapshot::default();
        sample.memory.used_bytes = 100;
        sample.details.wired_bytes = Some(30);
        let bytes = |sample: &TelemetrySnapshot| -> Vec<u64> {
            let parts = memory_parts(sample, &theme);
            parts.iter().map(|part| part.amount).collect()
        };
        assert_eq!(bytes(&sample), [100]);
        sample.details.compressed_bytes = Some(50);
        assert_eq!(bytes(&sample), [20, 30, 50]);
    }
}
