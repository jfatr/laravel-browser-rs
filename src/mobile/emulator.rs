use std::path::{Path, PathBuf};
use std::process::Stdio;

use super::simulator::run;

/// Android's code for the key that deletes backwards.
const DELETE_KEY: &str = "67";

/// A running Android emulator on this machine.
#[derive(Debug, Clone)]
pub(super) struct Emulator {
    pub(super) serial: String,
    /// The port of the emulator's own `localhost` that leads to the test.
    pub(super) api_port: u16,
}

impl Emulator {
    /// Make the API's port of the emulator's own `localhost` lead to `port` of this machine.
    pub(super) async fn reach(&self, port: u16) -> Result<(), String> {
        let (theirs, ours) = (self.remote(), format!("tcp:{port}"));
        self.adb(&["reverse", &theirs, &ours]).await.map(drop)
    }

    /// Leave the app as on a new phone: without data, keys or permissions.
    pub(super) async fn clear(&self, package: &str) -> Result<(), String> {
        self.adb(&["shell", "pm", "clear", package]).await.map(drop)
    }

    /// Press the key that deletes backwards this many times.
    pub(super) async fn delete(&self, times: usize) -> Result<(), String> {
        let mut command = vec!["shell", "input", "keyevent"];
        command.extend(std::iter::repeat_n(DELETE_KEY, times));
        self.adb(&command).await.map(drop)
    }

    /// Stop the app now and let go of its port, from `Drop` too.
    pub(super) fn terminate(&self, package: &str) {
        let remote = self.remote();
        for command in [
            ["shell", "am", "force-stop", package].as_slice(),
            &["reverse", "--remove", &remote],
        ] {
            let _ = std::process::Command::new(adb())
                .args(["-s", &self.serial])
                .args(command)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }

    fn remote(&self) -> String {
        format!("tcp:{}", self.api_port)
    }

    async fn adb(&self, arguments: &[&str]) -> Result<(), String> {
        let adb = adb();
        let command = [&["-s", self.serial.as_str()], arguments].concat();
        run(&adb.to_string_lossy(), &command).await.map(drop)
    }
}

/// The `adb` of the Android SDK, or the one on the `PATH`.
fn adb() -> PathBuf {
    ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|sdk| Path::new(&sdk).join("platform-tools/adb"))
        .find(|adb| adb.is_file())
        .unwrap_or_else(|| "adb".into())
}
