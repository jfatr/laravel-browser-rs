use std::path::Path;
use std::process::{Output, Stdio};

use serde_json::Value;

/// An iOS simulator on this Mac.
#[derive(Debug, Clone)]
pub(super) struct Simulator {
    pub(super) udid: String,
}

impl Simulator {
    /// The available simulator with this name or UDID; of several with the name, one already
    /// running.
    pub(super) async fn find(device: &str) -> Result<Self, String> {
        let output = simctl(&["list", "devices", "available", "--json"]).await?;
        let listed: Value = serde_json::from_slice(&output.stdout)
            .map_err(|error| format!("`simctl list` didn't answer with JSON: {error}"))?;
        pick(&listed, device).map(|udid| Self { udid })
    }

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

    /// Stop the app now, from `Drop` too. It fails when the app isn't running.
    pub(super) fn terminate(&self, bundle: &str) {
        let _ = std::process::Command::new("xcrun")
            .args(["simctl", "terminate", &self.udid, bundle])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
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

fn pick(listed: &Value, device: &str) -> Result<String, String> {
    let devices: Vec<&Value> = listed["devices"]
        .as_object()
        .into_iter()
        .flat_map(|runtimes| runtimes.values())
        .filter_map(Value::as_array)
        .flatten()
        .collect();
    let named = |found: &&&Value| found["udid"] == device || found["name"] == device;
    devices
        .iter()
        .filter(named)
        .find(|found| found["state"] == "Booted")
        .or_else(|| devices.iter().find(named))
        .and_then(|found| found["udid"].as_str())
        .map(str::to_owned)
        .ok_or_else(|| {
            let names: Vec<_> = devices
                .iter()
                .filter_map(|found| found["name"].as_str())
                .collect();
            format!(
                "there's no simulator named `{device}`; available: {}",
                names.join(", ")
            )
        })
}

async fn simctl(arguments: &[&str]) -> Result<Output, String> {
    run("xcrun", &[&["simctl"], arguments].concat()).await
}

pub(super) async fn run(program: &str, arguments: &[&str]) -> Result<Output, String> {
    let command = || format!("`{program} {}`", arguments.join(" "));
    let output = tokio::process::Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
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
    use super::pick;
    use serde_json::json;

    #[test]
    fn a_simulator_is_found_by_name_or_udid_and_a_running_one_first() {
        let listed = json!({"devices": {
            "iOS-18": [{"name": "iPhone 17", "udid": "A", "state": "Shutdown"}],
            "iOS-26": [
                {"name": "iPhone 17", "udid": "B", "state": "Booted"},
                {"name": "iPad", "udid": "C", "state": "Shutdown"},
            ],
        }});
        assert_eq!(pick(&listed, "iPhone 17").as_deref(), Ok("B"));
        assert_eq!(pick(&listed, "A").as_deref(), Ok("A"));
        assert_eq!(pick(&listed, "iPad").as_deref(), Ok("C"));
        assert!(pick(&listed, "iPhone 4").unwrap_err().contains("iPad"));
    }
}
