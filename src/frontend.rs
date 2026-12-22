use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::HeaderName;
use tokio::sync::OnceCell;

use crate::bridge::{self, Routing};
use crate::{Error, driver, idle, loopback, machine};

const DEFAULT_BRIDGE_PORT: u16 = 9899;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;
const PROBE_INTERVAL: Duration = Duration::from_millis(250);
/// More than a frontend has to end once it is asked to.
const STOP_TIMEOUT: Duration = Duration::from_secs(15);
const LOG_TAIL_BYTES: u64 = 4_000;

/// A frontend app that browser tests drive, such as a Next.js app beside the Laravel for Rust
/// backend. Define it once, in a `static`, and pass it to
/// [`BrowsesFrontend::browse`](crate::BrowsesFrontend::browse):
///
/// ```no_run
/// use std::sync::LazyLock;
/// use laravel_browser::Frontend;
///
/// pub static FRONTEND: LazyLock<Frontend> = LazyLock::new(|| {
///     Frontend::new("../frontend", 3101)
///         .command("pnpm", ["exec", "next", "dev", "-p", "{port}"])
///         .backend_url_env("NEXT_BACKEND_URL")
///         .env("NEXTAUTH_URL", "{url}")
///         .ready_path("/api/health")
/// });
/// ```
///
/// The first test that browses starts the command, detached, with only `PATH`, `HOME`, the temp
/// and locale variables and the ones set here, then waits until `ready_path` answers. Later
/// tests and later runs reuse it while the port answers. On Unix it stops by itself once no test
/// process has used it for the [`idle_timeout`](Self::idle_timeout).
///
/// The frontend reaches each test's own application through a bridge on
/// [`bridge_port`](Self::bridge_port), which reads the test's lane from the host the browser
/// opened, `<subdomain>-w<port>.localhost`.
#[derive(Debug, Clone)]
pub struct Frontend {
    pub(crate) directory: PathBuf,
    pub(crate) port: u16,
    pub(crate) executable: Option<String>,
    pub(crate) arguments: Vec<String>,
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) backend_url_env: Vec<String>,
    pub(crate) ready_path: String,
    pub(crate) timeout: Duration,
    pub(crate) bridge_port: u16,
    pub(crate) subdomain: String,
    pub(crate) routing: Routing,
    pub(crate) log: Option<PathBuf>,
    idle_timeout: Duration,
    prebuilt_next: bool,
    started: OnceCell<Running>,
}

impl Frontend {
    /// A frontend in `directory`, relative to the crate running the tests, served on `port`.
    pub fn new(directory: impl Into<PathBuf>, port: u16) -> Self {
        Self {
            directory: directory.into(),
            port,
            executable: None,
            arguments: Vec::new(),
            env: BTreeMap::new(),
            backend_url_env: Vec::new(),
            ready_path: "/".to_owned(),
            timeout: DEFAULT_TIMEOUT,
            bridge_port: DEFAULT_BRIDGE_PORT,
            subdomain: "app".to_owned(),
            routing: Routing {
                headers: ["x-forwarded-host", "referer", "origin"]
                    .map(HeaderName::from_static)
                    .to_vec(),
                forward_lane_host: false,
            },
            log: None,
            idle_timeout: idle::default_timeout(),
            prebuilt_next: false,
            started: OnceCell::new(),
        }
    }

    /// The command that serves the frontend, run in its directory without a shell. `{port}`,
    /// `{url}` and `{bridge}` in the arguments become the frontend's port, its URL and the
    /// bridge's URL. A server already answering on the port is reused only when this crate
    /// started it with the same configuration. Once the command starts, the first server that
    /// answers on the port is taken for it, so keep the port free while the frontend starts. Without a command, the frontend must already be
    /// running, and whatever answers on the port is used.
    #[must_use]
    pub fn command<I, S>(mut self, executable: impl Into<String>, arguments: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.prebuilt_next = false;
        self.executable = Some(executable.into());
        self.arguments = arguments.into_iter().map(Into::into).collect();
        self
    }

    /// Serve an existing production build with the project's local Next.js CLI.
    /// Run `next build` first. The default `.next/BUILD_ID` must be present
    /// and match the build used by any server reused across test processes.
    #[must_use]
    pub fn next_prebuilt(self) -> Self {
        let mut frontend = self.command(
            "node",
            [
                "node_modules/next/dist/bin/next",
                "start",
                "-H",
                "127.0.0.1",
                "-p",
                "{port}",
            ],
        );
        frontend.prebuilt_next = true;
        frontend
    }

