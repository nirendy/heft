use anyhow::{Context, Result, bail, ensure};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::time::Duration;

pub(super) enum Exit {
    Success,
    MissingAgent,
}

pub(super) fn run(
    mut command: Command,
    input: &[u8],
    cancel: &AtomicBool,
    line_limit: u64,
    mut on_line: impl FnMut(&[u8]) -> Result<()>,
) -> Result<Exit> {
    check_cancel(cancel)?;
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().context("ssh stdout")?;
    let stderr = child.stderr.take().context("ssh stderr")?;
    std::thread::scope(|scope| {
        let diagnostics = scope.spawn(move || read_diagnostics(stderr));
        let (tx, rx) = sync_channel(1);
        scope.spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match read_line(&mut reader, line_limit) {
                    Ok(None) => break,
                    Ok(Some(line)) => {
                        if tx.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Err(error) => {
                        let _ = tx.send(Err(error));
                        break;
                    }
                }
            }
        });
        let result = (|| {
            let mut stdin = child.stdin.take().context("ssh stdin")?;
            stdin.write_all(input)?;
            stdin.write_all(b"\n")?;
            drop(stdin);
            loop {
                check_cancel(cancel)?;
                match rx.recv_timeout(TICK) {
                    Ok(line) => on_line(&line?)?,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            wait(&mut child, cancel)
        })();
        drop(rx);
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let status = result?;
        check_cancel(cancel)?;
        if status.success() {
            return Ok(Exit::Success);
        }
        if status.code() == Some(127) {
            return Ok(Exit::MissingAgent);
        }
        let text = diagnostics.join().unwrap_or_default();
        bail!("ssh ({status}): {}", String::from_utf8_lossy(&text).trim())
    })
}

const TICK: Duration = Duration::from_millis(75);

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::Relaxed),
        io::Error::from(io::ErrorKind::Interrupted)
    );
    Ok(())
}

fn wait(child: &mut Child, cancel: &AtomicBool) -> Result<std::process::ExitStatus> {
    loop {
        check_cancel(cancel)?;
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        std::thread::sleep(TICK);
    }
}

fn read_line(reader: &mut impl BufRead, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    if reader.take(limit).read_until(b'\n', &mut line)? == 0 {
        return Ok(None);
    }
    if line.pop() != Some(b'\n') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(line))
}

fn read_diagnostics(mut stderr: impl Read) -> Vec<u8> {
    let mut bytes = Vec::new();
    let _ = stderr.by_ref().take(8192).read_to_end(&mut bytes);
    let _ = io::copy(&mut stderr, &mut io::sink());
    bytes
}
