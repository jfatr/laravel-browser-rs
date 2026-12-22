use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::PathBuf;
use std::process::{Child, Command};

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
