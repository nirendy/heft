mod archive;
pub use actions::execute;
pub use archive::{archive_file, private_bytes};
pub use disk::{ScanOptions, ScanProgress, scan_disk, scan_disk_streaming};
pub use dupes::find_duplicates;
pub use resources::LocalTelemetryCollector;
pub use snapshots::SnapshotStore;

mod actions;
mod disk;
mod dupes;
mod resources;
mod snapshots;
