use std::time::Duration;

pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    if val >= 100.0 {
        format!("{val:.0} {}", UNITS[idx])
    } else if val >= 10.0 {
        format!("{val:.1} {}", UNITS[idx])
    } else {
        format!("{val:.2} {}", UNITS[idx])
    }
}

pub fn format_bytes_signed(delta: i64) -> String {
    if delta < 0 {
        format!("-{}", format_bytes(delta.unsigned_abs()))
    } else if delta > 0 {
        format!("+{}", format_bytes(delta as u64))
    } else {
        "0 B".to_string()
    }
}

pub fn format_pct(pct: f32) -> String {
    format!("{pct:.1}%")
}

pub fn format_duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        let secs = d.as_secs_f64();
        if secs < 60.0 {
            format!("{secs:.1} s")
        } else {
            let mins = (secs / 60.0).floor() as u64;
            let rem = (secs % 60.0).round() as u64;
            format!("{mins}m {rem:02}s")
        }
    }
}

pub fn collapse_home(path: &str, home: &str) -> String {
    if home.is_empty() || home == "/" {
        return path.to_string();
    }
    let home = home.trim_end_matches('/');
    if path == home {
        "~".to_string()
    } else if let Some(rest) = path.strip_prefix(home)
        && rest.starts_with('/')
    {
        format!("~{rest}")
    } else {
        path.to_string()
    }
}

pub fn expand_home(pattern: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    let expanded = if pattern == "~" {
        if home.is_empty() {
            "/".to_string()
        } else {
            home.to_string()
        }
    } else if let Some(rest) = pattern.strip_prefix("~/") {
        if home.is_empty() {
            format!("/{rest}")
        } else {
            format!("{home}/{rest}")
        }
    } else {
        pattern.to_string()
    };
    if expanded.len() > 1 {
        expanded.trim_end_matches('/').to_string()
    } else {
        expanded
    }
}

pub fn normalize_path(path: &str) -> String {
    if path.is_empty() {
        return "/".to_string();
    }
    let mut out = String::with_capacity(path.len());
    let mut prev_slash = false;
    for ch in path.chars() {
        if ch == '/' {
            if !prev_slash {
                out.push('/');
                prev_slash = true;
            }
        } else {
            out.push(ch);
            prev_slash = false;
        }
    }
    if out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_bytes() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.00 KiB");
        assert_eq!(format_bytes(15 * 1024 * 1024), "15.0 MiB");
        assert_eq!(format_bytes_signed(-2048), "-2.00 KiB");
        assert_eq!(format_bytes_signed(2048), "+2.00 KiB");
    }

    #[test]
    fn test_home_helpers() {
        assert_eq!(
            collapse_home("/Users/example/repos/heft", "/Users/example"),
            "~/repos/heft"
        );
        assert_eq!(collapse_home("/Users/example", "/Users/example"), "~");
        assert_eq!(
            collapse_home("/Users/example2", "/Users/example"),
            "/Users/example2"
        );
        assert_eq!(
            expand_home("~/repos/heft/", "/Users/example"),
            "/Users/example/repos/heft"
        );
        assert_eq!(expand_home("~", "/Users/example"), "/Users/example");
    }
}
