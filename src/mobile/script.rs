//! Programs that stand for `agent-device` and `adb` in the unit tests.

use std::path::PathBuf;
use std::process::Command;

/// A shell script that notes how it's called.
pub(super) struct Script {
    directory: tempfile::TempDir,
}

impl Script {
    pub(super) fn new(body: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let script = Self { directory };
        // Written by another process: a program open for writing here can't be run while another
        // test starts one.
        let written = Command::new("sh")
            .args(["-c", r#"printf '%s' "$1" > "$0" && chmod +x "$0""#])
            .arg(script.path())
            .arg(format!(
                "#!/bin/sh\n[ \"$1\" = --warm ] && exit\necho \"$*\" >> '{}'\n{body}\n",
                script.log().display()
            ))
            .status()
            .unwrap();
        assert!(written.success());
        // The first run of a new program takes long on a Mac, which checks it.
        let warm = Command::new(script.path()).arg("--warm").status();
        assert!(warm.unwrap().success());
        script
    }

    pub(super) fn path(&self) -> PathBuf {
        self.directory.path().join("program")
    }

    fn log(&self) -> PathBuf {
        self.directory.path().join("calls")
    }

    pub(super) fn calls(&self) -> Vec<String> {
        let calls = std::fs::read_to_string(self.log()).unwrap_or_default();
        calls.lines().map(str::to_owned).collect()
    }
}
