use super::busiest;
use heft_core::resources::{Gpu, GpuState, HardwareSnapshot};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const DEVICES: &str = "/sys/bus/pci/devices";
const ASK_EVERY: Duration = Duration::from_secs(5);
const FIRST_ANSWER: Duration = Duration::from_secs(1);
const SLOWEST_ANSWER: Duration = Duration::from_secs(10);
const TIME_TO_FALL_ASLEEP: Duration = Duration::from_secs(15);
const SHORTEST_MEASURE: Duration = Duration::from_millis(100);
const IDLE_PCT: f32 = 1.0;
const MEBIBYTE: u64 = 1 << 20;

#[derive(Default)]
pub(super) struct Graphics {
    cards: Option<Vec<Card>>,
    nvidia: NvidiaTool,
}

impl Graphics {
    pub fn read(&mut self, out: &mut HardwareSnapshot) {
        let cards = self
            .cards
            .get_or_insert_with(|| find_cards(Path::new(DEVICES)));
        if cards
            .iter()
            .any(|card| card.driver == "nvidia" && !card.is_asleep() && !card.is_resting())
        {
            self.nvidia.refresh();
        }
        let answers = self.nvidia.answers.as_ref();
        out.gpus = cards.iter_mut().map(|card| card.read(answers)).collect();
        out.gpu_pct = busiest(&out.gpus);
    }
}

struct Card {
    folder: PathBuf,
    address: String,
    driver: String,
    name: String,
    slept: Option<(Instant, u64)>,
    idle: Option<(Instant, Gpu)>,
}

impl Card {
    fn is_asleep(&self) -> bool {
        text(&self.folder, "power/runtime_status").as_deref() == Some("suspended")
    }

    fn is_resting(&self) -> bool {
        let idle = self.idle.as_ref();
        idle.is_some_and(|(since, _)| since.elapsed() < TIME_TO_FALL_ASLEEP)
    }

    fn read(&mut self, answers: Option<&HashMap<String, Gpu>>) -> Gpu {
        if self.is_asleep() {
            (self.slept, self.idle) = (None, None);
            return Gpu {
                name: self.name.clone(),
                state: GpuState::Asleep,
                usage_pct: Some(0.0),
                ..Gpu::default()
            };
        }
        if let Some((_, gpu)) = self.idle.as_ref().filter(|_| self.is_resting()) {
            return gpu.clone();
        }
        let gpu = self.measure(answers);
        let can_sleep = number(&self.folder, "power/runtime_suspended_time").unwrap_or(0) > 0;
        let is_idle = gpu.usage_pct.is_some_and(|pct| pct < IDLE_PCT);
        self.idle = (can_sleep && is_idle).then(|| (Instant::now(), gpu.clone()));
        gpu
    }

    fn measure(&mut self, answers: Option<&HashMap<String, Gpu>>) -> Gpu {
        let named = Gpu {
            name: self.name.clone(),
            ..Gpu::default()
        };
        if self.driver == "nvidia" {
            return match answers {
                None => named,
                Some(answers) => match answers.get(&self.address) {
                    Some(answer) => Gpu {
                        name: named.name,
                        ..answer.clone()
                    },
                    None => Gpu {
                        state: GpuState::NotResponding,
                        ..named
                    },
                },
            };
        }
        let folder = &self.folder;
        let busy = number(folder, "gpu_busy_percent").filter(|pct| *pct <= 100);
        let celsius = inside(&folder.join("hwmon"))
            .find_map(|monitor| number(&monitor, "temp1_input"))
            .map(|thousandths| thousandths as f32 / 1000.0);
        Gpu {
            usage_pct: busy.map(|pct| pct as f32).or_else(|| self.awake_pct()),
            memory_used: number(&self.folder, "mem_info_vram_used"),
            memory_total: number(&self.folder, "mem_info_vram_total"),
            celsius,
            ..named
        }
    }

    fn awake_pct(&mut self) -> Option<f32> {
        let before = match self.slept.take() {
            Some(before) => before,
            None => {
                let first = (Instant::now(), self.slept_ms()?);
                std::thread::sleep(SHORTEST_MEASURE);
                first
            }
        };
        let now = (Instant::now(), self.slept_ms()?);
        self.slept = Some(now);
        let asleep = now.1.checked_sub(before.1)? as f32;
        let passed = now.0.duration_since(before.0).as_secs_f32() * 1000.0;
        (passed > 0.0).then(|| (100.0 * (1.0 - asleep / passed)).clamp(0.0, 100.0))
    }

    fn slept_ms(&self) -> Option<u64> {
        inside(&self.folder.join("drm")).find_map(|node| {
            number(&node, "gt/gt0/rc6_residency_ms")
                .or_else(|| number(&node, "power/rc6_residency_ms"))
        })
    }
}