    /// An environment variable for the command, with the same placeholders as its arguments.
    #[must_use]
    pub fn env(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.insert(name.into(), value.into());
        self
    }

    /// The variable through which the frontend learns its backend's URL; it receives the
    /// bridge's URL, such as `http://127.0.0.1:9899`. Call it again for more variables.
    #[must_use]
    pub fn backend_url_env(mut self, name: impl Into<String>) -> Self {
        self.backend_url_env.push(name.into());
        self
    }

    /// The path the readiness probe requests; any HTTP answer counts as ready. Defaults to `/`.
    #[must_use]
    pub fn ready_path(mut self, path: impl Into<String>) -> Self {
        self.ready_path = path.into();
        self
    }

    /// How long the frontend keeps running after the last test process that used it ends, for the
    /// next one to reuse it. Defaults to five minutes, or 30 seconds when the `CI` variable is
    /// set, and is 24 days at most. It applies to a frontend this process starts, not to one
    /// already running, and only on Unix: elsewhere the frontend runs until you stop it.
    #[must_use]
    pub const fn idle_timeout(mut self, timeout: Duration) -> Self {
        self.idle_timeout = timeout;
        self
    }

    /// How long to wait for the frontend to be ready. Defaults to two minutes.
    #[must_use]
    pub const fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The bridge's port, the same for every test and process. Defaults to 9899.
    ///
    /// Frontends that share a bridge port must set the same [`route_by`](Self::route_by) and
    /// lane-host forwarding; otherwise browsing the second one fails. On Unix every test process
    /// listens on the port, so it keeps answering when one exits; requests that process had
    /// already accepted are cut. Elsewhere another process takes the port over within 200 ms.
    #[must_use]
    pub const fn bridge_port(mut self, port: u16) -> Self {
        self.bridge_port = port;
        self
    }

    /// The first label of each lane host, `<subdomain>-w<port>.localhost`. Defaults to `app`.
    #[must_use]
    pub fn subdomain(mut self, subdomain: impl Into<String>) -> Self {
        self.subdomain = subdomain.into();
        self
    }

    /// The request headers, in order, where the bridge looks for the lane host. Defaults to
    /// `x-forwarded-host`, `referer` and `origin`. The `x-laravel-lane` header, with the lane's
    /// port, always wins.
    ///
    /// # Panics
    ///
    /// Panics when a name isn't a valid header name.
    #[must_use]
    pub fn route_by<I, S>(mut self, headers: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.routing.headers = headers
            .into_iter()
            .map(|name| {
                HeaderName::try_from(name.as_ref().to_ascii_lowercase())
                    .expect("a valid header name")
            })
            .collect();
        self
    }

    /// Send the lane host to the application as `Host`, for applications that identify a tenant
    /// by host.
    #[must_use]
    pub const fn forward_lane_host(mut self) -> Self {
        self.routing.forward_lane_host = true;
        self
    }

    /// Where the command's output goes. Defaults to `target/laravel-browser/frontend-<port>.log`.
    #[must_use]
    pub fn log(mut self, path: impl Into<PathBuf>) -> Self {
        self.log = Some(path.into());
        self
    }

    pub(crate) fn url(&self) -> String {
        format!("http://localhost:{}", self.port)
    }

