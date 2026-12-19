use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use heft_core::tree::{DiskTree, EntryStats, NodeKind};
use heft_lenses::{LensEngine, LensRoute, starter_config};
use std::hint::black_box;
use std::time::Duration;

const HOME: &str = "/Users/example";
const FILE_BYTES: u64 = 4096;

fn disk(criterion: &mut Criterion) {
    let engine = LensEngine::new(starter_config(HOME)).unwrap();
    let route = LensRoute {
        arrange: vec!["Care".into(), "Project".into()],
        filters: Default::default(),
    };
    let mut group = criterion.benchmark_group("disk");
    group
        .sample_size(20)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(3));
    for projects in [8, 80] {
        let (tree, files) = workspace(projects);
        let project = || engine.project_disk(black_box(&tree), &route, 12);
        let audit = || engine.audit_disk(black_box(&tree));
        let view = project();
        assert_eq!(view.nodes[view.root].size, files * FILE_BYTES);
        assert_eq!(audit().total_bytes, files * FILE_BYTES);
        group.throughput(Throughput::Elements(files));
        group.bench_function(BenchmarkId::new("project", files), |b| b.iter(project));
        group.bench_function(BenchmarkId::new("audit", files), |b| b.iter(audit));
    }
    group.finish();
}

fn workspace(projects: usize) -> (DiskTree, u64) {
    let mut tree = DiskTree::new(format!("{HOME}/repos"));
    let mut files = 0;
    for index in 0..projects {
        let project = tree.add_child(
            tree.root,
            format!("project-{index}"),
            NodeKind::Dir,
            stats(0),
        );
        for directory in ["src", "target", "node_modules", "assets"] {
            let parent = tree.add_child(project, directory.into(), NodeKind::Dir, stats(0));
            for file in 0..32 {
                tree.add_child(
                    parent,
                    format!("entry-{file}"),
                    NodeKind::File,
                    stats(FILE_BYTES),
                );
                files += 1;
            }
        }
    }
    tree.finalize_sizes();
    (tree, files)
}

fn stats(bytes: u64) -> EntryStats {
    EntryStats {
        logical_size: bytes,
        allocated_size: bytes,
        file_count: u64::from(bytes != 0),
        mtime: 0,
    }
}

criterion_group!(benches, disk);
criterion_main!(benches);
