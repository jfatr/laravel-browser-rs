//! Stops a frontend that no test process uses any more.
//!
//! The frontend outlives the process that started it, so later test binaries and runs reuse it,
//! and no process of a run can tell that it is the last one. A small Node process beside the
//! frontend, the watcher, can: each process using the frontend keeps a connection open to it,
//! and it stops the frontend once there has been none for the idle timeout. The watcher also
//! starts the frontend and is its parent, so there is never one without the other.

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead as _, BufReader, Write as _};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::time::Duration;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use crate::machine;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// In CI no later run reuses the frontend: this only covers the gap between two test binaries.
const CI_TIMEOUT: Duration = Duration::from_secs(30);
/// The longest line a watcher sends: why the frontend ended.
const LINE_BYTES: usize = 1024;
const WATCHER: &str = include_str!("idle.js");
const START_TIMEOUT: Duration = Duration::from_secs(10);
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);
/// Longer than a process that only looks whether the frontend answers is connected.
const GRANT_TIMEOUT: Duration = Duration::from_secs(6);

pub(crate) fn default_timeout() -> Duration {
    if std::env::var_os("CI").is_some_and(|value| !value.is_empty() && value != "false") {
        CI_TIMEOUT
    } else {
        DEFAULT_TIMEOUT
    }
}

/// Where a watcher listens, the token that tells it from another server on that port, and its
/// process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Address {
    port: u16,
    token: String,
    pid: u32,
}

impl Address {
    pub(crate) fn parse(line: &str) -> Option<Self> {
        let mut parts = line.trim_end().split(' ');
        Some(Self {
            port: parts.next()?.parse().ok()?,
            token: parts.next()?.to_owned(),
            pid: parts.next()?.parse().ok()?,
        })
    }
}

impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {} {}", self.port, self.token, self.pid)
    }
}

/// Keeps the frontend from being stopped as idle until it is dropped or the process ends.
#[derive(Debug)]
pub(crate) struct InUse(TcpStream);

impl InUse {
    /// Why the frontend ended or is being stopped all the same; `None` while it isn't.
    pub(crate) fn ended(&self) -> Option<String> {
        let mut line = [0; LINE_BYTES];
        match self.0.try_read(&mut line) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => None,
            Ok(read) if read > 0 => {
                Some(String::from_utf8_lossy(&line[..read]).trim_end().to_owned())
            }
            _ => Some("the process that stops it when idle ended".to_owned()),
        }
    }

    /// Stop the frontend, unless another process keeps using it.
    pub(crate) async fn stop(mut self) -> Option<Stopping> {
        let _ = self.0.write_all(b"stop\n").await;
        // An error is the connection closing: the frontend has ended.
        let answered = tokio::time::timeout(GRANT_TIMEOUT, read_line(&mut self.0)).await;
        answered.is_ok().then_some(Stopping(self.0))
    }
}

/// A frontend being stopped.
#[derive(Debug)]
pub(crate) struct Stopping(TcpStream);

impl Stopping {
    /// Wait until the frontend's processes have ended.
    pub(crate) async fn ended(mut self) {
        while matches!(self.0.read(&mut [0; 16]).await, Ok(read) if read > 0) {}
    }
}

#[derive(Debug)]
pub(crate) enum Lease {
    Held(InUse),
    Stopping(Stopping),
    /// The watcher, the process with this pid, is there and doesn't answer.
    Silent(u32),
    /// Nothing will stop the frontend: its watcher isn't there.
    Unwatched,
}

/// Tell the watcher at `address` that this process uses its frontend.
pub(crate) async fn lease(address: &Address) -> Lease {
    let exchange = async {
        let mut connection = TcpStream::connect((Ipv4Addr::LOCALHOST, address.port)).await?;
        let greeting = format!("{}\n", address.token);
        connection.write_all(greeting.as_bytes()).await?;
        let answer = read_line(&mut connection).await?;
        Ok::<_, io::Error>((answer, connection))
    };
    match tokio::time::timeout(ANSWER_TIMEOUT, exchange).await {
        Err(_) if machine::is_alive(&address.pid.to_string()) => Lease::Silent(address.pid),
        // The watcher is gone, and the port is somebody else's now.
        Err(_) => Lease::Unwatched,
        Ok(Ok((answer, connection))) if answer == "held" => Lease::Held(InUse(connection)),
        Ok(Ok((answer, connection))) if answer == "stopping" => {
            Lease::Stopping(Stopping(connection))
        }
        Ok(_) => Lease::Unwatched,
    }
}

