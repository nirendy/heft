use super::*;
use heft_core::listing::{Entry, EntryKind, ListError, ListOutcome, ListTarget};

const LIST: &str = r#"if stat -c %n / >/dev/null 2>&1
then
  flag=-c
  format='%f %b %B %Y %W %X %n'
  stat "$flag" "$format" / >/dev/null 2>&1 || format='%f %b %B %Y 0 %X %n'
else
  flag=-f
  format='%Xp %b 512 %m %B %a %N'
  stat "$flag" "$format" / >/dev/null 2>&1 || format='%Xp %b 512 %m 0 %a %N'
fi
stat "$flag" "$format" / >/dev/null 2>&1 || { echo unavailable; exit 0; }
expand() {
  case "$1" in
    '~') printf '%s' "$HOME" ;;
    '~/'*) printf '%s/%s' "$HOME" "${1#??}" ;;
    *) printf '%s' "$1" ;;
  esac
}
IFS= read -r kind
if [ "$kind" = folder ]; then
  IFS= read -r target
  folder=$(expand "$target")
  [ -e "$folder" ] || { echo missing; exit 0; }
  [ -d "$folder" ] || { echo not-a-folder; exit 0; }
  [ -r "$folder" ] && [ -x "$folder" ] || { echo denied; exit 0; }
  echo listed
  inside="${folder%/}/"
  find "$inside" -mindepth 1 -maxdepth 1 -exec stat "$flag" "$format" {} + 2>/dev/null
  echo links
  find "$inside" -mindepth 1 -maxdepth 1 -type l -exec test -d {} \; -print 2>/dev/null
else
  echo listed
  while IFS= read -r target; do
    stat "$flag" "$format" "$(expand "$target")" 2>/dev/null
  done
fi
exit 0"#;

const FILE_TYPE: u32 = 0o170_000;

fn read_entry(line: &str) -> Option<Entry> {
    let mut fields = line.splitn(7, ' ');
    let mode = u32::from_str_radix(fields.next()?, 16).ok()?;
    let blocks: u64 = fields.next()?.parse().ok()?;
    let block_size: u64 = fields.next()?.parse().ok()?;
    let timestamp = |value: &str| value.parse::<i64>().ok().filter(|&s| !matches!(s, -1 | 0));
    let modified = timestamp(fields.next()?).unwrap_or_default();
    let created = timestamp(fields.next()?);
    let accessed = timestamp(fields.next()?);
    let path = fields.next()?;
    let kind = match mode & FILE_TYPE {
        0o040_000 => EntryKind::Folder,
        0o100_000 => EntryKind::File,
        0o120_000 => EntryKind::Link { to_folder: false },
        _ => EntryKind::Other,
    };
    let name = path.rsplit('/').next().filter(|name| !name.is_empty());
    Some(Entry {
        name: name.unwrap_or("/").to_owned(),
        path: path.to_owned(),
        kind,
        bytes: if kind == EntryKind::File {
            blocks.saturating_mul(block_size)
        } else {
            0
        },
        modified,
        created,
        accessed,
        identity: None,
    })
}

fn read_listing(text: &str) -> ListOutcome {
    let mut lines = text.lines();
    match lines.next() {
        Some("listed") => {}
        Some("missing") => return Err(ListError::NotFound),
        Some("not-a-folder") => return Err(ListError::NotAFolder),
        Some("denied") => return Err(ListError::Denied),
        _ => return Err(ListError::Unavailable),
    }
    let mut entries: Vec<Entry> = lines
        .by_ref()
        .take_while(|line| *line != "links")
        .filter_map(read_entry)
        .collect();
    let folders: std::collections::HashSet<&str> = lines.collect();
    for entry in &mut entries {
        if let EntryKind::Link { to_folder } = &mut entry.kind {
            *to_folder = folders.contains(entry.path.as_str());
        }
    }
    Ok(entries)
}

