use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use serde_json::Value;

use super::COMMAND_TIMEOUT;
use super::emulator::Emulator;
use super::screen::Screen;
use super::simulator::Simulator;
use super::turn::Turn;
use crate::machine;

/// The variable with the path of the `agent-device` command.
pub(super) const VARIABLE: &str = "LARAVEL_BROWSER_AGENT_DEVICE";
/// How long the background process keeps a session whose test process was killed.
const SESSION_IDLE_TIMEOUT_MS: &str = "600000";

/// The phone the tests of an app run on.
#[derive(Debug, Clone)]
pub(super) enum Phone {
    Simulator(Simulator),
    Emulator(Emulator),
}

impl Phone {
    pub(super) async fn terminate(&self, bundle: &str) -> Result<(), String> {
        match self {
            Self::Simulator(simulator) => simulator.terminate(bundle).await,
            Self::Emulator(emulator) => emulator.terminate(bundle).await,
        }
    }

    /// `command` for `agent-device`, on this phone.
    fn arguments(&self, command: &[&str]) -> Vec<String> {
        let (platform, by, id) = match self {
            Self::Simulator(simulator) => ("ios", "--udid", &simulator.udid),
            Self::Emulator(emulator) => ("android", "--serial", &emulator.serial),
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

/// End the session on `phone`, after what it's still doing. It succeeds when there's none, as
/// after a long time without using it.
pub(super) async fn end_session(executable: &Path, phone: &Phone) -> Result<(), String> {
    match answer(executable, "close", phone.arguments(&["close"])).await {
        Err(failure) if failure.code == "SESSION_NOT_FOUND" => Ok(()),
        closed => Ok(closed.map(drop)?),
    }
}

/// The turns a test holds while it has the app open.
#[derive(Debug)]
pub(super) struct Turns {
    /// Where the app is noted while it's open, so the next test can stop it if this one can't:
    /// `<UDID> <bundle>` with the API's port on iOS, and [`Emulator::note`] with the emulator on
    /// Android.
    pub(super) noted: Turn,
    pub(super) _other: Turn,
}

/// `agent-device`, which reads the phone's screen and touches it, one command at a time.
///
/// Its first command leaves a process in the background that makes the next ones fast. It ends by
/// itself after five minutes without a session.
#[derive(Debug, Clone)]
pub(super) struct Agent {
    pub(super) executable: PathBuf,
    pub(super) phone: Phone,
    /// The bundle identifier or the package of the app.
    pub(super) bundle: String,
    /// Each operation has a copy, so the phone is let go only when the last one ends.
    pub(super) turns: Arc<Turns>,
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
    pub(super) async fn open(&self, arguments: &[String]) -> Result<(), String> {
        let mut command = vec!["open", &self.bundle, "--relaunch"];
        for argument in arguments {
            command.extend(["--launch-args", argument]);
        }
        self.run(&command).await.map(drop)
    }

    pub(super) async fn screen(&self) -> Result<Screen, Failure> {
        let command = self.phone.arguments(&["snapshot", "--force-full"]);
        let read = answer(&self.executable, "snapshot", command).await?;
        let Phone::Emulator(emulator) = &self.phone else {
            return Ok(Screen::read(&read, None)?);
        };
        let screen = Screen::read(&read, Some(&self.bundle))?;
        // What the app opens, such as a permission dialog, is another program in front of it. But
        // when the app closes, Android shows the launcher, where iOS fails as this does.
        if !screen.has_app && !emulator.is_running(&self.bundle).await? {
            return Err(Failure {
                message: "the app isn't running: it closed or crashed".to_owned(),
                retriable: true,
                ..Failure::default()
            });
        }
        Ok(screen)
    }

    pub(super) async fn close(&self) -> Result<(), String> {
        end_session(&self.executable, &self.phone).await
    }

    /// Run one command and return the `data` of its answer.
    pub(super) async fn run(&self, command: &[&str]) -> Result<Value, String> {
        Ok(answer(&self.executable, command[0], self.phone.arguments(command)).await?)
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
        let mut arguments = self.phone.arguments(command);
        arguments.extend(["--".to_owned(), text.to_owned()]);
        answer(&self.executable, command[0], arguments).await?;
        Ok(())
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

/// Why a command of `agent-device` failed.
#[derive(Debug, Default)]
pub(super) struct Failure {
    /// The driver's own code for it, when it answered.
    code: String,
    pub(super) message: String,
    /// Whether the same command can work a moment later.
    pub(super) retriable: bool,
}

impl From<Failure> for String {
    fn from(failure: Failure) -> Self {
        failure.message
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            message,
            ..Self::default()
        }
    }
}

/// Run `agent-device` and return the `data` of its answer.
async fn answer(executable: &Path, name: &str, arguments: Vec<String>) -> Result<Value, Failure> {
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
    read(&output.stdout).map_err(|failure| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let message = format!("agent-device {name}: {} {}", failure.message, stderr.trim());
        Failure {
            message: message.trim_end().to_owned(),
            ..failure
        }
    })
}

fn read(stdout: &[u8]) -> Result<Value, Failure> {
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
    Err(Failure {
        code: error["code"].as_str().unwrap_or_default().to_owned(),
        message: format!("{cause} {hint}").trim_end().to_owned(),
        retriable: error["retriable"] == true,
    })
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
        let error = read(answer).unwrap_err().message;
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
