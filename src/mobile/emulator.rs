use std::path::{Path, PathBuf};

use super::simulator::run;

/// Android's code for the key that deletes backwards.
const DELETE_KEY: &str = "67";

/// A running Android emulator on this machine.
#[derive(Debug, Clone)]
pub(super) struct Emulator {
    pub(super) adb: PathBuf,
    pub(super) serial: String,
    /// The port of the emulator's own `localhost` that leads to the test.
    pub(super) api_port: u16,
    mapping: Option<Mapping>,
}

/// How a test changes where the API's port leads.
#[derive(Debug, Clone, PartialEq)]
struct Mapping {
    /// The test's end of it.
    local: String,
    /// Where it led before.
    before: Option<String>,
}

impl Emulator {
    pub(super) const fn new(adb: PathBuf, serial: String, api_port: u16) -> Self {
        Self {
            adb,
            serial,
            api_port,
            mapping: None,
        }
    }

    /// Decide where [`reach`](Self::reach) leads, `port` of this machine, and remember where the
    /// API's port leads now. First, so that a `reach` cut halfway can be undone.
    pub(super) async fn plan(&mut self, port: u16) -> Result<(), String> {
        let listed = self.adb(&["reverse", "--list"]).await?;
        self.mapping = Some(Mapping {
            local: format!("tcp:{port}"),
            before: mapped(&listed, &self.remote()),
        });
        Ok(())
    }

    /// Make the API's port of the emulator's own `localhost` lead where it was planned.
    pub(super) async fn reach(&self) -> Result<(), String> {
        let Some(Mapping { local, .. }) = &self.mapping else {
            return Ok(());
        };
        self.adb(&["reverse", &self.remote(), local])
            .await
            .map(drop)
    }

    /// What another test needs to stop `package` and to undo the mapping:
    /// `<package> <API port> <local> [<before>]`.
    pub(super) fn note(&self, package: &str) -> String {
        let mut note = format!("{package} {}", self.api_port);
        if let Some(Mapping { local, before }) = &self.mapping {
            for end in [Some(local), before.as_ref()].into_iter().flatten() {
                note.push(' ');
                note.push_str(end);
            }
        }
        note
    }

    /// Stop the app and undo the mapping of the test that left this [`note`](Self::note).
    pub(super) async fn clean_up(&self, note: &str) -> Result<(), String> {
        let mut fields = note.split_whitespace().map(str::to_owned);
        let Some(package) = fields.next() else {
            return Ok(());
        };
        self.terminate(&package).await?;
        let Some(api_port) = fields.next().and_then(|port| port.parse().ok()) else {
            return Ok(());
        };
        let left = Self {
            api_port,
            mapping: fields.next().map(|local| Mapping {
                local,
                before: fields.next(),
            }),
            ..self.clone()
        };
        left.let_go().await
    }