impl SshEndpoint {
    pub(crate) fn list(&self, session: &AgentSession, target: &ListTarget) -> ListOutcome {
        let request = AgentRequest::List {
            target: target.clone(),
        };
        match session.ask(request) {
            Ok(Some(AgentEvent::Listed { outcome })) => outcome,
            _ => self
                .list_posix_fallback(target)
                .unwrap_or_else(|error| Err(ListError::System(error.to_string()))),
        }
    }

    fn list_posix_fallback(&self, target: &ListTarget) -> Result<ListOutcome> {
        let mut command = self.base_ssh_command();
        command.arg(LIST);
        run_listing(command, target)
    }
}

fn run_listing(mut command: Command, target: &ListTarget) -> Result<ListOutcome> {
    let (kind, paths) = match target {
        ListTarget::Folder(folder) => ("folder", std::slice::from_ref(folder)),
        ListTarget::Paths(paths) => ("paths", paths.as_slice()),
    };
    let one_line = |path: &&String| !path.contains(['\n', '\r', '\0']);
    let paths: Vec<&str> = paths.iter().filter(one_line).map(String::as_str).collect();
    if kind == "folder" && paths.is_empty() {
        bail!("Unsupported path for line-based remote listing");
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Failed to launch ssh")?;
    let mut input = child.stdin.take().context("Missing ssh stdin")?;
    let question = format!("{kind}\n{}\n", paths.join("\n"));
    let writer = std::thread::spawn(move || input.write_all(question.as_bytes()));
    let output = child.wait_with_output()?;
    let _ = writer.join();
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        bail!("{}", reason.trim());
    }
    Ok(read_listing(&String::from_utf8_lossy(&output.stdout)))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn list_without_agent(target: &ListTarget, home: &str) -> ListOutcome {
        let mut command = Command::new("sh");
        command.env("HOME", home).arg("-c").arg(LIST);
        run_listing(command, target).unwrap()
    }

    #[test]
    fn a_host_without_the_agent_lists_the_same_entries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.to_string_lossy().into_owned();
        std::fs::create_dir(root.join("a folder")).unwrap();
        std::fs::write(root.join(".hidden"), vec![1u8; 9000]).unwrap();
        std::os::unix::fs::symlink(root.join("a folder"), root.join("link")).unwrap();
        std::os::unix::fs::symlink(root.join("gone"), root.join("broken")).unwrap();

        let sorted = |outcome: ListOutcome| {
            let mut entries = outcome.unwrap();
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            for entry in &mut entries {
                entry.identity = None;
            }
            entries
        };
        let folder = ListTarget::Folder(home.clone());
        let expected = sorted(heft_scanner::list(&folder));
        assert_eq!(expected.len(), 4);
        assert_eq!(sorted(list_without_agent(&folder, &home)), expected);
        let from_home = ListTarget::Folder("~".into());
        assert_eq!(sorted(list_without_agent(&from_home, &home)), expected);

        let paths = ListTarget::Paths(vec!["~".into(), "~/.hidden".into(), "/gone/x".into()]);
        let found = list_without_agent(&paths, &home).unwrap();
        assert_eq!(found[0].path, home);
        assert_eq!(found.len(), 2);
        let list_of = |name: &str| {
            let target = ListTarget::Folder(format!("{home}/{name}"));
            list_without_agent(&target, &home)
        };
        assert_eq!(list_of("gone"), Err(ListError::NotFound));
        assert_eq!(list_of(".hidden"), Err(ListError::NotAFolder));
        assert_eq!(list_of("a folder"), Ok(Vec::new()));
    }

    #[test]
    fn item_dates_remote_stat_skips_unknown_birth_time() {
        let entry = read_entry("81a4 16 512 1700000000 0 1600000000 /with spaces").unwrap();
        assert_eq!(entry.name, "with spaces");
        assert_eq!(entry.modified, 1700000000);
        assert_eq!(entry.created, None);
        assert_eq!(entry.accessed, Some(1600000000));
    }
}
