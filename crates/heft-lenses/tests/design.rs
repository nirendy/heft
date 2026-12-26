use heft_core::tree::{DiskTree, EntryStats, NodeKind};
use heft_lenses::{Amount, Design, DiskIndex, LensConfig, LensEngine, LensRoute, Level};
use std::sync::Arc;

fn fixture() -> (DiskIndex, Design) {
    let cfg: LensConfig = serde_yaml_ng::from_str(
        r#"
home: /scan
dimensions:
  - dimension: Material
    marks: {Text: [/scan/temp/text]}
  - dimension: A
    marks: {Yes: [/scan/temp/a, /scan/temp/both]}
  - dimension: B
    marks: {Yes: [/scan/temp/b, /scan/temp/both]}
  - dimension: Other
    each: [/scan/*]
  - dimension: Derived
    derive: {from: A, map: {Yes: Also}}
  - dimension: CPU
    policy: {question: process, resources: [cpu]}
"#,
    )
    .unwrap();
    let engine = LensEngine::new(cfg).unwrap();
    let mut tree = DiskTree::new("/scan");
    let mut add = |parent, name: &str, kind, size, count| {
        tree.add_child(
            parent,
            name.into(),
            kind,
            EntryStats {
                logical_size: size * 3,
                allocated_size: size,
                file_count: count,
                mtime: 0,
            },
        )
    };
    let temp = add(0, "temp", NodeKind::Dir, 0, 0);
    add(0, "temporary", NodeKind::File, 999, 1);
    add(temp, "none", NodeKind::SmallFiles, 10, 4);
    add(temp, "a", NodeKind::File, 20, 1);
    add(temp, "b", NodeKind::File, 30, 1);
    add(temp, "both", NodeKind::File, 40, 1);
    add(temp, "text", NodeKind::File, 50, 1);
    add(temp, "zero", NodeKind::File, 0, 1);
    tree.finalize_sizes();
    let route = LensRoute {
        arrange: vec!["A".into(), "B".into()],
        filters: [("Material".into(), None)].into(),
    };
    (
        DiskIndex::new(Arc::new(tree), &engine),
        Design::from_route("/scan/temp".into(), route),
    )
}

#[test]
fn overlap_and_no_match_are_measured_once_within_selection() {
    let (index, d) = fixture();
    let r = index.evaluate(&d).unwrap();
    assert_eq!(
        r.scope,
        Amount {
            bytes: 150,
            items: 8
        }
    );
    assert_eq!(
        r.groups[0].amount,
        Amount {
            bytes: 100,
            items: 7
        }
    );
    assert_eq!(r.levels[0].marked.unwrap().bytes, 60);
    assert_eq!(r.levels[1].marked.unwrap().bytes, 70);
    let c = r.coverage.unwrap();
    assert_eq!(c.single.bytes, 50);
    assert_eq!(c.single_ids.len(), 2);
    assert_eq!(c.single.bytes + c.overlap.bytes + c.unmatched.bytes, 100);
    assert_eq!(
        c.matched,
        Amount {
            bytes: 90,
            items: 3
        }
    );
    assert_eq!(
        c.unmatched,
        Amount {
            bytes: 10,
            items: 4
        }
    );
    assert_eq!(
        c.overlap,
        Amount {
            bytes: 40,
            items: 1
        }
    );
    assert_eq!(index.item(c.overlap_ids[0]).path, "/scan/temp/both");
    assert_eq!(index.item(c.unmatched_ids[0]).marks["Other"], "temp");
    for group in &r.groups {
        let ids = &r.members[group.members.clone()];
        assert_eq!(
            group.amount.bytes,
            ids.iter().map(|&i| index.item(i).bytes).sum::<u64>()
        );
        if !group.children.is_empty() {
            let children = &r.groups[group.children.clone()];
            assert_eq!(
                group.amount.bytes,
                children.iter().map(|g| g.amount.bytes).sum::<u64>()
            );
            assert_eq!(
                group.amount.items,
                children.iter().map(|g| g.amount.items).sum::<u64>()
            );
        }
    }
}

#[test]
fn order_changes_splits_but_preserves_membership() {
    let (index, mut d) = fixture();
    d.levels.insert(1, Level::Lens("Derived".into()));
    d.levels.push(Level::Location);
    let r = index.evaluate(&d).unwrap();
    assert_eq!(r.levels[1].split, 0);
    assert_eq!(r.levels[1].parents, 2);
    d.levels.rotate_right(1);
    let again = index.evaluate(&d).unwrap();
    assert_eq!(again.levels[0].groups, 4);
    assert_eq!(again.levels[1].split, 0);
    assert_eq!(again.groups[0].amount, r.groups[0].amount);
    assert_eq!(again.coverage.unwrap().overlap.bytes, 60);
    assert!(index.choices["Derived"].contains("Also"));
}

#[test]
fn location_only_empty_sets_and_missing_lenses() {
    let (index, mut d) = fixture();
    d.levels = vec![Level::Location; 15];
    let r = index.evaluate(&d).unwrap();
    assert!(r.coverage.is_none());
    assert_eq!(r.levels[0].groups, 4);
    assert_eq!(r.levels[14].split, 0);
    d.levels.clear();
    d.filters.insert("Material".into(), Some("Text".into()));
    assert_eq!(index.evaluate(&d).unwrap().groups[0].amount.bytes, 50);
    d.filters.insert("A".into(), Some("Yes".into()));
    d.levels.push(Level::Lens("B".into()));
    let empty = index.evaluate(&d).unwrap();
    assert_eq!(empty.groups[0].amount, Amount::default());
    assert_eq!(empty.levels[0].parents, 0);
    d.filters.insert("CPU".into(), None);
    assert!(index.evaluate(&d).is_err());
    d.filters.clear();
    d.scope = "/scan/gone".into();
    assert!(index.evaluate(&d).is_err());
}

#[test]
fn hundreds_of_small_groups_retain_item_and_parent_links() {
    let mut tree = DiskTree::new("/many");
    for i in 1..=520 {
        tree.add_child(
            0,
            i.to_string(),
            NodeKind::File,
            EntryStats {
                logical_size: i,
                allocated_size: i,
                file_count: 1,
                mtime: 0,
            },
        );
    }
    tree.finalize_sizes();
    let engine = LensEngine::new(heft_lenses::starter_config("/many")).unwrap();
    let index = DiskIndex::new(Arc::new(tree), &engine);
    let mut design = Design::from_route("/many".into(), LensRoute::default());
    design.levels = vec![Level::Location, Level::Lens("Material".into())];
    let report = index.evaluate(&design).unwrap();
    assert_eq!(report.levels[0].groups, 520);
    for id in report.groups[0].children.clone() {
        let parent = &report.groups[id];
        let child = &report.groups[parent.children.start];
        assert_eq!(child.parent, id);
        assert_eq!(child.members, parent.members);
        assert_eq!(child.amount, parent.amount);
    }
}

#[test]
fn siblings_choose_different_lenses_and_stop_without_counting_unasked_marks() {
    let (index, _) = fixture();
    let yaml = r#"
scope: /scan/temp
filters: {Material: null}
levels: [Location, !Lens Derived]
branches:
  - under: [{by: Location, value: both}]
    levels: [!Lens A, !Lens B]
  - under: [{by: Location, value: b}]
    levels: [!Lens B]
  - under: [{by: Location, value: a}]
    levels: []
"#;
    let design: Design = serde_yaml_ng::from_str(yaml).unwrap();
    let saved = serde_yaml_ng::to_string(&design).unwrap();
    let reopened: Design = serde_yaml_ng::from_str(&saved).unwrap();
    assert_eq!(design, reopened);
    let report = index.evaluate(&reopened).unwrap();
    assert_eq!(report.active_branches.len(), 3);
    let coverage = report.coverage.as_ref().unwrap();
    assert_eq!(coverage.single.bytes, 30);
    assert_eq!(coverage.overlap.bytes, 40);
    assert_eq!(coverage.unmatched.bytes, 10);
    assert_eq!(coverage.untested.bytes, 20);
    assert_eq!(coverage.matched.bytes, 70);
    assert_eq!(index.item(coverage.untested_ids[0]).path, "/scan/temp/a");
    assert_eq!(report.item_path(coverage.overlap_ids[0]).len(), 3);
    let group = |key| {
        report.groups[report.groups[0].children.clone()]
            .iter()
            .find(|g| g.key.as_deref() == Some(key))
            .unwrap()
    };
    assert_eq!(group("both").next, Some(Level::Lens("A".into())));
    assert_eq!(group("none").next, Some(Level::Lens("Derived".into())));
    assert!(group("a").children.is_empty());
    assert_eq!(report.groups[group("none").children.start].offset, 90);
    for g in &report.groups {
        if !g.children.is_empty() {
            let children = &report.groups[g.children.clone()];
            assert_eq!(children[0].offset, g.offset);
            assert_eq!(
                children.iter().map(|c| c.amount.bytes).sum::<u64>(),
                g.amount.bytes
            );
            assert_eq!(
                children.iter().map(|c| c.amount.items).sum::<u64>(),
                g.amount.items
            );
        }
    }
}

#[test]
fn nested_overrides_follow_full_typed_paths_even_when_unmarked_or_reordered() {
    let (index, mut design) = fixture();
    let report = index.evaluate(&design).unwrap();
    let absent = report.groups[0]
        .children
        .clone()
        .find(|&i| report.groups[i].key.is_none())
        .unwrap();
    let yes = report.groups[0].children.start;
    let under = report.path(report.groups[absent].children.start);
    let same_key = report.path(report.groups[yes].children.start);
    assert_eq!(under[1], same_key[1]);
    assert_ne!(under[0], same_key[0]);
    design.set_branch(under.clone(), Some(vec![Level::Location]));
    assert_eq!(design.continuation(&under), [Level::Location]);
    assert!(design.continuation(&same_key).is_empty());
    let nested = index.evaluate(&design).unwrap();
    let child = &nested.groups[nested.groups[absent].children.start];
    assert_eq!(
        nested.groups[child.children.start].key.as_deref(),
        Some("b")
    );
    assert_eq!(nested.active_branches.len(), 1);
    design.levels.reverse();
    let reversed = index.evaluate(&design).unwrap();
    assert!(reversed.active_branches.is_empty());
    assert_eq!(reversed.groups[0].amount, report.groups[0].amount);
    design.levels.reverse();
    assert_eq!(index.evaluate(&design).unwrap().active_branches.len(), 1);
    design.set_branch(under, None);
    assert_eq!(index.evaluate(&design).unwrap().levels.len(), 2);
}

#[test]
fn invalid_or_repeated_lenses_are_rejected_even_for_empty_and_inactive_branches() {
    let (index, mut design) = fixture();
    let path = index.evaluate(&design).unwrap().path(1);
    design.filters.insert("A".into(), Some("missing".into()));
    design.set_branch(path.clone(), Some(vec![Level::Lens("A".into())]));
    assert!(index.evaluate(&design).is_err());
    design.set_branch(path.clone(), Some(vec![Level::Lens("CPU".into())]));
    assert!(index.evaluate(&design).is_err());
    design.set_branch(path, Some(vec![]));
    assert_eq!(index.evaluate(&design).unwrap().levels.len(), 2);
    design.branches.push(design.branches[0].clone());
    assert!(index.evaluate(&design).is_err());
    design.branches.clear();
    design.levels.push(Level::Lens("missing".into()));
    assert!(index.evaluate(&design).is_err());
}