fn text(folder: &Path, name: &str) -> Option<String> {
    let text = fs::read_to_string(folder.join(name)).ok()?;
    Some(text.trim().to_owned())
}

fn number(folder: &Path, name: &str) -> Option<u64> {
    text(folder, name)?.parse().ok()
}

fn inside(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|entry| entry.path())
}

fn find_cards(devices: &Path) -> Vec<Card> {
    let found = inside(devices).filter_map(|folder| {
        if !text(&folder, "class")?.starts_with("0x03") {
            return None;
        }
        let maker = match text(&folder, "vendor")?.as_str() {
            "0x8086" => "Intel",
            "0x1002" => "AMD",
            "0x10de" => "NVIDIA",
            _ => return None,
        };
        let driver = fs::read_link(folder.join("driver")).ok();
        let driver = driver.as_deref().and_then(Path::file_name);
        Some(Card {
            address: folder.file_name()?.to_str()?.to_owned(),
            driver: driver.map_or_else(String::new, |name| name.to_string_lossy().into()),
            name: maker.to_owned(),
            slept: None,
            idle: None,
            folder,
        })
    });
    let mut cards: Vec<Card> = found.collect();
    if cards.is_empty() {
        return cards;
    }
    cards.sort_by(|a, b| a.address.cmp(&b.address));
    let listing = Command::new("lspci").args(["-mm", "-D"]).output();
    let listing = listing.map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
    let listing = listing.unwrap_or_default();
    for card in &mut cards {
        let line = listing.lines().find(|line| line.starts_with(&card.address));
        if let Some(model) = line.and_then(model_in) {
            card.name = format!("{} {model}", card.name);
        }
    }
    cards
}

fn model_in(line: &str) -> Option<&str> {
    let fields: Vec<&str> = line.split('"').collect();
    let chip = *fields.get(5)?;
    let (code, model) = match chip.split_once('[') {
        Some((code, model)) => (code.trim(), model.trim_end_matches(']')),
        None => (chip, chip),
    };
    if !model.contains('/') {
        return Some(model);
    }
    let board = fields.get(9).copied().unwrap_or_default();
    let names_board = !board.is_empty() && !board.starts_with("Device ") && !board.contains('/');
    Some(if names_board { board } else { code })
}

#[derive(Default)]
struct NvidiaTool {
    running: Option<Child>,
    asked: Option<Instant>,
    is_missing: bool,
    answers: Option<HashMap<String, Gpu>>,
}

impl NvidiaTool {
    fn refresh(&mut self) {
        self.collect();
        let is_due = self.asked.is_none_or(|asked| asked.elapsed() >= ASK_EVERY);
        if self.running.is_some() || self.is_missing || !is_due {
            return;
        }
        let is_first = self.asked.is_none();
        self.asked = Some(Instant::now());
        let started = Command::new("nvidia-smi")
            .args([
                "--query-gpu=pci.bus_id,utilization.gpu,memory.used,memory.total,temperature.gpu",
                "--format=csv,noheader,nounits",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        self.is_missing = started.is_err();
        self.running = started.ok();
        while is_first
            && self.running.is_some()
            && self
                .asked
                .is_some_and(|asked| asked.elapsed() < FIRST_ANSWER)
        {
            std::thread::sleep(Duration::from_millis(20));
            self.collect();
        }
    }

    fn collect(&mut self) {
        let Some(child) = &mut self.running else {
            return;
        };
        match child.try_wait() {
            Ok(None) => {
                if self
                    .asked
                    .is_some_and(|asked| asked.elapsed() >= SLOWEST_ANSWER)
                {
                    let _ = child.kill();
                    self.answers = None;
                }
            }
            Ok(Some(_)) | Err(_) => {
                let mut answer = String::new();
                if let Some(mut stdout) = child.stdout.take() {
                    let _ = stdout.read_to_string(&mut answer);
                }
                let answers: HashMap<_, _> = answer.lines().filter_map(answer_in).collect();
                self.answers = (!answers.is_empty()).then_some(answers);
                self.running = None;
            }
        }
    }
}

fn answer_in(line: &str) -> Option<(String, Gpu)> {
    const ADDRESS_LENGTH: usize = "0000:00:00.0".len();
    let fields: Vec<&str> = line.split(',').map(str::trim).collect();
    let [address, usage, used, total, celsius] = fields[..] else {
        return None;
    };
    let address = address.get(address.len().checked_sub(ADDRESS_LENGTH)?..)?;
    let bytes = |text: &str| Some(text.parse::<u64>().ok()? * MEBIBYTE);
    let gpu = Gpu {
        usage_pct: usage.parse().ok(),
        memory_used: bytes(used),
        memory_total: bytes(total),
        celsius: celsius.parse().ok(),
        ..Gpu::default()
    };
    Some((address.to_ascii_lowercase(), gpu))
}