async fn read_line(connection: &mut TcpStream) -> io::Result<String> {
    let mut line = Vec::new();
    loop {
        match connection.read_u8().await? {
            b'\n' => return String::from_utf8(line).map_err(io::Error::other),
            _ if line.len() == LINE_BYTES => {
                return Err(io::Error::other("not a watcher's answer"));
            }
            byte => line.push(byte),
        }
    }
}

/// A watcher without a frontend yet. Dropped before [`launch`](Self::launch), it ends.
#[derive(Debug)]
pub(crate) struct Watcher {
    identity: String,
    requests: ChildStdin,
}

impl Watcher {
    /// Have the watcher start the frontend that `command` describes. Whether it could is known
    /// through [`InUse::ended`].
    pub(crate) fn launch(mut self, command: &Command) -> io::Result<()> {
        let arguments = command
            .get_args()
            .map(text)
            .collect::<io::Result<Vec<_>>>()?;
        let directory = command.get_current_dir().map(|path| text(path.as_os_str()));
        let env = command
            .get_envs()
            .filter_map(|(name, value)| Some((name, value?)))
            .map(|(name, value)| Ok((text(name)?.to_owned(), text(value)?.into())))
            .collect::<io::Result<serde_json::Map<_, _>>>()?;
        let request = serde_json::json!({
            "command": text(command.get_program())?,
            "args": arguments,
            "cwd": directory.transpose()?,
            "env": env,
            "identity": self.identity,
        });
        writeln!(self.requests, "{request}")
    }
}

fn text(value: &OsStr) -> io::Result<&str> {
    value
        .to_str()
        .ok_or_else(|| io::Error::other(format!("{} isn't UTF-8", value.display())))
}

/// Start the watcher of the frontend about to start, already in use by this process and recorded
/// in `marker`, and send its output and the frontend's to `log`. Only for Unix, and only while
/// nobody else starts a frontend with that marker.
pub(crate) async fn start(
    timeout: Duration,
    marker: PathBuf,
    identity: String,
    log: File,
) -> io::Result<(Watcher, InUse)> {
    let (watcher, address) =
        tokio::task::spawn_blocking(move || spawn(timeout, &marker, identity, log))
            .await
            .map_err(io::Error::other)??;
    match lease(&address).await {
        Lease::Held(in_use) => Ok((watcher, in_use)),
        _ => Err(io::Error::other("it doesn't answer")),
    }
}

fn spawn(
    timeout: Duration,
    marker: &Path,
    identity: String,
    log: File,
) -> io::Result<(Watcher, Address)> {
    // Node's timers hold no more, and one set for longer fires at once.
    let timeout = timeout.as_millis().min(i32::MAX as u128);
    let (node, _) =
        playwright_rs::server::driver::get_driver_executable().map_err(io::Error::other)?;
    let mut child = machine::detached(node)
        .arg("-e")
        .arg(WATCHER)
        .arg(timeout.to_string())
        .arg(text(marker.as_os_str())?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(log)
        .spawn()?;
    let (Some(requests), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
        unreachable!("both are piped")
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(output).read_line(&mut line);
        let _ = sender.send(line);
    });
    let line = receiver.recv_timeout(START_TIMEOUT).unwrap_or_default();
    let address = Address::parse(&line);
    if address.is_none() {
        let _ = child.kill();
    }
    machine::reap(child);
    let address = address.ok_or_else(|| io::Error::other("Node didn't say where it listens"))?;
    // Before the frontend can be asked for, so there is never one that nobody else can find.
    record(marker, &identity, &address)?;
    Ok((Watcher { identity, requests }, address))
}

