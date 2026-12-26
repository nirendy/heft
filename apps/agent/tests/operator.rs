use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

fn run(home: &Path, args: &[&str], success: bool) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_heft-agent"))
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(result.status.success(), success, "{args:?}: {result:?}");
    String::from_utf8(result.stdout).unwrap()
}

fn json(home: &Path, args: &[&str]) -> Value {
    let mut args = args.to_vec();
    if !args.contains(&"--json") {
        args.push("--json");
    }
    serde_json::from_str(&run(home, &args, true)).unwrap()
}

fn failure(home: &Path, args: &[&str], code: i32) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_heft-agent"))
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(code), "{args:?}: {result:?}");
    String::from_utf8(result.stderr).unwrap()
}

#[test]
fn every_tree_command_shares_lens_names_views_and_focus() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let repo = home.join("repos/app");
    fs::create_dir_all(repo.join("target")).unwrap();
    fs::write(repo.join("target/out"), vec![1; 65536]).unwrap();
    fs::write(repo.join("main.rs"), vec![1; 16384]).unwrap();
    let root = home.join("repos");
    let root = root.to_str().unwrap();
    let saved = json(&home, &["snapshot", "save", root, "--json"]);
    let id = saved["id"].as_str().unwrap();
    let scan = ["scan", root];
    let show = ["snapshot", "show", id];
    let changes = ["changes", id, id];
    for command in [&scan[..], &show[..], &changes[..]] {
        let with = |extra: &[&'static str]| [command, extra].concat();
        for wrong in [
            ["--lens-route", "Bogus"],
            ["--view", "Bogus"],
            ["--focus", "Bogus=x"],
        ] {
            let message = failure(&home, &with(&wrong), 1);
            assert!(message.contains("Bogus"), "{message}");
            assert!(message.contains("choose from"), "{message}");
        }
        run(&home, &with(&["--lens-route", "care,MATERIAL"]), true);
    }
    for command in [&scan[..], &show[..]] {
        let text = |extra: &[&'static str]| run(&home, &[command, extra].concat(), true);
        let routed = text(&["--lens-route", "care,material"]);
        assert!(routed.contains("Regenerable"), "{routed}");
        assert!(!routed.contains("Unmarked"), "{routed}");
        assert_eq!(
            routed.split_once('\n').unwrap().1,
            text(&["--view", "care material"])
                .split_once('\n')
                .unwrap()
                .1
        );
        let cleanup = text(&["--view", "regenerable cleanup"]);
        assert!(cleanup.contains("Care=Regenerable"), "{cleanup}");
        assert!(!cleanup.contains("main.rs"), "{cleanup}");
        assert!(text(&["--focus", "care=important"]).contains("main.rs"));
        let empty = failure(&home, &[command, &["--focus", "Care=nope"]].concat(), 1);
        assert!(empty.contains("Regenerable"), "{empty}");
    }
}

#[test]
fn usage_errors_and_closed_pipes_exit_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    assert!(failure(&home, &["scan"], 2).contains("<PATH>"));
    assert!(failure(&home, &["nonsense"], 2).contains("nonsense"));
    assert!(failure(&home, &["scan", "/no/such/dir"], 1).contains("/no/such/dir"));
    assert!(run(&home, &[], true).contains("heft snapshot save"));
    let mut child = Command::new(env!("CARGO_BIN_EXE_heft-agent"))
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .args(["lenses", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let result = child.wait_with_output().unwrap();
    assert_eq!(result.status.code(), Some(0), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");
}

#[test]
fn tag_preview_apply_and_clear_preserve_inheritance() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let path = home.join("Projects/app/out");
    let path = path.to_str().unwrap();
    run(&home, &["lenses"], true);
    let tag = ["tag", path, "Material", "Build Artifacts"];
    let preview = json(&home, &tag);
    assert_eq!(preview["before"]["Care"], "Important");
    assert_eq!(preview["after"]["Care"], "Regenerable");
    assert_eq!(json(&home, &tag), preview);
    let text = run(&home, &tag, true);
    assert!(text.contains("changes[2]{"), "{text}");
    assert!(text.contains("Regenerable"), "{text}");
    assert!(text.contains("--apply"), "{text}");
    json(
        &home,
        &["tag", path, "Material", "Build Artifacts", "--apply"],
    );
    let clear = json(&home, &["tag", path, "Material", "--clear", "--apply"]);
    assert_eq!(clear["before"], preview["after"]);
    assert_eq!(clear["after"], preview["before"]);
    assert_eq!(
        json(&home, &["tag", path, "material", "Build Artifacts"]),
        preview
    );
    assert!(failure(&home, &["tag", path, "Care", "Important"], 1).contains("tag Material"));
    run(&home, &["tag", "/tmp/*", "Tool", "Test", "--apply"], false);
}

fn lens_file(home: &Path) -> std::path::PathBuf {
    let settings = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/heft")
    } else {
        home.join(".config/heft")
    };
    settings.join("lenses/config.yaml")
}

#[test]
fn a_note_is_previewed_saved_read_and_cleared() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let cache = home.join(".cache/rollback");
    fs::create_dir_all(&cache).unwrap();
    fs::write(cache.join("data"), vec![1; 16384]).unwrap();
    let path = cache.to_str().unwrap();
    let root = home.join(".cache");
    let root = root.to_str().unwrap();
    run(&home, &["lenses"], true);
    let file = lens_file(&home);
    let untouched = fs::read(&file).unwrap();
    let text = "My last rollback copy";
    let set = ["note", "set", path, "decision", text];
    let preview = json(&home, &set);
    assert_eq!(preview["after"], text);
    assert_eq!(preview["saved"], false);
    assert!(run(&home, &set, true).contains("heft tag"));
    assert_eq!(fs::read(&file).unwrap(), untouched);
    assert_eq!(json(&home, &["note", "list"])["notes"], json_list(&[]));

    let tag = ["tag", path, "Decision", "Keep", "--apply"];
    assert!(json(&home, &tag).get("notes").is_none());
    let saved = json(&home, &[&set[..], &["--apply"]].concat());
    assert_eq!(
        (&saved["mark"], &saved["saved"]),
        (&"Keep".into(), &true.into())
    );
    let inside = format!("{path}/data");
    let shown = json(&home, &["note", "show", &inside]);
    let decision = shown["marks"].as_array().unwrap().iter();
    let decision: Vec<_> = decision.filter(|m| m["dimension"] == "Decision").collect();
    assert_eq!(decision.len(), 1);
    assert_eq!(decision[0]["mark"], "Keep");
    assert_eq!(decision[0]["note"], text);
    assert_eq!(decision[0]["note_at"], path);
    let above = json(&home, &["note", "show", "~/.cache"]);
    assert_eq!(above["notes_inside"][0]["path"], "~/.cache/rollback");
    let review = json(&home, &["review", root]);
    assert_eq!(review["candidates"][0]["notes"]["Decision"], text);
    let retag = json(&home, &["tag", path, "Decision", "Archive"]);
    assert_eq!(retag["notes"]["Decision"], text);

    assert!(failure(&home, &["note", "set", path, "Care", "x"], 1).contains("Material"));
    assert!(failure(&home, &["note", "set", "a/*", "Decision", "x"], 1).contains("literal"));
    let clear = ["note", "clear", path, "Decision", "--apply"];
    let cleared = json(&home, &clear);
    assert_eq!(
        (&cleared["before"], &cleared["after"]),
        (&text.into(), &Value::Null)
    );
    assert_eq!(cleared["mark"], "Keep");
    assert_eq!(json(&home, &["note", "list"])["notes"], json_list(&[]));
}