    pub(crate) fn bridge_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.bridge_port)
    }

    /// Start the bridge and the frontend once for this process.
    pub(crate) async fn ensure(&'static self, base: PathBuf) -> Result<(), Error> {
        bridge::ensure(self.bridge_port, self.routing.clone()).await?;
        driver::run(async move {
            self.started.get_or_try_init(|| self.serve(&base)).await?;
            Ok(())
        })
        .await
    }

    /// Starts the frontend or takes the one running, and keeps it from being stopped as idle.
    async fn serve(&self, base: &Path) -> Result<Running, Error> {
        let probe = self.probe_url();
        let log = self.log_path(base);
        let unavailable = |reason| Self::unavailable(&probe, &log, reason);
        let directory = base.join(&self.directory);
        let identity = self.identity(&directory).map_err(unavailable)?;

        // In use first, so it isn't stopped between answering and use.
        if let idle::Lease::Held(in_use) = self.lease().await
            && answers(&probe).await
        {
            self.check_ours(&identity)?;
            return Ok(Running::new(Some(in_use)));
        }

        // Nobody else starts one from here on, so what is recorded is about the one that answers.
        let _lock = Lock::acquire(self.port, self.timeout)
            .await
            .map_err(unavailable)?;
        if let Some(running) = self.reuse(&probe, &log, &identity).await? {
            return Ok(running);
        }

        let Some(executable) = &self.executable else {
            return Err(unavailable(
                "it isn't running and no command was set".to_owned(),
            ));
        };
        let mut started = self
            .spawn(executable, &directory, &log, &identity)
            .await
            .map_err(unavailable)?;
        let deadline = Instant::now() + self.timeout;
        while Instant::now() < deadline {
            if let Some(reason) = started.ended() {
                return Err(unavailable(format!(
                    "{reason} (`{executable}` in {})",
                    directory.display()
                )));
            }
            if answers(&probe).await {
                return Ok(Running::new(started.in_use()));
            }
            tokio::time::sleep(PROBE_INTERVAL).await;
        }
        Err(self.gave_up(&probe, &log, started.in_use()).await)
    }

    /// The frontend already running, once it answers; `None` when one has to be started.
    async fn reuse(
        &self,
        probe: &str,
        log: &Path,
        identity: &str,
    ) -> Result<Option<Running>, Error> {
        let unavailable = |reason: &str| Self::unavailable(probe, log, reason.to_owned());
        let deadline = Instant::now() + self.timeout;
        'look: loop {
            let in_use = match self.lease().await {
                idle::Lease::Held(in_use) => Some(in_use),
                idle::Lease::Unwatched => None,
                idle::Lease::Silent if Instant::now() < deadline => continue,
                idle::Lease::Silent => {
                    return Err(unavailable(
                        "the process that stops it when idle doesn't answer",
                    ));
                }
                idle::Lease::Stopping(stopping) => {
                    tokio::time::timeout(STOP_TIMEOUT, stopping.ended())
                        .await
                        .map_err(|_| unavailable("the last one is still stopping"))?;
                    continue;
                }
            };
            if answers(probe).await {
                self.check_ours(identity)?;
                return Ok(Some(Running::new(in_use)));
            }
            let Some(in_use) = in_use else {
                return Ok(None);
            };

            // Whoever started it was cut short, or nobody could use it. With another
            // configuration it isn't worth the wait.
            if self.executable.is_some() && self.marker().identity != identity {
                match in_use.stop().await {
                    Some(stopping) => {
                        let _ = tokio::time::timeout(STOP_TIMEOUT, stopping.ended()).await;
                    }
                    None => self.check_ours(identity)?,
                }
                continue;
            }
            while Instant::now() < deadline {
                if in_use.ended().is_some() {
                    continue 'look;
                }
                if answers(probe).await {
                    self.check_ours(identity)?;
                    return Ok(Some(Running::new(Some(in_use))));
                }
                tokio::time::sleep(PROBE_INTERVAL).await;
            }
            return Err(self.gave_up(probe, log, Some(in_use)).await);
        }
    }

    /// The frontend never answered. Stop it, so the next run starts another.
    async fn gave_up(&self, probe: &str, log: &Path, in_use: Option<idle::InUse>) -> Error {
        if let Some(in_use) = in_use {
            let _ = in_use.stop().await;
        }
        Self::unavailable(
            probe,
            log,
            format!("it didn't answer within {:?}", self.timeout),
        )
    }

    /// Tell the running frontend's watcher, if there is one, that this process uses it.
    async fn lease(&self) -> idle::Lease {
        let Marker { pid, watcher, .. } = self.marker();
        let Some(watcher) = watcher else {
            return idle::Lease::Unwatched;
        };
        match idle::lease(&watcher).await {
            // Left by a frontend that ended, and the port is somebody else's now.
            idle::Lease::Silent if !is_alive(&pid) => idle::Lease::Unwatched,
            lease => lease,
        }
    }

    async fn spawn(
        &self,
        executable: &str,
        directory: &Path,
        log: &Path,
        identity: &str,
    ) -> Result<Started, String> {
        if let Some(parent) = log.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("couldn't create {}: {error}", parent.display()))?;
        }
        let output = File::create(log)
            .map_err(|error| format!("couldn't create {}: {error}", log.display()))?;

        let mut command = machine::detached(executable);
        command
            .args(self.arguments.iter().map(|argument| self.fill(argument)))
            .current_dir(directory)
            .envs(
                self.backend_url_env
                    .iter()
                    .map(|name| (name.clone(), self.bridge_url())),
            )
            .envs(
                self.env
                    .iter()
                    .map(|(name, value)| (name.clone(), self.fill(value))),
            );

        if cfg!(unix) {
            let marker = self.marker_path();
            let (watcher, in_use) =
                idle::start(self.idle_timeout, marker, identity.to_owned(), output)
                    .await
                    .map_err(|error| format!("couldn't start the process that runs it: {error}"))?;
            return watcher
                .launch(&command)
                .map(|()| Started::Watched(in_use))
                .map_err(|error| format!("couldn't ask for `{executable}`: {error}"));
        }

        let errors = output.try_clone().map_err(|error| error.to_string())?;
        let mut child = command
            .stdin(Stdio::null())
            .stdout(output)
            .stderr(errors)
            .spawn()
            .map_err(|error| {
                format!(
                    "couldn't run `{executable}` in {}: {error}",
                    directory.display()
                )
            })?;
        if let Err(error) =
            std::fs::write(self.marker_path(), format!("{}\n{identity}", child.id()))
        {
            let _ = child.kill();
            return Err(format!("couldn't record the frontend's process: {error}"));
        }
        Ok(Started::Unwatched(child))
    }

    fn marker(&self) -> Marker {
        let recorded = std::fs::read_to_string(self.marker_path()).unwrap_or_default();
        let mut lines = recorded.lines().map(str::to_owned);
        Marker {
            pid: lines.next().unwrap_or_default(),
            identity: lines.next().unwrap_or_default(),
            watcher: lines.next().and_then(|line| idle::Address::parse(&line)),
        }
    }

    /// Accept a frontend already answering on the port only when this crate started it with this
    /// frontend's configuration; without a command, whatever answers is the frontend.
    fn check_ours(&self, expected: &str) -> Result<(), Error> {
        if self.executable.is_none() {
            return Ok(());
        }
        let Marker {
            pid,
            identity,
            watcher,
        } = self.marker();
        let alive = is_alive(&pid);
        // A watcher removes its own when what the frontend started has ended too.
        if !alive && watcher.is_none() {
            let _ = std::fs::remove_file(self.marker_path());
        }
        if alive && identity == expected {
            return Ok(());
        }
        let holder = if alive {
            format!("process {pid}, started by laravel-browser with another configuration")
        } else {
            "a process laravel-browser didn't start".to_owned()
        };
        Err(Error::FrontendPortTaken {
            port: self.port,
            holder,
        })
    }

    fn identity(&self, directory: &Path) -> Result<String, String> {
        let directory = directory
            .canonicalize()
            .unwrap_or_else(|_| directory.to_path_buf());
        let mut lines = vec![
            directory.display().to_string(),
            self.executable.clone().unwrap_or_default(),
        ];
        lines.extend(self.arguments.iter().map(|argument| self.fill(argument)));
        let mut env: BTreeMap<String, String> = self
            .backend_url_env
            .iter()
            .map(|name| (name.clone(), self.bridge_url()))
            .collect();
        env.extend(
            self.env
                .iter()
                .map(|(name, value)| (name.clone(), self.fill(value))),
        );
        lines.extend(
            env.into_iter()
                .map(|(name, value)| format!("{name}={value}")),
        );
        if self.prebuilt_next {
            let path = directory.join(".next/BUILD_ID");
            let id = std::fs::read_to_string(&path).map_err(|e| {
                format!("cannot read {} ({e}), run next build first", path.display())
            })?;
            if id.trim().is_empty() {
                return Err("empty .next/BUILD_ID, run next build first".into());
            }
            lines.push(format!("next-build={}", id.trim()));
        }
        Ok(format!("{:016x}", fnv1a(lines.join("\n").as_bytes())))
    }

    fn marker_path(&self) -> PathBuf {
        machine::port_file(&format!("laravel-browser-frontend-{}.process", self.port))
    }

    fn fill(&self, value: &str) -> String {
        value
            .replace("{port}", &self.port.to_string())
            .replace("{url}", &self.url())
            .replace("{bridge}", &self.bridge_url())
    }

    fn probe_url(&self) -> String {
        format!("http://127.0.0.1:{}{}", self.port, self.ready_path)
    }

    fn log_path(&self, base: &Path) -> PathBuf {
        self.log.as_ref().map_or_else(
            || {
                base.join("target")
                    .join("laravel-browser")
                    .join(format!("frontend-{}.log", self.port))
            },
            |log| base.join(log),
        )
    }

    fn unavailable(url: &str, log: &Path, reason: String) -> Error {
        Error::FrontendUnavailable {
            url: url.to_owned(),
            reason,
            log: log.display().to_string(),
            tail: tail(log),
        }
    }
}

