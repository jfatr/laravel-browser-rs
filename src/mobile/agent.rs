use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;

use super::screen::Screen;
use crate::machine;

/// The variable with the path of the `agent-device` command.
pub(super) const VARIABLE: &str = "LARAVEL_BROWSER_AGENT_DEVICE";
/// The first command on a Mac builds the program Apple requires to touch the screen.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(300);
/// How long the background process keeps a session whose test process was killed.
const SESSION_IDLE_TIMEOUT_MS: &str = "600000";

/// `agent-device`, which reads the simulator's screen and touches it, one command at a time.
///
/// Its first command leaves a process in the background that makes the next ones fast. It ends by
/// itself after five minutes without a session.
#[derive(Debug, Clone)]
pub(super) struct Agent {
    pub(super) executable: PathBuf,
    pub(super) udid: String,
}

impl Agent {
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
        self.answer(command, self.arguments(command)).await
    }

    /// Run a command that ends with `text`, which can start with a hyphen.
    pub(super) async fn input(&self, command: &[&str], text: &str) -> Result<(), String> {
        let mut arguments = self.arguments(command);
        arguments.extend(["--".to_owned(), text.to_owned()]);
        self.answer(command, arguments).await.map(drop)
    }

    async fn answer(&self, command: &[&str], arguments: Vec<String>) -> Result<Value, String> {
        let name = command.first().copied().unwrap_or_default();
        let running = tokio::process::Command::new(&self.executable)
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
                    self.executable.display()
                )
            })?;
        answer(&output.stdout).map_err(|error| {
            let stderr = String::from_utf8_lossy(&output.stderr);
            format!("agent-device {name}: {error} {}", stderr.trim())
                .trim_end()
                .to_owned()
        })
    }

    fn arguments(&self, command: &[&str]) -> Vec<String> {
        let state = machine::port_file("laravel-browser-agent-device");
        let session = format!("laravel-browser-{}", self.udid);
        command
            .iter()
            .copied()
            .chain(["--platform", "ios", "--udid", &self.udid])
            .chain(["--session", &session])
            .chain(["--state-dir", &state.to_string_lossy(), "--json"])
            .map(str::to_owned)
            .collect()
    }
}

fn answer(stdout: &[u8]) -> Result<Value, String> {
    let mut answer: Value =
        serde_json::from_slice(stdout).map_err(|_| "it didn't answer with JSON".to_owned())?;
    if answer["success"] == true {
        return Ok(answer["data"].take());
    }
    Err(answer["error"]["message"]
        .as_str()
        .unwrap_or("it failed without a message")
        .to_owned())
}
