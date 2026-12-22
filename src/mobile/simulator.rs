use std::fmt::Write as _;
use std::path::Path;
use std::process::{Output, Stdio};

use serde_json::Value;

use super::COMMAND_TIMEOUT;

/// An iOS simulator on this Mac.
#[derive(Debug, Clone)]
pub(super) struct Simulator {
    pub(super) udid: String,
}

impl Simulator {
    /// Start the simulator if it isn't running, and wait until it's ready.
    pub(super) async fn boot(&self) -> Result<(), String> {
        simctl(&["bootstatus", &self.udid, "-b"]).await.map(drop)
    }

    /// Install `app` as on a new phone: none of its data, and an empty keychain.
    pub(super) async fn install_clean(&self, app: &Path, bundle: &str) -> Result<(), String> {
        // Uninstalling an app that isn't there succeeds.
        simctl(&["uninstall", &self.udid, bundle]).await?;
        simctl(&["keychain", &self.udid, "reset"]).await?;
        simctl(&["install", &self.udid, &app.to_string_lossy()])
            .await
            .map(drop)
    }

    /// Stop the app. It succeeds when the app isn't running.
    pub(super) async fn terminate(&self, bundle: &str) -> Result<(), String> {
        match simctl(&["terminate", &self.udid, bundle]).await {
            Err(error) if error.contains("found nothing to terminate") => Ok(()),
            stopped => stopped.map(drop),
        }
    }
}

/// The simulators this Mac can start, as they are now.
#[derive(Debug)]
pub(super) struct Simulators(Value);

impl Simulators {
    pub(super) async fn list() -> Result<Self, String> {
        let output = simctl(&["list", "devices", "available", "--json"]).await?;
        serde_json::from_slice(&output.stdout)
            .map(Self)
            .map_err(|error| format!("`simctl list` didn't answer with JSON: {error}"))
    }

    /// Each with the runtime it's listed under.
    fn all(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.0["devices"]
            .as_object()
            .into_iter()
            .flatten()
            .flat_map(|(runtime, devices)| {
                let devices = devices.as_array().into_iter().flatten();
                devices.map(|device| (runtime.as_str(), device))
            })
    }

    pub(super) fn is_booted(&self, udid: &str) -> bool {
        self.all()
            .any(|(_, found)| found["udid"] == udid && found["state"] == "Booted")
    }

    /// The simulator with this UDID, or the only one with this name.
    pub(super) fn pick(&self, device: &str) -> Result<Simulator, String> {
        if self.all().any(|(_, found)| found["udid"] == device) {
            let udid = device.to_owned();
            return Ok(Simulator { udid });
        }
        let named: Vec<_> = self
            .all()
            .filter(|(_, found)| found["name"] == device)
            .collect();
        match named[..] {
            [(_, only)] => Ok(Simulator {
                udid: only["udid"].as_str().unwrap_or_default().to_owned(),
            }),
            [] => {
                let names: Vec<_> = self
                    .all()
                    .filter_map(|(_, found)| found["name"].as_str())
                    .collect();
                Err(format!(
                    "there's no simulator named `{device}`; available: {}",
                    names.join(", ")
                ))
            }
            // Taking one would erase the keychain of a simulator nobody chose.
            _ => {
                let mut error = format!(
                    "{} simulators are named `{device}`; use the UDID of the one for the tests:",
                    named.len()
                );
                for (runtime, found) in named {
                    let runtime = runtime.rsplit('.').next().unwrap_or(runtime);
                    let _ = write!(
                        error,
                        "\n  {} ({runtime}, {})",
                        found["udid"].as_str().unwrap_or_default(),
                        found["state"].as_str().unwrap_or_default()
                    );
                }
                Err(error)
            }
        }
    }
}

/// The bundle identifier in the app's `Info.plist`.
pub(super) async fn bundle_id(app: &Path) -> Result<String, String> {
    let plist = app.join("Info.plist");
    if !plist.is_file() {
        return Err(format!(
            "there's no simulator build at {}; build the app for the iOS simulator first",
            app.display()
        ));
    }
    let plist = plist.to_string_lossy();
    let output = run(
        "plutil",
        &["-extract", "CFBundleIdentifier", "raw", "-o", "-", &plist],
    )
    .await?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

async fn simctl(arguments: &[&str]) -> Result<Output, String> {
    run("xcrun", &[&["simctl"], arguments].concat()).await
}

pub(super) async fn run(program: &str, arguments: &[&str]) -> Result<Output, String> {
    let command = || format!("`{program} {}`", arguments.join(" "));
    let running = tokio::process::Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(COMMAND_TIMEOUT, running)
        .await
        .map_err(|_| {
            format!(
                "{} didn't end within {COMMAND_TIMEOUT:?}; run it in a terminal to see what it waits for",
                command()
            )
        })?
        .map_err(|error| format!("couldn't run {}: {error}", command()))?;
    if output.status.success() {
        return Ok(output);
    }
    Err(format!(
        "{} failed: {}",
        command(),
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

#[cfg(test)]
mod tests {
    use super::Simulators;
    use serde_json::json;

    #[test]
    fn a_simulator_is_found_by_its_udid_or_a_name_only_it_has() {
        let listed = Simulators(json!({"devices": {
            "iOS-18": [{"name": "iPhone 17", "udid": "A", "state": "Shutdown"}],
            "iOS-26": [
                {"name": "iPhone 17", "udid": "B", "state": "Booted"},
                {"name": "iPad", "udid": "C", "state": "Shutdown"},
            ],
        }}));
        let pick = |device: &str| listed.pick(device).map(|found| found.udid);
        assert_eq!(pick("A").as_deref(), Ok("A"));
        assert_eq!(pick("iPad").as_deref(), Ok("C"));
        assert!(pick("iPhone 4").unwrap_err().contains("iPad"));
        let several = pick("iPhone 17").unwrap_err();
        assert!(
            several.contains("A (iOS-18, Shutdown)") && several.contains("B (iOS-26, Booted)"),
            "{several}"
        );
        assert!(listed.is_booted("B") && !listed.is_booted("A") && !listed.is_booted("Z"));
    }
}
