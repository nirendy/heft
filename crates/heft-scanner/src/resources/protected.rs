use parking_lot::Mutex;
use std::collections::HashMap;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

const CPU_INTERVAL: Duration = Duration::from_secs(2);
const MEMORY_INTERVAL: Duration = Duration::from_secs(60);

type Reading<T> = HashMap<u32, T>;

#[derive(Default)]
pub(super) struct ProtectedProcesses {
    cpu_seconds: Option<(Instant, Reading<f64>)>,
    cpu_pct: Reading<f32>,
    memory: Arc<Mutex<Reading<u64>>>,
    memory_read: Option<Instant>,
}

impl ProtectedProcesses {
    pub fn read(&mut self) {
        let due = |last: Option<Instant>, every| last.is_none_or(|at| at.elapsed() >= every);
        if due(self.cpu_seconds.as_ref().map(|(at, _)| *at), CPU_INTERVAL) {
            self.read_cpu();
        }
        if due(self.memory_read, MEMORY_INTERVAL) {
            self.memory_read = Some(Instant::now());
            let memory = Arc::clone(&self.memory);
            std::thread::spawn(move || read_memory(&memory));
        }
    }

    pub fn read_at_once(&mut self) {
        self.memory_read = Some(Instant::now());
        self.read_cpu();
        read_memory(&self.memory);
    }

    pub fn cpu_pct(&self, pid: u32) -> Option<f32> {
        self.cpu_pct.get(&pid).copied()
    }

    pub fn memory_bytes(&self, pid: u32) -> Option<u64> {
        self.memory.lock().get(&pid).copied()
    }

    fn read_cpu(&mut self) {
        let args = ["-axo", "pid=,time="];
        let Some(now) = output_of("/bin/ps", &args).map(|text| table(&text, seconds)) else {
            return;
        };
        let at = Instant::now();
        if let Some((before_at, before)) = &self.cpu_seconds {
            let elapsed = (at - *before_at).as_secs_f64().max(0.001);
            let used = |(pid, total): (&u32, &f64)| {
                let spent = (total - before.get(pid)?).max(0.0);
                Some((*pid, (spent / elapsed * 100.0) as f32))
            };
            self.cpu_pct = now.iter().filter_map(used).collect();
        }
        self.cpu_seconds = Some((at, now));
    }
}

fn read_memory(memory: &Mutex<Reading<u64>>) {
    let args = ["-l", "1", "-F", "-R", "-S", "-stats", "pid,mem"];
    if let Some(text) = output_of("/usr/bin/top", &args) {
        *memory.lock() = table(&text, footprint);
    }
}

fn output_of(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    output.status.success().then_some(text)
}

fn table<T>(text: &str, value: fn(&str) -> Option<T>) -> Reading<T> {
    let row = |line: &str| {
        let mut words = line.split_whitespace();
        let pid = words.next()?.parse().ok()?;
        let amount = value(words.next()?)?;
        words.next().is_none().then_some((pid, amount))
    };
    text.lines().filter_map(row).collect()
}

fn seconds(text: &str) -> Option<f64> {
    text.split(':').try_fold(0.0, |total, part| {
        Some(total * 60.0 + part.parse::<f64>().ok()?)
    })
}

fn footprint(text: &str) -> Option<u64> {
    let text = text.trim_end_matches(['+', '-']);
    let digits = text.trim_end_matches(char::is_alphabetic);
    let unit = match &text[digits.len()..] {
        "" | "B" => 1,
        "K" => 1 << 10,
        "M" => 1 << 20,
        "G" => 1 << 30,
        _ => return None,
    };
    Some(digits.parse::<u64>().ok()? * unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_tables_give_memory_and_cpu_time_for_every_user() {
        let top = "Processes: 763 total\n\nPID    MEM  \n426    1468M+\n1  12G-\n9  105K\n";
        let memory = table(top, footprint);
        assert_eq!(memory[&426], 1468 << 20);
        assert_eq!((memory[&1], memory[&9]), (12 << 30, 105 << 10));
        assert_eq!(memory.len(), 3);
        let time = table("  426 713:00.69\n    1  1:02:03.50\n", seconds);
        assert!((time[&426] - 42_780.69).abs() < 0.001);
        assert!((time[&1] - 3723.5).abs() < 0.001);
    }
}
