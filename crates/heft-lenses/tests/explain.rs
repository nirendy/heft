use heft_core::resources::ProcessInfo;
use heft_core::tree::{DiskTree, EntryStats, NodeKind};
use heft_core::{HostId, Resource};
use heft_lenses::{
    Evidence, KnownPaths, LensEngine, LensExplainRow, PassedOver, RuleKind, RuleScope, Seen,
    starter_config,
};
use std::collections::BTreeMap;
use std::num::NonZeroU64;

const HOME: &str = "/home/example";
const WRITTEN_BEFORE: &str = "
home: /home/example
covers: [disk, cpu, memory, network]
dimensions:
- dimension: Tool
  policy: {question: Which tool?, resources: [disk, cpu, memory, network], manual: false}
  marks:
    Alpha: [~/twice, 'pre*', /opt/*/lib, '~/repos/**/out', chrome]
    Beta: [~/twice/**, 'prefix*', '/opt/x/*', '~/repos/app/**/out', '~/nested/deep', '~/repos/app/pre']
    Gamma: ['~/nested/**', '**/bin/*', 'a:b', 'x:/**']
  each: [~/apps/*]
- dimension: Use
  policy: {question: What for?, resources: [disk, cpu, memory, network], manual: false}
  marks: {Own: ['~/**']}
  derive: {from: Tool, map: {Alpha: First}}
- dimension: Project
  policy: {question: Which project?, resources: [disk, cpu, memory, network], manual: false}
  each: [~/repos/*]
";

fn engine(rules: &str) -> LensEngine {
    LensEngine::from_yaml(rules.as_bytes()).unwrap()
}

fn starter() -> LensEngine {
    LensEngine::new(starter_config(HOME)).unwrap()
}

fn row(rows: Vec<LensExplainRow>, dimension: &str) -> LensExplainRow {
    let mut rows = rows.into_iter();
    rows.find(|row| row.dimension == dimension).unwrap()
}

fn losers(row: &LensExplainRow) -> Vec<(&str, &PassedOver)> {
    let passed = row.rules.iter().filter_map(|rule| {
        let reason = rule.passed_over.as_ref()?;
        Some((rule.mark.as_str(), reason))
    });
    passed.collect()
}

fn process(pid: u32, ppid: u32, name: &str, exe: &str, cwd: &str) -> ProcessInfo {
    ProcessInfo {
        start_time: NonZeroU64::new(u64::from(pid)),
        pid,
        ppid: Some(ppid),
        name: name.into(),
        exe: Some(exe.into()),
        cwd: Some(cwd.into()),
        cpu_pct: 1.0,
        rss_bytes: 1024,
        ..Default::default()
    }
}

fn chromium_in_a_test_and_on_the_desktop() -> Vec<ProcessInfo> {
    let chrome = "/opt/chromium/chrome";
    vec![
        process(1, 0, "init", "/sbin/init", "/"),
        process(10, 1, "node", "/usr/bin/node", "/home/example/repos/shop"),
        process(11, 10, "chrome", chrome, "/tmp/profile"),
        process(12, 11, "chrome", chrome, "/"),
        process(20, 1, "chrome", chrome, HOME),
        process(21, 20, "chrome", chrome, "/"),
    ]
}

fn marks(
    engine: &LensEngine,
    processes: &[ProcessInfo],
    dimension: &str,
) -> BTreeMap<u32, Option<String>> {
    let marks = engine.classify_processes(processes, Resource::Memory, &mut KnownPaths::default());
    let of = |(process, marks): (&ProcessInfo, std::sync::Arc<BTreeMap<String, String>>)| {
        (process.pid, marks.get(dimension).cloned())
    };
    processes.iter().zip(marks).map(of).collect()
}

#[test]
fn a_lens_file_from_an_earlier_version_keeps_every_answer() {
    let engine = engine(WRITTEN_BEFORE);
    for (path, tool, purpose) in [
        ("~/twice/x", "Alpha", "First"),
        ("~/prefixed", "Beta", "Own"),
        ("~/prelude", "Alpha", "First"),
        ("/opt/x/lib", "Alpha", "First"),
        ("~/repos/other/out", "Alpha", "First"),
        ("~/repos/app/a/out", "Beta", "Own"),
        ("~/nested/deep/x", "Beta", "Own"),
        ("~/nested/deep/bin/x", "Gamma", "Own"),
        ("~/repos/app/pre", "Beta", "Own"),
        ("~/repos/app/pre/a:b", "Gamma", "Own"),
        ("~/apps/Some.app/y", "Some", "Own"),
        ("~/x:", "Gamma", "Own"),
    ] {
        let marks = engine.classify_path(&path.replace('~', HOME));
        assert_eq!(marks["Tool"], tool, "{path}");
        assert_eq!(marks.get("Use").map_or("First", |m| m), purpose, "{path}");
    }
    let processes = chromium_in_a_test_and_on_the_desktop();
    let found = marks(&engine, &processes, "Project");
    let shop: Vec<u32> = found
        .into_iter()
        .filter_map(|(pid, m)| m.map(|_| pid))
        .collect();
    assert_eq!(shop, [10]);
    assert_eq!(
        marks(&engine, &processes, "Tool")[&20].as_deref(),
        Some("Alpha")
    );
}

#[test]
fn an_explanation_always_agrees_with_the_mark_it_explains() {
    for engine in [starter(), engine(WRITTEN_BEFORE)] {
        let names = [
            "", "repos", "app", "target", "out", ".cache", "Library", "bin", "node", "twice", "pre",
        ];
        for first in names {
            for second in names {
                for third in names {
                    for root in [HOME, "/opt", "/usr"] {
                        let path = format!("{root}/{first}/{second}/{third}");
                        let marks = engine.classify_path(&path);
                        for row in engine.explain_path(&path) {
                            assert_eq!(row.mark.as_ref(), marks.get(&row.dimension), "{path}");
                            let deciding: Vec<_> =
                                row.rules.iter().filter(|rule| rule.decides()).collect();
                            assert!(deciding.len() <= 1, "{path}: {deciding:?}");
                            assert!(
                                deciding
                                    .iter()
                                    .all(|rule| Some(&rule.mark) == row.mark.as_ref())
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn each_rule_that_loses_says_why() {
    let engine = engine(WRITTEN_BEFORE);
    let why = |path: &str| {
        let found = row(engine.explain_path(&path.replace('~', HOME)), "Tool");
        let losers = losers(&found).into_iter();
        let losers = losers.map(|(mark, why)| (mark.to_owned(), why.clone()));
        losers.collect::<Vec<_>>()
    };
    let beta = |why| ("Beta".to_owned(), why);
    let alpha = |why| ("Alpha".to_owned(), why);
    let gamma = |why| ("Gamma".to_owned(), why);
    assert_eq!(why("~/twice"), [beta(PassedOver::LaterInOrder)]);
    assert_eq!(why("~/nested/deep"), [gamma(PassedOver::FartherFolder)]);
    assert_eq!(why("~/repos/app/pre"), [alpha(PassedOver::BroaderKind)]);
    assert_eq!(why("~/repos/app/out"), [alpha(PassedOver::ShorterPattern)]);
    assert_eq!(why("~/prefix"), [alpha(PassedOver::ShorterPattern)]);
    let purpose = row(engine.explain_path(&format!("{HOME}/twice")), "Use");
    assert_eq!(purpose.mark.as_deref(), Some("First"));
    let follows = PassedOver::FollowsLens {
        lens: "Tool".into(),
    };
    assert_eq!(losers(&purpose), [("Own", &follows)]);
}

#[test]
fn a_rule_can_name_one_host_and_beats_an_equal_rule_for_all() {
    let rules = "
home: /home/example
dimensions:
- dimension: Material
  marks:
    Archive: ['box:/srv/data', '{box,lab}:~/old/**', 'box:**/dump']
    Build: [/srv/data, ~/old, /srv/data/build]
  each: ['box:~/repos/*']
";
    let here = engine(rules);
    let on = |name: &str| here.at(&HostId::ssh(name), "/home/other").unwrap();
    let mark = |lens: &LensEngine, path: &str| lens.classify_path(path).remove("Material");
    let is = |name: &str| Some(name.to_owned());
    assert_eq!(mark(&here, "/srv/data"), is("Build"));
    assert_eq!(mark(&on("box"), "/srv/data"), is("Archive"));
    assert_eq!(mark(&on("box"), "/srv/data/build"), is("Build"));
    assert_eq!(mark(&on("lab"), "/srv/data"), is("Build"));
    assert_eq!(mark(&on("lab"), "/home/other/old/x"), is("Archive"));
    assert_eq!(mark(&here, "/home/example/old/x"), is("Build"));
    assert_eq!(mark(&on("box"), "/x/dump"), is("Archive"));
    assert_eq!(mark(&here, "/x/dump"), None);
    assert_eq!(mark(&on("box"), "/home/other/repos/shop"), is("shop"));
    assert_eq!(on("box").collections(), ["/home/other/repos"]);
    assert!(here.collections().is_empty());

    let there = row(on("box").explain_path("/srv/data"), "Material");
    assert_eq!(losers(&there), [("Build", &PassedOver::EveryHost)]);
    let local = row(here.explain_path("/srv/data"), "Material");
    let other = PassedOver::OtherHost { host: "box".into() };
    assert_eq!(losers(&local), [("Archive", &other)]);
}

#[test]
fn chromium_from_a_test_counts_for_the_project_and_the_browser_does_not() {
    let processes = chromium_in_a_test_and_on_the_desktop();
    let engine = starter();
    let shop = Some("shop".to_owned());
    let expected = [
        (1, None),
        (10, shop.clone()),
        (11, shop.clone()),
        (12, shop),
        (20, None),
        (21, None),
    ];
    assert_eq!(marks(&engine, &processes, "Project"), expected.into());

    let helper = row(
        engine.explain_process(&processes[3], &processes, Resource::Cpu),
        "Project",
    );
    assert_eq!(helper.mark.as_deref(), Some("shop"));
    let parent = Evidence::Parent {
        pid: 10,
        name: "node".into(),
    };
    assert_eq!(helper.rules[0].found_by, parent);
    assert_eq!(helper.rules[0].at, "/home/example/repos/shop");
    assert_eq!(helper.rules[0].kind, RuleKind::EachFolder);

    let route = heft_lenses::LensRoute {
        arrange: vec!["Project".into()],
        filters: Default::default(),
    };
    let view = engine.project_processes(&processes, &route, Resource::Memory);
    let project = view.nodes.iter().find(|node| node.label == "shop").unwrap();
    assert_eq!(project.size, 3 * 1024);
}

#[test]
fn turning_on_parent_marks_is_offered_with_what_it_would_change() {
    let processes = chromium_in_a_test_and_on_the_desktop();
    let engine = engine(WRITTEN_BEFORE);
    let explained = engine.explain_process(&processes[2], &processes, Resource::Cpu);
    let project = row(explained, "Project");
    assert_eq!(project.mark, None);
    let offered = project.parent_mark.unwrap();
    assert_eq!((offered.mark.as_str(), offered.pid), ("shop", 10));
    let changed = engine.marks_from_parents("Project", &processes).unwrap();
    let pids: Vec<u32> = changed.iter().map(|process| process.pid).collect();
    assert_eq!(pids, [11, 12]);
}

#[test]
fn a_parent_is_only_believed_when_it_can_be_the_parent() {
    let mut processes = chromium_in_a_test_and_on_the_desktop();
    let engine = starter();
    processes[1].start_time = NonZeroU64::new(500);
    assert_eq!(marks(&engine, &processes, "Project")[&11], None);
    processes[1].start_time = None;
    processes[1].cwd = Some("/".into());
    processes[1].ppid = Some(12);
    for process in &mut processes {
        process.start_time = None;
    }
    assert_eq!(marks(&engine, &processes, "Project")[&12], None);
}

#[test]
fn a_correction_shows_everything_else_it_touches() {
    let processes = chromium_in_a_test_and_on_the_desktop();
    let engine = starter();
    let chrome = heft_lenses::process_rule(&processes[2]);
    let seen = Seen {
        tree: None,
        processes: &processes,
    };
    let everywhere = RuleScope::EveryHost;
    let reach = engine
        .reach("Project", &engine.place(&chrome), everywhere, seen)
        .unwrap();
    let pids: Vec<u32> = reach.processes.iter().map(|process| process.pid).collect();
    assert_eq!(pids, [11, 12, 20, 21]);
    assert_eq!(reach.processes[0].mark.as_deref(), Some("shop"));
    assert_eq!((reach.files, reach.only_on), (None, None));

    let mut tree = DiskTree::new(format!("{HOME}/repos"));
    let stats = |size| EntryStats {
        logical_size: size,
        allocated_size: size,
        file_count: u64::from(size > 0),
        mtime: 0,
    };
    let shop = tree.add_child(0, "shop".into(), NodeKind::Dir, stats(0));
    tree.add_child(shop, "main.rs".into(), NodeKind::File, stats(10));
    let target = tree.add_child(shop, "target".into(), NodeKind::Dir, stats(0));
    tree.add_child(target, "app.o".into(), NodeKind::File, stats(500));
    tree.finalize_sizes();
    let seen = Seen {
        tree: Some(&tree),
        processes: &processes,
    };
    let reach = engine
        .reach(
            "Material",
            &engine.place("~/repos/shop"),
            RuleScope::ThisHost,
            seen,
        )
        .unwrap();
    let files = reach.files.unwrap();
    assert_eq!((files.bytes, files.count), (10, 1));
    assert_eq!((files.kept_bytes, files.kept_count), (500, 1));
    assert_eq!(reach.followers, ["Care"]);
    assert_eq!(reach.resources, [Resource::Disk]);
    assert_eq!(reach.only_on.as_deref(), Some("local"));
    assert!(reach.processes.is_empty());
}

#[test]
fn a_mark_made_here_does_not_reach_a_host_with_its_own_rule() {
    let rules = "
home: /home/example
dimensions:
- dimension: Tool
  marks: {Web: ['box:/opt/chromium/chrome']}
";
    let here = engine(rules);
    let processes = chromium_in_a_test_and_on_the_desktop();
    let seen = Seen {
        tree: None,
        processes: &processes,
    };
    let place = here.place("/opt/chromium/chrome");
    for (host, reached) in [("box", 0), ("lab", 4)] {
        let there = here.at(&HostId::ssh(host), "/srv/me").unwrap();
        let reach = there.reach("Tool", &place, RuleScope::EveryHost, seen);
        assert_eq!(reach.unwrap().processes.len(), reached, "{host}");
    }
}