fn json_list(items: &[Value]) -> Value {
    Value::Array(items.to_vec())
}

#[test]
fn moving_marks_to_notes_is_previewed_and_keeps_the_old_file() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let file = home.join("custom rules.yaml");
    let old = "# mine
home: /home/example
dimensions:
- dimension: Verdict
  marks: {Keep: [~/old/**]}
- dimension: Because
  marks:
    Last rollback copy: [~/old/**]
    Shared with the printer: ['~/{scans,prints}', '**/spool']
";
    fs::write(&file, old).unwrap();
    let config = ["--config", file.to_str().unwrap()];
    let command = [&["note", "move", "because", "Verdict"], &config[..]].concat();
    let preview = json(&home, &command);
    assert_eq!(preview["notes"].as_array().unwrap().len(), 4);
    assert_eq!(preview["notes"][0]["mark"], "Keep");
    assert_eq!(preview["old_file"], Value::Null);
    assert_eq!(fs::read_to_string(&file).unwrap(), old);
    let moved = json(&home, &[&command[..], &["--apply"]].concat());
    assert_eq!(moved["notes"], preview["notes"]);
    let copy = moved["old_file"].as_str().unwrap();
    assert_eq!(fs::read_to_string(copy).unwrap(), old);
    let listed = json(&home, &[&["note", "list"], &config[..]].concat());
    let listed = listed["notes"].as_array().unwrap();
    assert_eq!(listed.len(), 4);
    for note in preview["notes"].as_array().unwrap() {
        let same = |row: &&Value| row["path"] == note["path"] && row["note"] == note["note"];
        assert!(listed.iter().any(|row| same(&row)), "{note}");
    }
    failure(&home, &[&command[..], &["--apply"]].concat(), 1);
    let clear = ["note", "clear", "**/spool", "Verdict", "--apply"];
    let cleared = json(&home, &[&clear[..], &config[..]].concat());
    assert_eq!(cleared["before"], "Shared with the printer");
    assert_eq!(cleared["after"], Value::Null);
    assert!(!lens_file(&home).exists());
}

fn script(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn explain_names_the_winner_the_losers_and_the_reach_on_every_host() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let (home, far) = (root.join("here"), root.join("far"));
    fs::create_dir_all(home.join(".ssh")).unwrap();
    fs::create_dir_all(home.join("repos/shop/target")).unwrap();
    fs::write(home.join("repos/shop/target/out"), vec![1; 65536]).unwrap();
    fs::write(home.join(".ssh/config"), "Host build-box\n").unwrap();
    fs::create_dir_all(&far).unwrap();
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let remote = format!(
        "#!/bin/sh\nfor last; do :; done\nHOME='{}' exec sh -c \"$last\"\n",
        far.display()
    );
    script(&bin.join("ssh"), &remote);
    let path = std::env::join_paths(
        [bin.clone()]
            .into_iter()
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let run = |args: &[&str]| {
        let result = Command::new(env!("CARGO_BIN_EXE_heft-agent"))
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("PATH", &path)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{args:?}: {result:?}");
        String::from_utf8(result.stdout).unwrap()
    };
    run(&["lenses"]);
    let text = run(&["explain", "~/repos/shop/target", "--dimension", "care"]);
    assert!(text.contains("Care = Regenerable"), "{text}");
    assert!(text.contains("won    ~/{repos"), "{text}");
    assert!(text.contains("a rule closer to the item wins"), "{text}");
    assert!(text.contains("every host; Care follows"), "{text}");

    let repos = home.join("repos");
    let saved: Value = serde_json::from_str(&run(&[
        "--json",
        "snapshot",
        "save",
        repos.to_str().unwrap(),
    ]))
    .unwrap();
    let id = saved["id"].as_str().unwrap();
    let measured = [
        "explain",
        "~/repos",
        "--dimension",
        "Decision",
        "--snapshot",
        id,
    ];
    assert!(run(&measured).contains(" in 1 files"));

    let shared = far.join("repos/shop");
    let shared = shared.to_str().unwrap();
    run(&[
        "tag",
        shared,
        "Material",
        "Backups",
        "--only-on",
        "build-box",
        "--apply",
    ]);
    let there: Value = serde_json::from_str(&run(&[
        "--json",
        "explain",
        "~/repos/shop",
        "--host",
        "build-box",
        "--dimension",
        "material",
    ]))
    .unwrap();
    let there = &there["explained"];
    assert_eq!(there["host"], "ssh:build-box");
    assert_eq!(there["lenses"][0]["mark"], "Backups");
    assert_eq!(
        there["lenses"][0]["rules"][1]["passed_over"],
        "farther_folder"
    );
    let ask = [
        "Material",
        "Synced from the laptop",
        "--only-on",
        "build-box",
    ];
    let set = [&["note", "set", shared][..], &ask, &["--apply"]].concat();
    assert!(run(&set).contains("Synced from the laptop"));
    let same = ["note", "show", "~/repos/shop"];
    let shown = run(&[&same[..], &["--host", "build-box"]].concat());
    assert!(shown.contains("Synced from the laptop"), "{shown}");
    assert!(!run(&same).contains("Synced from the laptop"));
    let listed = run(&["note", "list"]);
    assert!(listed.contains("build-box:~/repos/shop"), "{listed}");
    assert!(listed.contains("Backups"), "{listed}");
    let told = run(&["explain", "~/repos/shop", "--host", "build-box"]);
    assert!(told.contains("note   “Synced from the laptop”"), "{told}");
    let here = run(&["explain", "~/repos/shop", "--dimension", "material"]);
    assert!(here.contains("Material = Source Code"), "{here}");
    assert!(here.contains("only applies on build-box"), "{here}");
    assert!(failure(&home, &["explain", "/x", "--host", "nowhere"], 1).contains("build-box"));
    assert!(failure(&home, &["explain", "/x", "--dimension", "nope"], 1).contains("choose from"));
}

#[test]
fn a_process_can_count_for_the_project_that_started_it() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let project = home.join("repos/shop");
    fs::create_dir_all(&project).unwrap();
    run(&home, &["lenses"], true);
    let off = ["lenses", "--from-parent", "project", "--off"];
    assert_eq!(json(&home, &off)["saved"], false);
    run(&home, &[&off[..], &["--apply"]].concat(), true);
    let mut started = Command::new("sh")
        .args(["-c", "(cd /; exec sleep 60) & echo $!; wait"])
        .current_dir(&project)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    let output = started.stdout.take().unwrap();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(output), &mut line).unwrap();
    let pid = line.trim();
    let number: u32 = pid.parse().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let ask = [
        "explain",
        pid,
        "--dimension",
        "Project",
        "--resource",
        "memory",
    ];
    let before = json(&home, &ask);
    let hint = run(&home, &ask, true);
    let on = json(&home, &["lenses", "--from-parent", "Project", "--apply"]);
    let after = json(&home, &ask);
    let _ = Command::new("kill").arg(pid).status();
    let _ = started.wait();
    let before = &before["explained"]["lenses"][0];
    assert_eq!(before["mark"], Value::Null);
    assert_eq!(before["parent_mark"]["mark"], "shop");
    assert!(hint.contains("heft lenses --from-parent"), "{hint}");
    assert_eq!(on["saved"], true);
    let found = on["processes"].as_array().unwrap();
    assert!(found.iter().any(|p| p["pid"] == number));
    let after = &after["explained"]["lenses"][0];
    assert_eq!(after["mark"], "shop");
    assert_eq!(after["rules"][0]["found_by"]["parent"]["pid"], started.id());
}

