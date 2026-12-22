//! Stops a frontend that no test process uses any more.
//!
//! The frontend outlives the process that started it, so later test binaries and runs reuse it,
//! and no process of a run can tell that it is the last one. Each process using the frontend
//! writes to a file every second, and a small shell process beside the frontend stops it once
//! nobody has written for the idle timeout.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::machine;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// In CI no later run reuses the frontend: this only covers the gap between two test binaries.
const CI_TIMEOUT: Duration = Duration::from_secs(30);
const BEAT_INTERVAL: Duration = Duration::from_secs(1);

/// `$1` is the frontend's process group, `$2` the file its users write to and `$3` the idle
/// timeout in seconds. It compares contents, not times, so the clock or a laptop that slept
/// doesn't matter, and ends by itself when the frontend does. `kill` takes no `--` before the
/// group: dash, the `sh` of Debian and Ubuntu, reads it as a process.
#[cfg(unix)]
const WATCHER: &str = r#"
left=$3 last=
while kill -0 "-$1" 2>/dev/null; do
    now=
    read -r now 2>/dev/null < "$2"
    if [ "$now" != "$last" ]; then
        last=$now left=$3
    elif [ "$left" -le 0 ]; then
        kill -TERM "-$1" 2>/dev/null
        for _ in 1 2 3 4 5; do
            sleep 1
            kill -0 "-$1" 2>/dev/null || exit
        done
        kill -KILL "-$1" 2>/dev/null
        exit
    fi
    left=$((left - 1))
    sleep 1
done
"#;

pub(crate) fn default_timeout() -> Duration {
    if std::env::var_os("CI").is_some_and(|value| !value.is_empty() && value != "false") {
        CI_TIMEOUT
    } else {
        DEFAULT_TIMEOUT
    }
}

/// Says that this process uses the frontend on `port`, until it is dropped or the process ends.
#[derive(Debug)]
pub(crate) struct InUse(tokio::task::JoinHandle<()>);

impl InUse {
    /// The first beat is written before this returns, so a watcher about to stop the frontend
    /// waits again.
    pub(crate) fn start(port: u16) -> Self {
        let file = beat_file(port);
        beat(&file);
        Self(tokio::spawn(async move {
            loop {
                tokio::time::sleep(BEAT_INTERVAL).await;
                beat(&file);
            }
        }))
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn beat(file: &PathBuf) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    // A beat that can't be written only makes the frontend stop early, and the next run start it.
    let _ = std::fs::write(file, format!("{} {now}\n", std::process::id()));
}

fn beat_file(port: u16) -> PathBuf {
    machine::port_file(&format!("laravel-browser-frontend-{port}.used"))
}

/// Stop the frontend leading process group `group` once nobody has used `port` for `timeout`.
#[cfg(unix)]
pub(crate) fn watch(group: u32, port: u16, timeout: Duration) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};

    let seconds = timeout.as_secs() + u64::from(timeout.subsec_nanos() > 0);
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", WATCHER, "laravel-browser-frontend"])
        .arg(group.to_string())
        .arg(beat_file(port))
        .arg(seconds.to_string())
        // Without the environment, a CI runner that stops what a job left running can't stop
        // the watcher and leave the frontend, which doesn't have that environment either.
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    command.spawn().map(drop)
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
pub(crate) fn watch(_group: u32, _port: u16, _timeout: Duration) -> std::io::Result<()> {
    Ok(())
}
