use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use axum::http::HeaderName;
use tokio::sync::OnceCell;

use crate::bridge::{self, Routing};
use crate::{Error, driver};

const DEFAULT_BRIDGE_PORT: u16 = 9899;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);
const PROBE_INTERVAL: Duration = Duration::from_millis(250);
const LOG_TAIL_BYTES: u64 = 4_000;
const INHERITED_VARIABLES: [&str; 6] = ["PATH", "HOME", "TMPDIR", "TMP", "TEMP", "LANG"];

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
/// tests and later runs reuse it while the port answers. The frontend reaches each test's own
/// application through a bridge on [`bridge_port`](Self::bridge_port), which reads the test's
/// lane from the host the browser opened, `<subdomain>-w<port>.localhost`.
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
    started: OnceCell<()>,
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
            started: OnceCell::new(),
        }
    }

    /// The command that serves the frontend, run in its directory without a shell. `{port}`,
    /// `{url}` and `{bridge}` in the arguments become the frontend's port, its URL and the
    /// bridge's URL. Without a command, the frontend must already be running.
    #[must_use]
    pub fn command<I, S>(mut self, executable: impl Into<String>, arguments: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.executable = Some(executable.into());
        self.arguments = arguments.into_iter().map(Into::into).collect();
        self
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

    /// How long to wait for the frontend to be ready. Defaults to two minutes.
    #[must_use]
    pub const fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The bridge's port, the same for every test and process. Defaults to 9899.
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
            self.started.get_or_try_init(|| self.start(&base)).await?;
            Ok(())
        })
        .await
    }

    async fn start(&self, base: &Path) -> Result<(), Error> {
        let probe = self.probe_url();
        if answers(&probe).await {
            return Ok(());
        }

        let directory = base.join(&self.directory);
        let log = self.log_path(base);
        let Some(executable) = &self.executable else {
            return Err(Self::unavailable(
                &probe,
                &log,
                "it isn't running and no command was set".to_owned(),
            ));
        };

        let _lock = match Lock::acquire(self.port, self.timeout).await {
            Ok(lock) => lock,
            Err(reason) => return Err(Self::unavailable(&probe, &log, reason)),
        };
        if answers(&probe).await {
            return Ok(());
        }

        if let Err(reason) = self.spawn(executable, &directory, &log) {
            return Err(Self::unavailable(&probe, &log, reason));
        }

        let deadline = Instant::now() + self.timeout;
        while Instant::now() < deadline {
            if answers(&probe).await {
                return Ok(());
            }
            tokio::time::sleep(PROBE_INTERVAL).await;
        }
        Err(Self::unavailable(
            &probe,
            &log,
            format!("it didn't answer within {:?}", self.timeout),
        ))
    }

    fn spawn(&self, executable: &str, directory: &Path, log: &Path) -> Result<(), String> {
        if let Some(parent) = log.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("couldn't create {}: {error}", parent.display()))?;
        }
        let output = File::create(log)
            .map_err(|error| format!("couldn't create {}: {error}", log.display()))?;
        let errors = output.try_clone().map_err(|error| error.to_string())?;

        let mut command = Command::new(executable);
        command
            .args(self.arguments.iter().map(|argument| self.fill(argument)))
            .current_dir(directory)
            .env_clear()
            .envs(
                INHERITED_VARIABLES
                    .iter()
                    .filter_map(|name| Some((*name, std::env::var(name).ok()?))),
            )
            .envs(
                self.backend_url_env
                    .iter()
                    .map(|name| (name.clone(), self.bridge_url())),
            )
            .envs(
                self.env
                    .iter()
                    .map(|(name, value)| (name.clone(), self.fill(value))),
            )
            .stdin(Stdio::null())
            .stdout(output)
            .stderr(errors);
        detach(&mut command);

        command.spawn().map(drop).map_err(|error| {
            format!(
                "couldn't run `{executable}` in {}: {error}",
                directory.display()
            )
        })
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

#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt as _;
    command.process_group(0);
}

#[cfg(not(unix))]
fn detach(_command: &mut Command) {}

async fn answers(url: &str) -> bool {
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    else {
        return false;
    };
    client.get(url).send().await.is_ok()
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

/// A file lock so only one process starts the frontend on a port.
struct Lock(PathBuf);

impl Lock {
    async fn acquire(port: u16, timeout: Duration) -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!("laravel-browser-frontend-{port}.lock"));
        let deadline = Instant::now() + timeout;
        loop {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    if is_stale(&path) {
                        let _ = std::fs::remove_file(&path);
                        continue;
                    }
                    if Instant::now() >= deadline {
                        return Err(format!(
                            "another process held {} for {timeout:?}",
                            path.display()
                        ));
                    }
                    tokio::time::sleep(PROBE_INTERVAL).await;
                }
                Err(error) => return Err(format!("couldn't create {}: {error}", path.display())),
            }
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn is_stale(path: &Path) -> bool {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .is_ok_and(|modified| modified.elapsed().unwrap_or_default() > DEFAULT_TIMEOUT * 2)
}
