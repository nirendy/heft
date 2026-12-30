use crate::items::HostReadings;
use heft_ui::meters::Panel;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const OPEN_FOR: Duration = Duration::from_secs(6);
const CALM_FOR: Duration = Duration::from_secs(60);
const MOVE_FOR: Duration = Duration::from_millis(250);
const FRAME: Duration = Duration::from_millis(16);

#[derive(Default)]
pub struct Unfold {
    seen: BTreeMap<(Panel, bool), Instant>,
    opened: Option<Instant>,
}

impl Unfold {
    pub fn notice(&mut self, host: &HostReadings, now: Instant, looked: Option<Instant>) {
        let mut news = false;
        for (meter, reading) in &host.readings {
            for alert in [false, true] {
                if alert && !reading.alert {
                    continue;
                }
                let last = self.seen.insert((*meter, alert), now);
                news |= last.is_none_or(|last| {
                    now - last > CALM_FOR && looked.is_some_and(|looked| last < looked)
                });
            }
        }
        if news {
            let already_open = self.openness(now) > 0.0;
            self.opened = Some(if already_open { now - MOVE_FOR } else { now });
        }
    }

    pub fn openness(&self, now: Instant) -> f64 {
        let Some(open) = self.opened.map(|opened| now - opened) else {
            return 0.0;
        };
        let share = |time: Duration| (time.as_secs_f64() / MOVE_FOR.as_secs_f64()).min(1.0);
        let part = share(open).min(share(OPEN_FOR.saturating_sub(open)));
        part * part * (3.0 - 2.0 * part)
    }

    pub fn next_change(&self, now: Instant) -> Option<Duration> {
        let open = now - self.opened?;
        let close_at = OPEN_FOR - MOVE_FOR;
        if open >= OPEN_FOR {
            None
        } else if (MOVE_FOR..close_at).contains(&open) {
            Some(close_at - open)
        } else {
            Some(FRAME)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::MeterText;
    use heft_core::{HostId, Resource};

    #[test]
    fn only_a_reading_that_was_away_for_a_minute_is_news() {
        let reading = MeterText {
            caption: String::new(),
            value: String::new(),
            short: String::new(),
            level: 0.5,
            alert: false,
        };
        let host = HostReadings {
            machine: HostId::ssh("demo"),
            name: None,
            code: String::new(),
            answers: true,
            has_battery: false,
            readings: vec![(Panel::Of(Resource::Cpu), reading)],
        };
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut unfold = Unfold::default();
        unfold.notice(&host, start, None);
        unfold.notice(&host, after(90), Some(start));
        assert_eq!(unfold.opened, Some(start));
        unfold.notice(&host, after(120), Some(after(110)));
        assert_eq!(unfold.opened, Some(start));
        unfold.notice(&host, after(190), Some(after(180)));
        assert_eq!(unfold.opened, Some(after(190)));
    }
}
