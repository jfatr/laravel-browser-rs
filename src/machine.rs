use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

const INHERITED_VARIABLES: [&str; 6] = ["PATH", "HOME", "TMPDIR", "TMP", "TEMP", "LANG"];

/// A command that keeps running when this process ends, with only the variables any program
/// needs. Without the others, a CI runner that stops what a job left running doesn't find it.
pub(crate) fn detached(executable: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(executable);
    command.env_clear().envs(
        INHERITED_VARIABLES
            .iter()
            .filter_map(|name| Some((*name, std::env::var(name).ok()?))),
    );
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    command
}

/// Collect `child` when it ends. Until then an ended process still looks alive.
pub(crate) fn reap(mut child: Child) {
    std::thread::spawn(move || child.wait());
}

/// Whether there is a process with this pid.
#[cfg(unix)]
pub(crate) fn is_alive(pid: &str) -> bool {
    pid.parse::<u32>().is_ok()
        && Command::new("kill")
            .args(["-0", pid])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
}

/// Whether there is a process with this pid.
#[cfg(not(unix))]
pub(crate) fn is_alive(pid: &str) -> bool {
    pid.parse::<u32>().is_ok()
        && Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .stderr(Stdio::null())
            .output()
            .is_ok_and(|output| {
                String::from_utf8_lossy(&output.stdout)
                    .split_whitespace()
                    .any(|word| word == pid)
            })
}

/// Where files that coordinate a port live. Every process using a port must run as the same user
/// with the same temporary directory.
pub(crate) fn port_file(name: &str) -> PathBuf {
    std::env::temp_dir().join(name)
}

/// Open a coordination file, creating it when missing; it is never removed.
pub(crate) fn open_shared(name: &str) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(port_file(name))
}
