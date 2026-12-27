use heft_core::resources::ProcessTraffic;
use std::collections::HashMap;
use std::process::Command;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Counted {
    pid: u32,
    received: u64,
    sent: u64,
}

type Counters = HashMap<String, Counted>;

#[derive(Default)]
pub struct TrafficReader {
    last: Option<(Instant, Counters)>,
    sampled: Option<Instant>,
    cached: HashMap<u32, ProcessTraffic>,
    owners: HashMap<u32, u64>,
}

impl TrafficReader {
    pub fn read(&mut self) {
        if self
            .sampled
            .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(2))
        {
            let primed = self.last.is_some();
            self.owners.clear();
            self.cached = self.measure();
            if primed || self.last.is_none() {
                self.sampled = Some(Instant::now());
            }
        }
    }

    pub fn for_process(&mut self, pid: u32, start: u64) -> Option<ProcessTraffic> {
        let rate = self.cached.get(&pid)?;
        (*self.owners.entry(pid).or_insert(start) == start).then_some(*rate)
    }

    fn measure(&mut self) -> HashMap<u32, ProcessTraffic> {
        let Some(now) = read_counters() else {
            self.last = None;
            return HashMap::new();
        };
        let at = Instant::now();
        let last = self.last.replace((at, now));
        let (Some((before_at, before)), Some((_, now))) = (last, &self.last) else {
            return HashMap::new();
        };
        rates(&before, now, (at - before_at).as_secs_f64())
    }
}

fn rates(before: &Counters, now: &Counters, seconds: f64) -> HashMap<u32, ProcessTraffic> {
    let mut rates: HashMap<u32, ProcessTraffic> = HashMap::new();
    let per_sec = |bytes: u64| (bytes as f64 / seconds.max(0.001)) as u64;
    for (key, counted) in now {
        let earlier = before.get(key).filter(|earlier| earlier.pid == counted.pid);
        let (received, sent) = earlier.map_or((0, 0), |c| (c.received, c.sent));
        let process = rates.entry(counted.pid).or_default();
        process.received_per_sec += per_sec(counted.received.saturating_sub(received));
        process.sent_per_sec += per_sec(counted.sent.saturating_sub(sent));
    }
    rates
}

fn output_of(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    output.status.success().then_some(text)
}

fn read_counters() -> Option<Counters> {
    if cfg!(target_os = "macos") {
        let columns = "bytes_in,bytes_out";
        let args = ["-P", "-x", "-n", "-L", "1", "-t", "external", "-J", columns];
        output_of("/usr/bin/nettop", &args).map(|text| parse_nettop(&text))
    } else {
        output_of("ss", &["-tinpHO"]).map(|text| parse_ss(&text))
    }
}

fn parse_nettop(text: &str) -> Counters {
    let row = |line: &str| {
        let mut cells = line.trim_end_matches(',').rsplitn(3, ',');
        let sent = cells.next()?.parse().ok()?;
        let received = cells.next()?.parse().ok()?;
        let program = cells.next()?;
        let (_, pid) = program.rsplit_once('.')?;
        let pid = pid.parse().ok()?;
        let counted = Counted {
            pid,
            received,
            sent,
        };
        Some((program.to_owned(), counted))
    };
    text.lines().filter_map(row).collect()
}

fn parse_ss(text: &str) -> Counters {
    let row = |line: &str| {
        let mut words = line.split_whitespace().skip(3);
        let (local, remote) = (words.next()?, words.next()?);
        if is_loopback(remote) {
            return None;
        }
        let (_, owner) = line.split_once("pid=")?;
        let pid = owner.split(|c: char| !c.is_ascii_digit()).next()?;
        let count = |name: &str| {
            let mut found = line.split_whitespace().filter_map(|w| w.strip_prefix(name));
            found.next().and_then(|n| n.parse().ok()).unwrap_or(0)
        };
        let counted = Counted {
            pid: pid.parse().ok()?,
            received: count("bytes_received:"),
            sent: count("bytes_acked:"),
        };
        Some((format!("{local} {remote}"), counted))
    };
    text.lines().filter_map(row).collect()
}

fn is_loopback(address: &str) -> bool {
    let host = address.rsplit_once(':').map_or(address, |(host, _)| host);
    let host = host.trim_matches(['[', ']']);
    let host = host.strip_prefix("::ffff:").unwrap_or(host);
    host.parse()
        .is_ok_and(|ip: std::net::IpAddr| ip.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rapid_polls_reuse_the_last_network_measurement() {
        let mut traffic = TrafficReader {
            sampled: Some(Instant::now()),
            ..Default::default()
        };
        traffic.cached.insert(
            42,
            ProcessTraffic {
                received_per_sec: 777,
                sent_per_sec: 0,
            },
        );
        traffic.read();
        assert_eq!(traffic.for_process(42, 1).unwrap().received_per_sec, 777);
        assert_eq!(traffic.for_process(42, 2), None);
        assert!(traffic.last.is_none());
    }

    fn counted(pid: u32, received: u64, sent: u64) -> Counted {
        Counted {
            pid,
            received,
            sent,
        }
    }

    #[test]
    fn macos_rows_keep_names_with_dots_and_commas() {
        let text = ",bytes_in,bytes_out,\nMaps.41,1200,30,\n\
                    com.example.a,b.77,5,6,\nbroken,1,2,\n";
        let found = parse_nettop(text);
        assert_eq!(found.len(), 2);
        assert_eq!(found["Maps.41"], counted(41, 1200, 30));
        assert_eq!(found["com.example.a,b.77"], counted(77, 5, 6));
    }

    #[test]
    fn linux_rows_count_only_owned_connections_that_leave_the_machine() {
        let rest = "cubic bytes_sent:900 bytes_acked:800 bytes_received:70 segs_out:9";
        let owner = |pid: u32| format!("users:((\"curl\",pid={pid},fd=3),(\"curl\",pid=9,fd=3))");
        let text = [
            format!("ESTAB 0 0 10.0.0.2:5000 192.0.2.7:443 {} {rest}", owner(50)),
            format!("ESTAB 0 0 127.0.0.1:5001 127.0.0.1:80 {} {rest}", owner(51)),
            format!("ESTAB 0 0 [::1]:5002 [::1]:80 {} {rest}", owner(52)),
            format!("ESTAB 0 0 10.0.0.2:5003 192.0.2.7:443 {rest}"),
        ];
        let found = parse_ss(&text.join("\n"));
        assert_eq!(found.len(), 1);
        let only = found["10.0.0.2:5000 192.0.2.7:443"];
        assert_eq!(only, counted(50, 70, 800));
    }

    #[test]
    fn rates_add_up_connections_and_ignore_closed_ones() {
        let before = Counters::from([
            ("a".into(), counted(1, 1000, 0)),
            ("closed".into(), counted(1, 9000, 9000)),
            ("reused".into(), counted(2, 5000, 0)),
        ]);
        let now = Counters::from([
            ("a".into(), counted(1, 3000, 0)),
            ("new".into(), counted(1, 400, 200)),
            ("reused".into(), counted(3, 100, 0)),
        ]);
        let found = rates(&before, &now, 2.0);
        assert_eq!(found[&1].received_per_sec, 1200);
        assert_eq!(found[&1].sent_per_sec, 100);
        assert_eq!(found[&3].received_per_sec, 50);
        assert!(!found.contains_key(&2));
    }
}
