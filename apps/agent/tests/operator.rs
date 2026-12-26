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

#[cfg(unix)]
#[test]
fn file_changes_need_the_previewed_identity_and_never_overwrite() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let at = |name: &str| home.join(name).to_str().unwrap().to_owned();
    let (note, into) = (at("note"), at("into"));
    fs::write(&note, b"mine").unwrap();
    let new_folder = ["mkdir", &into];
    assert_eq!(json(&home, &new_folder)["applied"], false);
    assert!(!home.join("into").exists());
    json(&home, &[&new_folder[..], &["--apply"]].concat());
    assert!(home.join("into").is_dir());

    let copy = ["copy", &note, "--to", &into];
    let preview = json(&home, &copy);
    assert_eq!(preview["items"][0]["to"], at("into/note"));
    assert!(!home.join("into/note").exists());
    failure(&home, &[&copy[..], &["--apply"]].concat(), 1);
    let identity = preview["items"][0]["identity"].as_str().unwrap().to_owned();
    let approve = ["--apply", "--identity", &identity];
    json(&home, &[&copy[..], &approve].concat());
    assert_eq!(fs::read(home.join("into/note")).unwrap(), b"mine");
    failure(
        &home,
        &[&["move", &note, "--to", &into], &approve[..]].concat(),
        1,
    );
    assert!(home.join("note").exists());

    let rename = ["rename", &note, "renamed"];
    fs::write(&note, b"changed since").unwrap();
    failure(&home, &[&rename[..], &approve].concat(), 1);
    assert_eq!(fs::read(&note).unwrap(), b"changed since");
    let preview = json(&home, &rename);
    let identity = preview["items"][0]["identity"].as_str().unwrap();
    json(
        &home,
        &[&rename[..], &["--apply", "--identity", identity]].concat(),
    );
    assert_eq!(fs::read(home.join("renamed")).unwrap(), b"changed since");
    let hub = ["--hub", "http://127.0.0.1:1"];
    assert!(failure(&home, &[&hub[..], &new_folder].concat(), 1).contains("hub"));
}