/// A frontend this process uses. It isn't stopped as idle while this exists.
#[derive(Debug, Clone)]
struct Running {
    _in_use: Option<Arc<idle::InUse>>,
}

impl Running {
    fn new(in_use: Option<idle::InUse>) -> Self {
        Self {
            _in_use: in_use.map(Arc::new),
        }
    }
}

/// A frontend this process has just started.
enum Started {
    Watched(idle::InUse),
    /// Off Unix, where nothing stops it when idle.
    Unwatched(Child),
}

impl Started {
    /// Why it ended; `None` while it runs.
    fn ended(&mut self) -> Option<String> {
        match self {
            Self::Watched(in_use) => in_use.ended(),
            Self::Unwatched(child) => {
                let status = child.try_wait().ok()??;
                Some(format!("the command ended with {status}"))
            }
        }
    }

    fn in_use(self) -> Option<idle::InUse> {
        match self {
            Self::Watched(in_use) => Some(in_use),
            Self::Unwatched(child) => {
                machine::reap(child);
                None
            }
        }
    }
}

/// What is recorded about the frontend on a port.
struct Marker {
    /// Empty until its process has started.
    pid: String,
    identity: String,
    /// Missing off Unix, and when an earlier release started the frontend.
    watcher: Option<idle::Address>,
}