#[test]
fn review_never_calls_something_safe_against_the_lens_rules() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let root = home.join(".cache");
    for name in ["disposable", "precious"] {
        fs::create_dir_all(root.join(name)).unwrap();
        fs::write(root.join(name).join("data"), vec![1; 16384]).unwrap();
    }
    let root = root.to_str().unwrap();
    let precious = home.join(".cache/precious");
    let precious = precious.to_str().unwrap();
    run(&home, &["lenses"], true);
    json(
        &home,
        &["tag", precious, "Material", "Documents", "--apply"],
    );
    let report = json(&home, &["review", root]);
    let safety: Vec<_> = report["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["path"] == precious, c["safety"].clone()))
        .collect();
    assert_eq!(safety, [(false, serde_json::json!("safe"))]);
    run(&home, &["review", root, "--trash", precious], false);
}

#[test]
fn review_requires_a_live_exact_candidate_and_matching_size() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let root = home.join(".cache");
    let cache = root.join("sample");
    fs::create_dir_all(&cache).unwrap();
    let file = cache.join("data");
    fs::write(&file, vec![42; 16384]).unwrap();
    let root = root.to_str().unwrap();
    let path = cache.to_str().unwrap();
    let report = json(&home, &["review", root]);
    assert_eq!(report["candidates"][0]["path"], path);
    assert_eq!(report["child_gaps"][0]["path"], path);
    let text = run(&home, &["review", root], true);
    assert!(text.contains("candidates[1]{"), "{text}");
    let preview = json(&home, &["review", root, "--trash", path]);
    assert_eq!(
        preview["preview"]["bytes"],
        report["candidates"][0]["bytes"]
    );
    run(
        &home,
        &[
            "review",
            root,
            "--trash",
            path,
            "--apply",
            "0",
            "--identity",
            preview["identity"].as_str().unwrap(),
        ],
        false,
    );
    run(
        &home,
        &["review", root, "--trash", file.to_str().unwrap()],
        false,
    );
    run(
        &home,
        &["review", "--snapshot", "saved", "--trash", path],
        false,
    );
    assert!(file.exists());
}