    /// Make the API's port lead where it did before [`reach`](Self::reach). Doing it twice does
    /// no harm.
    pub(super) async fn let_go(&self) -> Result<(), String> {
        let Some(Mapping { local, before }) = &self.mapping else {
            return Ok(());
        };
        let remote = self.remote();
        let listed = self.adb(&["reverse", "--list"]).await?;
        if mapped(&listed, &remote).as_ref() != Some(local) {
            return Ok(());
        }
        match before {
            Some(before) => self.adb(&["reverse", &remote, before]).await,
            None => self.adb(&["reverse", "--remove", &remote]).await,
        }
        .map(drop)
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

    /// Stop the app. It succeeds when the app isn't running, or isn't there.
    pub(super) async fn terminate(&self, package: &str) -> Result<(), String> {
        self.adb(&["shell", "am", "force-stop", package])
            .await
            .map(drop)
    }

    /// Whether the app has a process, in front or not.
    pub(super) async fn is_running(&self, package: &str) -> Result<bool, String> {
        // Without a process `pidof` fails, as `adb` does for reasons of its own.
        let command = format!("pidof {package} || true");
        let pids = self.adb(&["shell", &command]).await?;
        Ok(!pids.trim().is_empty())
    }

    fn remote(&self) -> String {
        format!("tcp:{}", self.api_port)
    }

    async fn adb(&self, arguments: &[&str]) -> Result<String, String> {
        let command = [&["-s", self.serial.as_str()], arguments].concat();
        let output = run(&self.adb.to_string_lossy(), &command).await?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

/// Where `remote` leads, in the lines of `adb reverse --list`: `host-17 tcp:9898 tcp:8000`.
fn mapped(listed: &str, remote: &str) -> Option<String> {
    listed.lines().find_map(|line| {
        let mut fields = line.split_whitespace().skip(1);
        (fields.next()? == remote).then(|| fields.next().map(str::to_owned))?
    })
}

/// The `adb` of the Android SDK, or the one on the `PATH`.
pub(super) fn adb() -> PathBuf {
    ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|sdk| Path::new(&sdk).join("platform-tools/adb"))
        .find(|adb| adb.is_file())
        .unwrap_or_else(|| "adb".into())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::mobile::script::Script;

    #[test]
    fn the_mapping_of_a_port_is_read() {
        let listed = "host-17 tcp:98 tcp:1\nhost-17 tcp:9898 tcp:8000\n\n";
        assert_eq!(mapped(listed, "tcp:9898").as_deref(), Some("tcp:8000"));
        assert_eq!(mapped(listed, "tcp:9"), None);
        assert_eq!(mapped("", "tcp:9898"), None);
    }

    /// An `adb` that keeps where the emulator's port leads, from `before` on.
    fn adb(before: &str, reverse: &str) -> Script {
        Script::new(&format!(
            r#"leads="$0.leads"
[ -f "$leads" ] || echo {before} > "$leads"
case "$*" in
    *--list) read -r local < "$leads"; [ -z "$local" ] || echo "host-17 tcp:9898 $local" ;;
    *--remove*) echo > "$leads" ;;
    *reverse*) {reverse} ;;
esac"#
        ))
    }

    const WORKS: &str = r#"echo "$5" > "$leads""#;

    fn emulator(adb: &Script) -> Emulator {
        Emulator::new(adb.path(), "emulator-1".to_owned(), 9898)
    }

    async fn leads(emulator: &Emulator) -> Option<String> {
        let listed = emulator.adb(&["reverse", "--list"]).await.unwrap();
        mapped(&listed, "tcp:9898")
    }

    #[tokio::test]
    async fn the_port_leads_where_it_did_after_the_test() {
        // Nobody has to answer at 3000 now: a server can be stopped for a while.
        for before in ["", "tcp:3000"] {
            let adb = adb(before, WORKS);
            let mut emulator = emulator(&adb);
            emulator.let_go().await.unwrap();
            assert_eq!(adb.calls(), [""; 0], "it isn't ours to undo yet");

            emulator.plan(5000).await.unwrap();
            emulator.reach().await.unwrap();
            assert_eq!(leads(&emulator).await.as_deref(), Some("tcp:5000"));
            for _ in 0..2 {
                emulator.let_go().await.unwrap();
                let now = leads(&emulator).await;
                assert_eq!(now.unwrap_or_default(), before);
            }
        }
    }

    #[tokio::test]
    async fn a_mapping_is_undone_when_its_command_failed_only_if_it_was_made() {
        for reverse in [
            "exit 1".to_owned(),
            format!("{WORKS}; [ \"$5\" = tcp:3000 ]"),
        ] {
            let adb = adb("tcp:3000", &reverse);
            let mut emulator = emulator(&adb);
            emulator.plan(5000).await.unwrap();
            emulator.reach().await.unwrap_err();
            emulator.let_go().await.unwrap();
            assert_eq!(leads(&emulator).await.as_deref(), Some("tcp:3000"));
        }
    }

    #[tokio::test]
    async fn the_next_test_cleans_up_from_the_note() {
        for before in ["", "tcp:3000"] {
            let adb = adb(before, WORKS);
            let mut killed = emulator(&adb);
            killed.plan(5000).await.unwrap();
            killed.reach().await.unwrap();
            let note = killed.note("com.shop");

            let next = Emulator::new(adb.path(), "emulator-1".to_owned(), 7000);
            next.clean_up(&note).await.unwrap();
            assert_eq!(leads(&next).await.unwrap_or_default(), before);
            let stopped = "-s emulator-1 shell am force-stop com.shop";
            assert!(adb.calls().iter().any(|call| call == stopped));
        }
    }
}
