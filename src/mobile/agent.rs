use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;

use super::emulator::Emulator;
use super::screen::Screen;
use super::simulator::Simulator;
use crate::machine;

/// The variable with the path of the `agent-device` command.
pub(super) const VARIABLE: &str = "LARAVEL_BROWSER_AGENT_DEVICE";
/// The first command on a Mac builds the program Apple requires to touch the screen.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(300);
/// How long the background process keeps a session whose test process was killed.
const SESSION_IDLE_TIMEOUT_MS: &str = "600000";

/// The phone the tests of an app run on.
#[derive(Debug, Clone)]
pub(super) enum Phone {
    Simulator(Simulator),
    Emulator(Emulator),
}

/// `agent-device`, which reads the phone's screen and touches it, one command at a time.
///
/// Its first command leaves a process in the background that makes the next ones fast. It ends by
/// itself after five minutes without a session.
#[derive(Debug, Clone)]
pub(super) struct Agent {
    pub(super) executable: PathBuf,
    pub(super) phone: Phone,
}

impl Agent {
    /// Start the Android emulator with this name if it isn't running, without a window, and wait
    /// until it's ready. Returns its serial number.
    pub(super) async fn boot(executable: &Path, emulator: &str) -> Result<String, String> {
        let command = [
            "boot",
            "--headless",
            "--platform",
            "android",
            "--device",
            emulator,
        ];
        let mut arguments: Vec<String> = command.map(str::to_owned).into();
        arguments.extend(shared_arguments());
        let started = answer(executable, "boot", arguments).await?;
        started["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("agent-device started `{emulator}` without telling its serial"))
    }

    /// Install the Android app at `path`, over the one that's there, and return its package.
    pub(super) async fn install(&self, path: &Path) -> Result<String, String> {
        let path = path.to_string_lossy();
        let installed = match self.run(&["install", &path]).await {
            // A build signed with another key, such as one from another computer, is in the way.
            Err(ref error) if let Some(package) = other_signature(error) => {
                self.run(&["reinstall", package, &path]).await?
            }
            installed => installed?,
        };
        installed["package"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "agent-device installed the app without telling its package".to_owned())
    }

    /// Launch the app, stopping it first when it's running.
    pub(super) async fn open(&self, bundle: &str, arguments: &[String]) -> Result<(), String> {
        let mut command = vec!["open", bundle, "--relaunch"];
        for argument in arguments {
            command.extend(["--launch-args", argument]);
        }
        self.run(&command).await.map(drop)
    }

    pub(super) async fn screen(&self) -> Result<Screen, String> {
        Screen::read(&self.run(&["snapshot", "--force-full"]).await?)
    }

    /// End the session now, from `Drop` too.
    pub(super) fn close(&self) {
        let _ = std::process::Command::new(&self.executable)
            .args(self.arguments(&["close"]))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    /// Run one command and return the `data` of its answer.
    pub(super) async fn run(&self, command: &[&str]) -> Result<Value, String> {
        answer(&self.executable, command[0], self.arguments(command)).await
    }

    /// Type `text` where the cursor is, with `\u{8}` for the key that deletes backwards.
    pub(super) async fn type_text(&self, text: &str) -> Result<(), String> {
        let Phone::Emulator(emulator) = &self.phone else {
            return self.input(&["type"], text).await;
        };
        // Android would write that character instead of deleting.
        for (deleted, typed) in keystrokes(text) {
            if deleted > 0 {
                emulator.delete(deleted).await?;
            }
            if !typed.is_empty() {
                self.input(&["type"], typed).await?;
            }
        }
        Ok(())
    }

    /// Run a command that ends with `text`, which can start with a hyphen.
    pub(super) async fn input(&self, command: &[&str], text: &str) -> Result<(), String> {
        let mut arguments = self.arguments(command);
        arguments.extend(["--".to_owned(), text.to_owned()]);
        answer(&self.executable, command[0], arguments)
            .await
            .map(drop)
    }

    fn arguments(&self, command: &[&str]) -> Vec<String> {
        let (platform, by, id) = match &self.phone {
            Phone::Simulator(simulator) => ("ios", "--udid", &simulator.udid),
            Phone::Emulator(emulator) => ("android", "--serial", &emulator.serial),
        };
        let session = format!("laravel-browser-{id}");
        command
            .iter()
            .copied()
            .chain(["--platform", platform, by, id, "--session", &session])
            .map(str::to_owned)
            .chain(shared_arguments())
            .collect()
    }
}

/// The installed package that Android won't replace, as its signature is another.
fn other_signature(error: &str) -> Option<&str> {
    let (_, rest) = error.split_once("Existing package ")?;
    Some(rest.split_once(" signatures do not match")?.0)
}

/// How many times to delete backwards and what to type then, again and again.
fn keystrokes(mut text: &str) -> Vec<(usize, &str)> {
    let mut strokes = Vec::new();
    while !text.is_empty() {
        let rest = text.trim_start_matches('\u{8}');
        let typed = rest.split('\u{8}').next().unwrap_or_default();
        strokes.push((text.len() - rest.len(), typed));
        text = &rest[typed.len()..];
    }
    strokes
}

fn shared_arguments() -> [String; 3] {
    let state = machine::port_file("laravel-browser-agent-device");
    [
        "--state-dir".to_owned(),
        state.to_string_lossy().into_owned(),
        "--json".to_owned(),
    ]
}

/// Run `agent-device` and return the `data` of its answer.
async fn answer(executable: &Path, name: &str, arguments: Vec<String>) -> Result<Value, String> {
    let running = tokio::process::Command::new(executable)
        .args(arguments)
        .env(
            "AGENT_DEVICE_SESSION_IDLE_TIMEOUT_MS",
            SESSION_IDLE_TIMEOUT_MS,
        )
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(COMMAND_TIMEOUT, running)
        .await
        .map_err(|_| format!("agent-device {name} didn't end within {COMMAND_TIMEOUT:?}"))?
        .map_err(|error| {
            format!(
                "couldn't run `{}`: {error}; install it with `npm install -g agent-device`, or set {VARIABLE} to its path",
                executable.display()
            )
        })?;
    read(&output.stdout).map_err(|error| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        format!("agent-device {name}: {error} {}", stderr.trim())
            .trim_end()
            .to_owned()
    })
}

fn read(stdout: &[u8]) -> Result<Value, String> {
    let mut answer: Value =
        serde_json::from_slice(stdout).map_err(|_| "it didn't answer with JSON".to_owned())?;
    if answer["success"] == true {
        return Ok(answer["data"].take());
    }
    let error = &answer["error"];
    // What the program it ran said last tells more than the message, which is its first line.
    let cause = error["details"]["stderr"]
        .as_str()
        .and_then(|output| output.lines().rfind(|line| !line.trim().is_empty()))
        .or_else(|| error["message"].as_str())
        .unwrap_or("it failed without a message");
    let hint = error["hint"].as_str().unwrap_or_default();
    Err(format!("{cause} {hint}").trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::{keystrokes, other_signature, read};

    #[test]
    fn a_failed_install_tells_why_and_what_is_in_the_way() {
        let answer = br#"{"success": false, "error": {
            "message": "All files should be loaded.",
            "hint": "Uninstall it first.",
            "details": {"stderr": "All files should be loaded.\nadb: failed: Existing package com.shop signatures do not match newer version\n"}
        }}"#;
        let error = read(answer).unwrap_err();
        assert!(error.starts_with("adb: failed") && error.ends_with("Uninstall it first."));
        assert_eq!(other_signature(&error), Some("com.shop"));
        assert_eq!(other_signature("adb: no space left"), None);
    }

    #[test]
    fn deletions_are_told_apart_from_the_text() {
        assert_eq!(keystrokes("12,50"), [(0, "12,50")]);
        assert_eq!(keystrokes("\u{8}\u{8}1250"), [(2, "1250")]);
        assert_eq!(keystrokes("ñ\u{8}n\u{8}"), [(0, "ñ"), (1, "n"), (1, "")]);
        assert!(keystrokes("").is_empty());
    }
}