/// A 64-bit FNV-1a digest, stable across builds and processes.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(FNV_OFFSET_BASIS, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(FNV_PRIME)
    })
}

#[cfg(unix)]
pub(crate) fn is_alive(pid: &str) -> bool {
    pid.parse::<u32>().is_ok()
        && Command::new("kill")
            .args(["-0", pid])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
}

#[cfg(not(unix))]
pub(crate) fn is_alive(pid: &str) -> bool {
    pid.parse::<u32>().is_ok()
        && Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .stderr(Stdio::null())
            .output()
            .is_ok_and(|output| {
                String::from_utf8_lossy(&output.stdout)
                    .split_whitespace()
                    .any(|word| word == pid)
            })
}

async fn answers(url: &str) -> bool {
    loopback::client(Some(Duration::from_secs(5)))
        .get(url)
        .send()
        .await
        .is_ok()
}

fn tail(log: &Path) -> String {
    let Ok(mut file) = File::open(log) else {
        return "(no log yet)".to_owned();
    };
    let length = file.metadata().map_or(0, |metadata| metadata.len());
    let _ = file.seek(SeekFrom::Start(length.saturating_sub(LOG_TAIL_BYTES)));
    let mut text = String::new();
    let _ = file.read_to_string(&mut text);
    text
}

/// A file lock so only one process starts the frontend on a port; the OS releases it when the
/// process holding it dies.
struct Lock {
    _held: File,
}

impl Lock {
    async fn acquire(port: u16, timeout: Duration) -> Result<Self, String> {
        let name = format!("laravel-browser-frontend-{port}.lock");
        let file = machine::open_shared(&name).map_err(|error| {
            format!(
                "couldn't open {}: {error}",
                machine::port_file(&name).display()
            )
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { _held: file }),
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    tokio::time::sleep(PROBE_INTERVAL).await;
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(format!(
                        "another process held {} for {timeout:?}",
                        machine::port_file(&name).display()
                    ));
                }
                Err(TryLockError::Error(error)) => {
                    return Err(format!(
                        "couldn't lock {}: {error}",
                        machine::port_file(&name).display()
                    ));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prebuilt_identity_tracks_the_next_build() {
        let project = tempfile::tempdir().unwrap();
        let directory = project.path();
        let frontend = Frontend::new(directory, 3193).next_prebuilt();
        assert!(
            frontend
                .identity(directory)
                .unwrap_err()
                .contains("next build")
        );
        std::fs::create_dir(directory.join(".next")).unwrap();
        let id = directory.join(".next/BUILD_ID");
        std::fs::write(&id, "  ").unwrap();
        assert!(frontend.identity(directory).is_err());
        std::fs::write(&id, "first").unwrap();
        let before = frontend.identity(directory).unwrap();
        assert_eq!(before, frontend.identity(directory).unwrap());
        std::fs::write(&id, "second").unwrap();
        assert_ne!(before, frontend.identity(directory).unwrap());
        std::fs::remove_file(id).unwrap();
        assert!(
            frontend
                .command("node", ["server.js"])
                .identity(directory)
                .is_ok()
        );
    }
}