#[cfg(unix)]
#[test]
fn file_review_requires_a_live_unchanged_regular_file() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let dir = home.join("archive candidates");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("old.zip");
    fs::write(&path, vec![8; 32768]).unwrap();
    std::os::unix::fs::symlink(&path, dir.join("alias")).unwrap();
    let root = dir.to_str().unwrap();
    assert_eq!(
        json(&home, &["review", root, "--files"])["files"][0]["path"],
        path.to_str().unwrap()
    );
    let review = ["review", root, "--files", "--unmodified-for", "1"];
    assert_eq!(json(&home, &review)["files"], serde_json::json!([]));
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(172800))
        .unwrap();
    let report = json(&home, &review);
    let files = report["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"], path.to_str().unwrap());
    assert!(files[0]["modified_at_unix"].is_i64());
    let id = files[0]["identity"].as_str().unwrap().to_string();
    assert_eq!(report["destinations"], serde_json::json!([]));
    let saved = json(&home, &["snapshot", "save", root, "--json"]);
    let preview = [
        "review",
        "--snapshot",
        saved["id"].as_str().unwrap(),
        "--files",
        "--unmodified-for",
        "1",
    ];
    assert_eq!(
        json(&home, &preview)["files"][0]["identity"],
        files[0]["identity"]
    );
    let mut args = vec!["review", root];
    args.extend([
        "--archive",
        path.to_str().unwrap(),
        "--identity",
        &id,
        "--to",
        home.to_str().unwrap(),
    ]);
    run(&home, &args, false);
    let settings = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/heft")
    } else {
        home.join(".config/heft")
    };
    fs::create_dir_all(&settings).unwrap();
    fs::write(
        settings.join("settings.yaml"),
        format!(
            "archive_destinations:\n  - name: local\n    adapter: volume\n    location: {}\n",
            home.display()
        ),
    )
    .unwrap();
    assert_eq!(json(&home, &preview)["destinations"][0]["name"], "local");
    fs::write(&path, b"changed").unwrap();
    let mut stale = preview[..3].to_vec();
    stale.extend([
        "--archive",
        path.to_str().unwrap(),
        "--identity",
        &id,
        "--to",
        "local",
    ]);
    run(&home, &stale, false);
    assert!(!home.join("old.zip").exists());
    assert!(path.exists());
    run(
        &home,
        &[
            "review",
            "--snapshot",
            "saved",
            "--files",
            "--unmodified-for",
            "1",
        ],
        false,
    );
}

