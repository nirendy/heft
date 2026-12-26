use heft_core::resources::ProcessInfo;
use heft_core::{HostId, Resource};
use heft_lenses::{LensConfig, LensEngine, LensExplainRow, MarkedPlace, RuleScope};

const HOME: &str = "/home/example";
const RULES: &str = "
home: /home/example
dimensions:
- dimension: Decision
  policy: {resources: [disk]}
  marks:
    Keep: [~/backups, /srv/data]
    Remove: ['box:~/backups', 'box:/srv/data', 'lab:~/scratch']
  notes:
    ~/backups: My last rollback copy
    box:/srv/data: Moved to the archive
    ~/scratch: Rebuilt every night
    '{box,lab}:~/shared/**': Only the servers sync this
- dimension: Project
  policy: {from_parent: true}
  each: [~/repos/*]
  notes:
    ~/repos/shop: The demo for the fair
    ~/repos/blog: Paused until spring
";

fn engine(host: &str, home: &str) -> LensEngine {
    let own = LensEngine::from_yaml(RULES.as_bytes()).unwrap();
    own.at(&HostId::from(host), home).unwrap()
}

fn note(engine: &LensEngine, path: &str) -> Option<String> {
    let home = &engine.config().home;
    engine.notes(&path.replace('~', home)).remove("Decision")
}

fn row(rows: Vec<LensExplainRow>, dimension: &str) -> LensExplainRow {
    let mut rows = rows.into_iter();
    rows.find(|row| row.dimension == dimension).unwrap()
}

#[test]
fn a_note_is_shown_only_on_the_hosts_whose_decision_it_explains() {
    let (here, there) = (engine("local", HOME), engine("ssh:box", "/srv/me"));
    let lab = engine("ssh:lab", "/srv/me");
    let backup = Some("My last rollback copy".to_owned());
    for (path, on_local, on_box, on_lab) in [
        ("~/backups/db", backup.as_deref(), None, backup.as_deref()),
        ("/srv/data/x", None, Some("Moved to the archive"), None),
        (
            "~/scratch",
            Some("Rebuilt every night"),
            Some("Rebuilt every night"),
            Some("Rebuilt every night"),
        ),
        (
            "~/shared/a",
            None,
            Some("Only the servers sync this"),
            Some("Only the servers sync this"),
        ),
        ("/home/example/backups", backup.as_deref(), None, None),
    ] {
        assert_eq!(note(&here, path).as_deref(), on_local, "{path} here");
        assert_eq!(note(&there, path).as_deref(), on_box, "{path} on box");
        assert_eq!(note(&lab, path).as_deref(), on_lab, "{path} on lab");
    }
    assert_eq!(there.note_set_here("Decision", "/srv/me/backups"), None);
    assert!(there.note_is_for_others("Decision", "/srv/me/backups"));
    assert!(!here.note_is_for_others("Decision", "/home/example/backups"));
}

#[test]
fn a_note_that_explains_another_hosts_decision_stays_beside_its_rule() {
    let there = engine("ssh:box", "/srv/me");
    let backups = row(there.explain_path("/srv/me/backups/db"), "Decision");
    assert_eq!(backups.mark.as_deref(), Some("Remove"));
    assert_eq!((&backups.note, &backups.note_at), (&None, &None));
    let lost: Vec<_> = backups.rules.iter().filter(|r| !r.decides()).collect();
    assert_eq!(lost[0].mark, "Keep");
    assert_eq!(lost[0].note.as_deref(), Some("My last rollback copy"));

    let data = row(there.explain_path("/srv/data"), "Decision");
    assert_eq!(data.note.as_deref(), Some("Moved to the archive"));
    let both = RULES.replace("  notes:", "  notes:\n    /srv/data: Raw photos");
    let own = LensEngine::from_yaml(both.as_bytes()).unwrap();
    let there = own.at(&HostId::ssh("box"), "/srv/me").unwrap();
    let data = row(there.explain_path("/srv/data"), "Decision");
    assert_eq!(data.note.as_deref(), Some("Moved to the archive"));
    assert_eq!(data.rules[1].note.as_deref(), Some("Raw photos"));

    let here = engine("local", HOME);
    let backups = row(here.explain_path("/home/example/backups"), "Decision");
    assert_eq!(backups.note.as_deref(), Some("My last rollback copy"));
    assert!(backups.rules.iter().all(|rule| rule.note.is_none()));
}

#[test]
fn notes_inside_a_folder_leave_out_those_of_other_hosts() {
    let inside = |engine: &LensEngine, folder: &str| {
        let found = engine.notes_inside(folder).map(|written| written.note);
        found.map(str::to_owned).collect::<Vec<_>>()
    };
    let there = engine("ssh:box", "/srv/me");
    assert_eq!(inside(&there, "/srv/data"), [""; 0]);
    assert_eq!(inside(&there, "/srv").len(), 5);
    let here = inside(&engine("local", HOME), HOME);
    assert!(here.contains(&"My last rollback copy".to_owned()));
    assert!(!here.contains(&"Only the servers sync this".to_owned()));
    assert!(!inside(&there, "/srv/me").contains(&"My last rollback copy".to_owned()));
}

#[test]
fn writing_a_note_for_one_host_leaves_the_other_notes_alone() {
    let there = HostId::ssh("box");
    let place = |pattern| MarkedPlace {
        pattern,
        host: &there,
        home: "/srv/me",
    };
    let mut config: LensConfig = LensEngine::from_yaml(RULES.as_bytes())
        .unwrap()
        .into_config();
    let mut write = |path, scope, text| {
        config
            .set_note_on("decision", &place(path), scope, text)
            .unwrap();
        config.dimension("Decision").unwrap().notes.clone()
    };
    let this_host = RuleScope::ThisHost;
    let notes = write("/srv/me/backups", this_host, Some("Old copies"));
    assert_eq!(notes["box:~/backups"], "Old copies");
    assert_eq!(notes["~/backups"], "My last rollback copy");
    let notes = write("~/shared", this_host, Some("Box alone"));
    assert_eq!(notes["lab:~/shared/**"], "Only the servers sync this");
    assert_eq!(notes["box:~/shared"], "Box alone");
    let notes = write("/home/example/x", RuleScope::EveryHost, Some("Not my home"));
    assert_eq!(notes["/home/example/x"], "Not my home");
    let notes = write("~/backups", this_host, None);
    assert!(!notes.contains_key("box:~/backups"));
    assert_eq!(notes["~/backups"], "My last rollback copy");
    let own = config.dimension("Decision").unwrap();
    let own = own.own_note(&place("/srv/data")).unwrap();
    assert_eq!(
        own,
        (RuleScope::ThisHost, "Moved to the archive".to_owned())
    );
}

#[test]
fn two_ways_to_write_one_place_show_both_notes() {
    let rules = "
home: /home/example
dimensions:
- dimension: Decision
  marks: {Keep: [~/x]}
  notes: {~/x: First, /home/example/x: Second, '~/x/**': First}
";
    let engine = LensEngine::from_yaml(rules.as_bytes()).unwrap();
    assert_eq!(note(&engine, "~/x/y").as_deref(), Some("First · Second"));
    let place = engine.place("~/x");
    let own = engine.config().dimension("Decision").unwrap();
    assert_eq!(own.own_note(&place).unwrap().1, "Second · First");
}

#[test]
fn moving_marks_keeps_the_host_each_text_was_for() {
    let rules = "
home: /home/example
dimensions:
- dimension: Verdict
  marks: {Keep: [~/a, /home/example/b]}
- dimension: Why
  marks:
    Synced: ['box:~/a/**', '{box,lab}:/home/example/b']
    Mine: [~/a, /home/example/b]
";
    let own = LensEngine::from_yaml(rules.as_bytes()).unwrap();
    let mut config = own.clone().into_config();
    config.move_marks_to_notes("Why", "Verdict").unwrap();
    let moved = LensEngine::new(config).unwrap();
    for (host, home) in [("local", HOME), ("box", "/srv/me"), ("lab", HOME)] {
        let on = |engine: &LensEngine| engine.at(&HostId::from(host), home).unwrap();
        let (before, after) = (on(&own), on(&moved));
        for path in [&format!("{home}/a/x"), "/home/example/b", "/srv/me/b"] {
            let mark = before.classify_path(path).remove("Why");
            assert_eq!(
                after.notes(path).remove("Verdict"),
                mark,
                "{path} on {host}"
            );
        }
    }
}

#[test]
fn a_mark_from_the_parent_brings_the_note_that_explains_it() {
    let process = |pid, ppid, cwd: &str| ProcessInfo {
        pid,
        ppid: Some(ppid),
        name: "chrome".into(),
        exe: Some("/opt/chromium/chrome".into()),
        cwd: Some(cwd.into()),
        ..Default::default()
    };
    let processes = [
        process(10, 1, "/home/example/repos/shop"),
        process(11, 10, "/"),
        process(12, 11, "/home/example/repos/blog"),
        process(20, 1, HOME),
    ];
    let engine = engine("local", HOME);
    let explained = |index: usize| {
        let rows = engine.explain_process(&processes[index], &processes, Resource::Cpu);
        let row = row(rows, "Project");
        (row.mark, row.note, row.note_at)
    };
    let shop = |text: &str| Some(text.to_owned());
    let demo = (
        shop("shop"),
        shop("The demo for the fair"),
        shop("/home/example/repos/shop"),
    );
    assert_eq!(explained(0), demo);
    assert_eq!(explained(1), demo);
    assert_eq!(explained(2).1, shop("Paused until spring"));
    assert_eq!(explained(3), (None, None, None));
}
