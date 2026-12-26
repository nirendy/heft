use anyhow::{Context, Result, ensure};
use heft_config::destinations::{Adapter, Destination};
use heft_core::tree::FileIdentity;
use std::{
    fs::{self, File},
    io::{Read, Seek},
    path::Path,
    process::{Command, Stdio},
};

pub fn copy(destination: &Destination, path: &Path, expected: FileIdentity) -> Result<String> {
    destination.validate()?;
    match destination.adapter {
        Adapter::Volume => {
            let dir = Path::new(&destination.location);
            ensure!(
                dir.canonicalize()? == dir,
                "Use the real mounted directory, not a link"
            );
            Ok(heft_scanner::archive_file(path, dir, expected)?
                .display()
                .to_string())
        }
        Adapter::Rclone => remote_copy(&destination.location, path, expected),
    }
}

fn remote_copy(folder: &str, path: &Path, expected: FileIdentity) -> Result<String> {
    ensure!(path.canonicalize()? == path, "Use the original file path");
    let mut opts = File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut source = opts.read(true).open(path)?;
    let check = |file: &File| -> Result<()> {
        ensure!(
            file.metadata()?.is_file()
                && FileIdentity::observe(&file.metadata()?) == Some(expected)
                && FileIdentity::observe(&fs::symlink_metadata(path)?) == Some(expected),
            "Source changed; review again"
        );
        Ok(())
    };
    check(&source)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .context("Missing filename")?;
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let target = format!("{folder}/{stamp}-{}/{safe}", std::process::id());
    let status = Command::new("rclone")
        .args(["rcat", "--immutable", "--size"])
        .arg(source.metadata()?.len().to_string())
        .arg(&target)
        .stdin(source.try_clone()?)
        .status()
        .context("Install rclone and configure the named remote")?;
    ensure!(status.success(), "Upload failed: {target}");
    source.rewind()?;
    let mut child = Command::new("rclone")
        .args(["cat", &target])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let result = verify(
        &mut source,
        child.stdout.take().context("Missing download stream")?,
    );
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result.with_context(|| format!("Unverified object: {target}"))?;
    ensure!(status.success(), "Download failed: {target}");
    check(&source)?;
    Ok(target)
}

fn verify(mut source: impl Read, mut remote: impl Read) -> Result<()> {
    let mut left = vec![0; 128 * 1024];
    let mut right = vec![0; left.len()];
    loop {
        let n = source.read(&mut left)?;
        if n == 0 {
            break;
        }
        remote.read_exact(&mut right[..n])?;
        ensure!(left[..n] == right[..n], "Content mismatch");
    }
    ensure!(remote.read(&mut right)? == 0, "Unexpected trailing data");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn complete_readback_required() {
        assert!(verify(&b"abc"[..], &b"abc"[..]).is_ok());
        for bad in ["ab", "abd", "abcd"] {
            assert!(verify(&b"abc"[..], bad.as_bytes()).is_err());
        }
    }
}