#[test]
fn saved_lenses_replay_without_a_source_and_do_not_mix_roots() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let root = home.join("sample");
    let other = home.join("other");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&other).unwrap();
    let file = root.join("blob");
    let path = root.to_str().unwrap();
    run(&home, &["lenses"], true);
    fs::write(&file, vec![1; 8192]).unwrap();
    let save = ["snapshot", "save", path, "--json"];
    let first = json(&home, &save);
    assert_eq!(first["has_cpu"], false);
    assert_eq!(first["has_memory"], false);
    let id = first["id"].as_str().unwrap();
    fs::write(&file, vec![2; 65536]).unwrap();
    let last = json(&home, &save);
    fs::rename(&root, home.join("offline")).unwrap();
    let setup = json(&home, &["review", "--snapshot", id, "--setup"]);
    assert!(setup["questions"].is_array());
    json(&home, &["tag", path, "Project", "Demo", "--apply"]);
    json(
        &home,
        &["snapshot", "save", other.to_str().unwrap(), "--json"],
    );
    run(&home, &["snapshot", "show"], false);
    let view = json(
        &home,
        &[
            "snapshot",
            "show",
            "--root",
            path,
            "--focus",
            "Project=Demo",
            "--json",
        ],
    );
    assert_eq!(view["snapshot"]["id"], last["id"]);
    assert!(view["tree"]["nodes"][0]["size"].as_u64().unwrap() > 0);
    let diff = json(&home, &["changes", id, "--lens-route", "Project", "--json"]);
    assert_eq!(diff["after_id"], last["id"]);
    assert_eq!(diff["tree"]["nodes"][1]["label"], "Demo");
    run(&home, &["changes", last["id"].as_str().unwrap()], false);
    run(&home, &["snapshot", "show", id, "--resource", "cpu"], false);
    run(&home, &["changes", id, "live"], false);
    run(
        &home,
        &["snapshot", "show", id, "--focus", "Invalid=Demo"],
        false,
    );
}
