use anyhow::{Context, Result, ensure};
use heft_core::tree::FileIdentity;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek},
    path::{Path, PathBuf},
};

#[cfg(target_os = "macos")]
pub fn private_bytes(path: &Path, expected: FileIdentity) -> Option<u64> {
    use std::os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawFd,
    };
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || FileIdentity::observe(&meta) != Some(expected) {
        return None;
    }
    if meta.nlink() > 1 {
        return Some(0);
    }
    let mut attrs = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: 0,
        volattr: 0,
        dirattr: 0,
        fileattr: 0,
        forkattr: libc::ATTR_CMNEXT_PRIVATESIZE,
    };
    let mut buffer = [0u8; 12];
    let rc = unsafe {
        libc::fgetattrlist(
            file.as_raw_fd(),
            std::ptr::addr_of_mut!(attrs).cast(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            libc::FSOPT_ATTR_CMN_EXTENDED,
        )
    };
    if rc != 0 || buffer[..4] != 12u32.to_ne_bytes() {
        return None;
    }
    Some(u64::from_ne_bytes(buffer[4..].try_into().ok()?))
}
#[cfg(not(target_os = "macos"))]
pub fn private_bytes(_: &Path, _: FileIdentity) -> Option<u64> {
    None
}

pub fn archive_file(path: &Path, dir: &Path, expected: FileIdentity) -> Result<PathBuf> {
    let source = fs::symlink_metadata(path)?;
    ensure!(
        source.is_file()
            && path.canonicalize()? == path
            && FileIdentity::observe(&source) == Some(expected),
        "Source changed; review again"
    );
    let dir = dir.canonicalize()?;
    ensure!(dir.is_dir(), "Expected an existing destination directory");
    ensure!(
        FileIdentity::observe(&dir.metadata()?).is_some_and(|target| !expected.same_device(target)),
        "Choose another volume"
    );
    let target = dir.join(path.file_name().context("Missing filename")?);
    copy_verified(path, &target, expected)?;
    Ok(target)
}

fn copy_verified(path: &Path, target: &Path, expected: FileIdentity) -> Result<()> {
    let mut source = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        source.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut input = source.read(true).open(path)?;
    let unchanged = |file: &File| -> Result<()> {
        ensure!(
            FileIdentity::observe(&file.metadata()?) == Some(expected)
                && FileIdentity::observe(&fs::symlink_metadata(path)?) == Some(expected),
            "Source changed; review again"
        );
        Ok(())
    };
    unchanged(&input)?;
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut output = options
        .read(true)
        .write(true)
        .create_new(true)
        .open(target)?;
    io::copy(&mut input, &mut output)?;
    output.sync_all()?;
    output.rewind()?;
    input.rewind()?;
    let mut check = output;
    let mut left = vec![0; 128 * 1024];
    let mut right = vec![0; left.len()];
    loop {
        let n = input.read(&mut left)?;
        if n == 0 {
            break;
        }
        check.read_exact(&mut right[..n])?;
        ensure!(left[..n] == right[..n], "Archive content mismatch");
    }
    ensure!(
        check.read(&mut right)? == 0,
        "Unexpected trailing archive data"
    );
    let saved = FileIdentity::observe(&check.metadata()?).context("No archive identity")?;
    ensure!(
        Some(saved) == FileIdentity::observe(&fs::symlink_metadata(target)?),
        "Archive replaced during verification"
    );
    unchanged(&input)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(unix)]
    fn verified_copy_keeps_source_and_refuses_changes_collisions_and_local_volumes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let path = dir.join("item");
        let out = dir.join("copy");
        fs::write(&path, vec![5; 150000]).unwrap();
        let id = FileIdentity::observe(&path.metadata().unwrap()).unwrap();
        fs::create_dir(dir.join("dest")).unwrap();
        assert!(archive_file(&path, &dir.join("dest"), id).is_err());
        copy_verified(&path, &out, id).unwrap();
        assert_eq!(fs::read(&path).unwrap(), fs::read(&out).unwrap());
        assert!(copy_verified(&path, &out, id).is_err());
        fs::rename(&path, dir.join("old")).unwrap();
        fs::write(&path, vec![4; 150000]).unwrap();
        assert!(copy_verified(&path, &dir.join("other"), id).is_err());
    }
}