/// Write the marker of a frontend without a process yet; its watcher adds the process.
fn record(marker: &Path, identity: &str, address: &Address) -> io::Result<()> {
    let mut beside = marker.as_os_str().to_owned();
    beside.push(format!(".{}", address.token));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options
        .open(&beside)?
        .write_all(format!("\n{identity}\n{address}").as_bytes())?;
    std::fs::rename(beside, marker)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Where a stand-in for the frontend leaves its marker and its log.
    struct Site(tempfile::TempDir);

    impl Site {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }

        fn path(&self, name: &str) -> PathBuf {
            self.0.path().join(name)
        }

        fn log(&self) -> String {
            std::fs::read_to_string(self.path("log")).unwrap()
        }

        fn marker(&self) -> Option<Vec<String>> {
            let marker = std::fs::read_to_string(self.path("marker")).ok()?;
            Some(marker.lines().map(str::to_owned).collect())
        }

        fn address(&self) -> Address {
            Address::parse(&self.marker().unwrap()[2]).unwrap()
        }

        async fn watcher(&self, timeout: Duration) -> (Watcher, InUse) {
            let log = File::create(self.path("log")).unwrap();
            start(timeout, self.path("marker"), "identity".to_owned(), log)
                .await
                .unwrap()
        }

        /// Run `script`, in use, and wait until it says it is ready.
        async fn run(&self, script: &str, timeout: Duration) -> InUse {
            let (watcher, in_use) = self.watcher(timeout).await;
            watcher.launch(&shell(script)).unwrap();
            eventually("the script didn't start", || self.log().contains("ready")).await;
            // The script may say so before the watcher has written down its process.
            eventually("the script has no process", || {
                self.marker().is_some_and(|marker| !marker[0].is_empty())
            })
            .await;
            in_use
        }

        /// Whether the script's first process is there.
        fn runs(&self) -> bool {
            self.marker()
                .is_some_and(|marker| machine::is_alive(&marker[0]))
        }
    }

    fn shell(script: &str) -> Command {
        let mut command = machine::detached("/bin/sh");
        command.args(["-c", script]);
        command
    }

    async fn eventually(what: &str, check: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !check() {
            assert!(Instant::now() < deadline, "{what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn ends(site: &Site) {
        eventually("it is still there", || site.marker().is_none()).await;
    }

    async fn held(address: &Address) -> InUse {
        match lease(address).await {
            Lease::Held(in_use) => in_use,
            other => panic!("{other:?}"),
        }
    }

    const SLEEPS: &str = "echo ready; exec sleep 30";
    const IGNORES_TERM: &str = "trap '' TERM; echo ready; while :; do sleep 0.1; done";
    const A_MOMENT: Duration = Duration::from_millis(500);

    #[tokio::test]
    async fn a_frontend_in_use_outlives_any_timeout_and_stops_after_it() {
        let site = Site::new();
        let in_use = site.run(SLEEPS, Duration::ZERO).await;
        let address = site.address();
        tokio::time::sleep(A_MOMENT).await;
        assert!(site.runs());
        assert_eq!(in_use.ended(), None);
        drop(in_use);
        ends(&site).await;
        // The watcher ends too.
        if let Lease::Stopping(stopping) = lease(&address).await {
            stopping.ended().await;
        }
        assert!(matches!(lease(&address).await, Lease::Unwatched));
    }

    #[tokio::test]
    async fn the_longest_timeout_stops_nothing_at_once() {
        let site = Site::new();
        drop(site.run(SLEEPS, Duration::MAX).await);
        tokio::time::sleep(A_MOMENT).await;
        assert!(site.runs());
        let in_use = held(&site.address()).await;
        in_use.stop().await.unwrap().ended().await;
    }

    #[tokio::test]
    async fn a_frontend_being_stopped_cannot_be_used() {
        let site = Site::new();
        drop(site.run(IGNORES_TERM, Duration::ZERO).await);
        let address = site.address();
        tokio::time::sleep(A_MOMENT).await;
        assert!(site.runs());
        let Lease::Stopping(stopping) = lease(&address).await else {
            panic!("the frontend is being stopped");
        };
        stopping.ended().await;
        assert!(!site.runs());
        assert!(matches!(lease(&address).await, Lease::Unwatched));
    }

    #[tokio::test]
    async fn a_watcher_never_asked_for_a_frontend_ends() {
        let site = Site::new();
        let (watcher, in_use) = site.watcher(Duration::MAX).await;
        assert!(site.marker().is_some());
        drop(watcher);
        ends(&site).await;
        eventually("the watcher is still there", || in_use.ended().is_some()).await;
    }

    #[tokio::test]
    async fn a_frontend_is_found_even_if_who_asked_for_it_is_gone() {
        let site = Site::new();
        let (watcher, in_use) = site.watcher(Duration::from_secs(5)).await;
        let address = site.address();
        watcher.launch(&shell(SLEEPS)).unwrap();
        drop(in_use);
        let in_use = held(&address).await;
        eventually("the script didn't start", || site.log().contains("ready")).await;
        assert!(site.runs());
        assert_eq!(site.address(), address);
        assert_eq!(site.log(), "ready\n", "it started more than once");
        in_use.stop().await.unwrap().ended().await;
    }

    #[tokio::test]
    async fn only_who_keeps_using_a_frontend_prevents_its_stop() {
        let site = Site::new();
        let in_use = site.run(SLEEPS, Duration::MAX).await;
        let other = held(&site.address()).await;
        assert!(in_use.stop().await.is_none());
        assert!(site.runs());
        assert_eq!(other.ended(), None);

        let looking = held(&site.address()).await;
        tokio::spawn(async move {
            tokio::time::sleep(A_MOMENT).await;
            drop(looking);
        });
        let stopping = other.stop().await.expect("nobody else uses it");
        stopping.ended().await;
        assert!(site.marker().is_none());
    }

    #[tokio::test]
    async fn what_a_wrapper_started_has_time_to_end_after_it() {
        let site = Site::new();
        let script =
            "(trap 'sleep 1; echo ended; exit' TERM; echo ready; while :; do sleep 0.1; done) &
             trap 'exit' TERM; while :; do sleep 0.1; done";
        let in_use = site.run(script, Duration::MAX).await;
        let asked = Instant::now();
        in_use.stop().await.unwrap().ended().await;
        assert!(site.log().contains("ended"));
        assert!(asked.elapsed() < Duration::from_secs(4), "it kept waiting");
    }

    #[tokio::test]
    async fn what_a_wrapper_leaves_behind_is_stopped_before_another_starts() {
        let site = Site::new();
        let script = format!("({IGNORES_TERM}) & sleep 1; exit 3");
        let in_use = site.run(&script, Duration::MAX).await;
        eventually("the command ended", || in_use.ended().is_some()).await;
        assert!(!site.runs());
        let Lease::Stopping(stopping) = lease(&site.address()).await else {
            panic!("the server it left is being stopped");
        };
        stopping.ended().await;
        assert!(site.marker().is_none());
    }

    #[tokio::test]
    async fn a_user_is_told_why_the_frontend_ended() {
        for (command, expected) in [
            (shell("exit 3"), "the command ended with code 3"),
            (shell("kill -9 $$"), "the command ended with signal SIGKILL"),
            (
                machine::detached("/no/such"),
                "couldn't start: spawn /no/such ENOENT",
            ),
        ] {
            let site = Site::new();
            let (watcher, in_use) = site.watcher(Duration::MAX).await;
            watcher.launch(&command).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            let reason = loop {
                if let Some(reason) = in_use.ended() {
                    break reason;
                }
                assert!(Instant::now() < deadline, "nobody said it ended");
                tokio::time::sleep(Duration::from_millis(20)).await;
            };
            assert!(reason.ends_with(expected), "{reason}");
            ends(&site).await;
        }
    }

    #[tokio::test]
    async fn a_suspended_watcher_is_not_taken_for_a_gone_one() {
        /// Resumes the process when this drops, also when the test fails.
        struct Suspended(String);

        impl Drop for Suspended {
            fn drop(&mut self) {
                signal("-CONT", &self.0);
            }
        }

        fn signal(name: &str, pid: &str) {
            let mut kill = Command::new("kill");
            assert!(kill.args([name, pid]).status().unwrap().success());
        }

        let site = Site::new();
        // Not asked for a frontend yet, so only its own process tells that it is there.
        let (_watcher, _in_use) = site.watcher(Duration::MAX).await;
        let address = site.address();
        let suspended = Suspended(address.pid.to_string());
        signal("-STOP", &suspended.0);
        assert!(matches!(lease(&address).await, Lease::Silent(_)));
        drop(suspended);
        held(&address).await;
    }

    #[tokio::test]
    async fn another_server_on_the_port_is_no_watcher() {
        let mut ended = Command::new("true").spawn().unwrap();
        ended.wait().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let address = Address::parse(&format!("{port} token {}", ended.id())).unwrap();
        // The system accepts the connection, and nobody answers it.
        assert!(matches!(lease(&address).await, Lease::Unwatched));
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
            }
        });
        let asked = Instant::now();
        assert!(matches!(lease(&address).await, Lease::Unwatched));
        assert!(asked.elapsed() < ANSWER_TIMEOUT, "it waited for an answer");
    }
}
