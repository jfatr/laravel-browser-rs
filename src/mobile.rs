use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use axum::http::HeaderValue;
use laravel::Application;
use serde_json::Value;

use self::agent::{Agent, Phone};
use self::api_port::{ApiPort, Backend};
use self::emulator::Emulator;
use self::locator::MobileLocator;
use self::pattern::TextPattern;
use self::screen::{By, Screen};
use self::simulator::Simulator;
use crate::browse::valid_case;
use crate::{Browse, TestServer, driver, machine};

mod agent;
mod api_port;
mod emulator;
pub(crate) mod locator;
pub(crate) mod pattern;
pub(crate) mod screen;
mod simulator;

const DEFAULT_API_PORT: u16 = 9898;
const ACTION_TIMEOUT: Duration = Duration::from_secs(10);
const ASSERTION_TIMEOUT: Duration = Duration::from_secs(5);
const SCROLL_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const TURN_INTERVAL: Duration = Duration::from_millis(50);
/// How long a test waits for the others that use the phone.
const TURN_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// An app that tests drive in the iOS simulator or the Android emulator, such as an Expo or React
/// Native one. Define it once, in a `static`, and pass it to [`OpensMobileApp::mobile`]:
///
/// ```no_run
/// use std::sync::LazyLock;
/// use laravel_browser::MobileApp;
///
/// pub static IPHONE: LazyLock<MobileApp> =
///     LazyLock::new(|| MobileApp::ios("../app/build/Shop.app", "shop-tests"));
/// pub static ANDROID: LazyLock<MobileApp> =
///     LazyLock::new(|| MobileApp::android("../app/build/shop.apk", "shop-tests"));
/// ```
///
/// Build the app with `http://localhost:9898` as the URL of its API, or with the port set in
/// [`api_port`](Self::api_port). While a test has the app open, that port leads to the test's own
/// application, so the app needs no change.
///
/// One test uses a phone at a time, also across processes: the others wait for it. Each starts
/// with the app as newly installed. **On iOS this erases the whole keychain of the simulator**,
/// with the sessions of its other apps, so give the tests one of their own:
///
/// ```shell
/// xcrun simctl create shop-tests "iPhone 17"
/// ```
///
/// It needs [`agent-device`](https://agent-device.dev) on the `PATH`, at
/// [`agent_device`](Self::agent_device) or in the `LARAVEL_BROWSER_AGENT_DEVICE` variable; for
/// iOS a Mac with Xcode, and for Android the SDK, with `ANDROID_HOME` set.
#[derive(Debug, Clone)]
pub struct MobileApp {
    platform: Platform,
    path: PathBuf,
    device: String,
    api_port: u16,
    agent_device: Option<PathBuf>,
    launch_arguments: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
enum Platform {
    Ios,
    Android,
}

impl MobileApp {
    /// The simulator build at `path`, a `.app` directory relative to the crate running the tests,
    /// on the simulator with this name or UDID.
    pub fn ios(path: impl Into<PathBuf>, device: impl Into<String>) -> Self {
        Self::new(Platform::Ios, path.into(), device.into())
    }

    /// The build at `path`, an `.apk` relative to the crate running the tests, on the emulator
    /// with this name. It starts without a window when it isn't running, and is left running.
    pub fn android(path: impl Into<PathBuf>, emulator: impl Into<String>) -> Self {
        Self::new(Platform::Android, path.into(), emulator.into())
    }

    const fn new(platform: Platform, path: PathBuf, device: String) -> Self {
        Self {
            platform,
            path,
            device,
            api_port: DEFAULT_API_PORT,
            agent_device: None,
            launch_arguments: Vec::new(),
        }
    }

    /// The port of `localhost` where the app has its API. Defaults to 9898.
    #[must_use]
    pub const fn api_port(mut self, port: u16) -> Self {
        self.api_port = port;
        self
    }

    /// The `agent-device` command. Defaults to the `LARAVEL_BROWSER_AGENT_DEVICE` variable, or to
    /// the one on the `PATH`.
    #[must_use]
    pub fn agent_device(mut self, path: impl Into<PathBuf>) -> Self {
        self.agent_device = Some(path.into());
        self
    }

    /// Arguments the app is launched with, on Android those of `am start`. Call it again for more.
    #[must_use]
    pub fn launch_arguments<I, S>(mut self, arguments: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.launch_arguments
            .extend(arguments.into_iter().map(Into::into));
        self
    }

    /// Open the app against a server that is already running, such as the PHP application during
    /// a migration. The caller owns the server. The same steps then run against either backend.
    ///
    /// # Panics
    ///
    /// Panics when the URL isn't HTTP(S), or the phone or the app can't start.
    pub async fn connect(&self, base_url: &str) -> Mobile<()> {
        self.connect_to(base_url, None).await
    }

    /// Like [`connect`](Self::connect), for a pool of servers that tells tests apart by the
    /// `X-Laravel-Test-Case` header: every request of the app carries `id`.
    ///
    /// # Panics
    ///
    /// Panics when the identifier isn't valid, and as [`connect`](Self::connect) does.
    pub async fn connect_case(&self, base_url: &str, id: &str) -> Mobile<()> {
        assert!(valid_case(id), "invalid case identifier");
        let case = HeaderValue::from_str(id).expect("a valid case identifier is a header value");
        self.connect_to(base_url, Some(case)).await
    }

    async fn connect_to(&self, base_url: &str, case: Option<HeaderValue>) -> Mobile<()> {
        let url = Browse::normalize_url(base_url);
        self.open(PathBuf::new(), Backend { url, case }, ()).await
    }

    async fn open<S>(&self, base: PathBuf, backend: Backend, server: S) -> Mobile<S> {
        let app = self.clone();
        let opened = driver::run(async move { app.start(&base, backend).await })
            .await
            .unwrap_or_else(|error| panic!("couldn't open the app: {error}"));
        Mobile { opened, server }
    }

    async fn start(&self, base: &Path, backend: Backend) -> Result<Opened, String> {
        let path = base.join(&self.path);
        if !path.exists() {
            return Err(format!(
                "there's no app at {}; build it first",
                path.display()
            ));
        }
        let executable = self
            .agent_device
            .clone()
            .or_else(|| std::env::var_os(agent::VARIABLE).map(PathBuf::from))
            .unwrap_or_else(|| "agent-device".into());
        let opened = match self.platform {
            Platform::Ios => self.start_ios(executable, &path, backend).await?,
            Platform::Android => self.start_android(executable, &path, backend).await?,
        };
        opened
            .agent
            .open(&opened.bundle, &opened.launch_arguments)
            .await?;
        Ok(opened)
    }

    async fn start_ios(
        &self,
        executable: PathBuf,
        path: &Path,
        backend: Backend,
    ) -> Result<Opened, String> {
        let bundle = simulator::bundle_id(path).await?;
        let simulator = Simulator::find(&self.device).await?;
        // Simulators share the ports of the Mac. Always the port first, so two tests can't wait
        // for each other.
        let turns = vec![
            turn(&format!("port-{}", self.api_port)).await?,
            turn(&simulator.udid).await?,
        ];
        let api = ApiPort::serve(self.api_port, backend).await?;
        simulator.boot().await?;
        simulator.install_clean(path, &bundle).await?;
        Ok(Opened {
            agent: Agent {
                executable,
                phone: Phone::Simulator(simulator),
            },
            bundle,
            launch_arguments: self.launch_arguments.clone(),
            _api: api,
            _turns: turns,
        })
    }

    async fn start_android(
        &self,
        executable: PathBuf,
        path: &Path,
        backend: Backend,
    ) -> Result<Opened, String> {
        let turns = vec![turn(&self.device).await?];
        // Each emulator has ports of its own, so several can have the API on the same one.
        let api = ApiPort::serve(0, backend).await?;
        let port = api.port;
        let emulator = Emulator {
            serial: Agent::boot(&executable, &self.device).await?,
            api_port: self.api_port,
        };
        let agent = Agent {
            executable,
            phone: Phone::Emulator(emulator.clone()),
        };
        let package = agent.install(path).await?;
        // From here on, dropping it stops the app.
        let opened = Opened {
            agent,
            bundle: package,
            launch_arguments: self.launch_arguments.clone(),
            _api: api,
            _turns: turns,
        };
        emulator.clear(&opened.bundle).await?;
        emulator.reach(port).await?;
        Ok(opened)
    }
}

/// Open a [`MobileApp`] against the test's own application.
pub trait OpensMobileApp {
    /// Serve the application for this test and open the app, newly installed, against it. What
    /// the app requests goes through the test's fakes, clock and transaction.
    ///
    /// ```no_run
    /// # use std::sync::LazyLock;
    /// # use laravel::testing::prelude::*;
    /// # use laravel_browser::{MobileApp, OpensMobileApp};
    /// # static APP: LazyLock<MobileApp> = LazyLock::new(|| MobileApp::ios("Shop.app", "shop-tests"));
    /// #[laravel::test]
    /// async fn an_invoice_is_uploaded(app: Application) -> laravel::Result<()> {
    ///     let disk = laravel::storage::fake("s3")?;
    ///
    ///     let mobile = app.mobile(&APP).await;
    ///     mobile.fill("#name", "invoice.pdf").await;
    ///     mobile.press("Upload").await;
    ///     mobile.assert_see("Uploaded").await;
    ///
    ///     disk.assert_exists("invoices/invoice.pdf").await;
    ///     Ok(())
    /// }
    /// ```
    ///
    /// # Panics
    ///
    /// Panics when the phone or the app can't start.
    fn mobile(&self, app: &MobileApp) -> impl Future<Output = Mobile>;
}

impl OpensMobileApp for Application {
    async fn mobile(&self, app: &MobileApp) -> Mobile {
        let server = TestServer::start(self).await;
        let backend = Backend {
            url: server.url(),
            case: None,
        };
        app.open(self.config().app.base_path.clone(), backend, server)
            .await
    }
}

/// One test's turn with a [`MobileApp`]. Its actions and assertions are named as those of
/// [`Page`](crate::Page) and wait too, so a test reads the same for the web and for the app.
///
/// An element is named by its `testID`, as `#login-button`, or by its text, as `text=Log in`.
/// Those that need more to be told apart come from the `get_by` methods, which give a
/// [`MobileLocator`].
///
/// Dropping it, or [`close`](Self::close), stops the app and lets the next test in.
#[derive(Debug)]
pub struct Mobile<S = TestServer> {
    // Dropped in this order: the app stops before the server it talks to.
    opened: Opened,
    server: S,
}

#[derive(Debug)]
struct Opened {
    agent: Agent,
    bundle: String,
    launch_arguments: Vec<String>,
    _api: ApiPort,
    _turns: Vec<File>,
}

impl Drop for Opened {
    fn drop(&mut self) {
        self.agent.close();
        match &self.agent.phone {
            Phone::Simulator(simulator) => simulator.terminate(&self.bundle),
            Phone::Emulator(emulator) => emulator.terminate(&self.bundle),
        }
    }
}

impl Mobile {
    /// The application's server for this test, to read its URL or take what it reported.
    pub const fn server(&self) -> &TestServer {
        &self.server
    }
}

impl<S> Mobile<S> {
    /// Tap the element `selector` names.
    ///
    /// # Panics
    ///
    /// Panics when the element isn't there, still and uncovered within ten seconds.
    pub async fn click(&self, selector: &str) -> &Self {
        self.locator(selector).click().await;
        self
    }

    /// Tap the button or link whose text contains `text`, or else what shows that text.
    ///
    /// # Panics
    ///
    /// Panics when the element isn't there, still and uncovered within ten seconds.
    pub async fn press(&self, text: &str) -> &Self {
        self.by(By::Button(text.to_owned())).click().await;
        self
    }

    /// Type `value` into the field `selector` names, replacing its content.
    ///
    /// # Panics
    ///
    /// Panics when the field isn't there, still and uncovered within ten seconds.
    pub async fn fill(&self, selector: &str, value: &str) -> &Self {
        self.locator(selector).fill(value).await;
        self
    }

    /// Wait until the screen shows `text`.
    ///
    /// # Panics
    ///
    /// Panics when the screen doesn't show it within five seconds.
    pub async fn assert_see(&self, text: &str) -> &Self {
        self.until_shown("assert_see", text, true).await
    }

    /// Wait until the screen no longer shows `text`.
    ///
    /// # Panics
    ///
    /// Panics when the screen still shows it after five seconds.
    pub async fn assert_dont_see(&self, text: &str) -> &Self {
        self.until_shown("assert_dont_see", text, false).await
    }

    /// The text of the element `selector` names, or the content of a field.
    ///
    /// # Panics
    ///
    /// Panics when the element isn't there within ten seconds.
    pub async fn text(&self, selector: &str) -> String {
        self.locator(selector).text().await
    }

    /// The element `selector` names.
    ///
    /// # Panics
    ///
    /// Panics when `selector` is neither a `testID` nor a text.
    pub fn locator(&self, selector: &str) -> MobileLocator<'_> {
        match By::parse(selector) {
            Ok(by) => self.by(by),
            Err(error) => panic!("{selector:?} isn't valid: {error}"),
        }
    }

    /// The element with this `testID`.
    pub fn get_by_test_id(&self, id: impl Into<TextPattern>) -> MobileLocator<'_> {
        self.by(By::TestId(id.into()))
    }

    /// The element with only this text.
    pub fn get_by_text(&self, text: impl Into<TextPattern>) -> MobileLocator<'_> {
        self.by(By::Text(text.into()))
    }

    /// The element with this accessibility label.
    pub fn get_by_label(&self, label: impl Into<TextPattern>) -> MobileLocator<'_> {
        self.by(By::Label(label.into()))
    }

    /// The field with this placeholder.
    pub fn get_by_placeholder(&self, text: impl Into<TextPattern>) -> MobileLocator<'_> {
        self.by(By::Placeholder(text.into()))
    }

    /// The element with this value, such as a field with this content.
    pub fn get_by_value(&self, value: impl Into<TextPattern>) -> MobileLocator<'_> {
        self.by(By::Value(value.into()))
    }

    /// The elements of this kind, such as `button`, `textbox`, `switch` or `scroll-view`.
    pub fn get_by_role(&self, role: &str) -> MobileLocator<'_> {
        self.by(By::Role(role.to_owned()))
    }

    const fn agent(&self) -> &Agent {
        &self.opened.agent
    }

    fn by(&self, by: By) -> MobileLocator<'_> {
        MobileLocator::new(self.agent(), by)
    }

    /// Press the keyboard's return key, as to send a form or a search.
    ///
    /// # Panics
    ///
    /// Panics when the key can't be pressed.
    pub async fn press_enter(&self) -> &Self {
        self.agent_device(&["keyboard", "enter"]).await;
        self
    }

    /// Scroll the screen until it shows `locator`, for up to thirty seconds or its own
    /// [`timeout`](MobileLocator::timeout).
    ///
    /// # Panics
    ///
    /// Panics when it doesn't show up in time.
    pub async fn scroll_until_visible(
        &self,
        locator: &MobileLocator<'_>,
        direction: Direction,
    ) -> &Self {
        let agent = self.agent().clone();
        let steps = locator.steps().to_vec();
        let timeout = locator.own_timeout().unwrap_or(SCROLL_TIMEOUT);
        let result = driver::run(async move {
            let deadline = Instant::now() + timeout;
            loop {
                let screen = agent.screen().await?;
                match screen.find_all(&steps).len() {
                    0 if Instant::now() < deadline => {
                        agent.run(&["scroll", direction.name()]).await?;
                    }
                    1 => return Ok(()),
                    found => {
                        return Err(format!(
                            "{found} elements match. On the screen:\n{}",
                            screen.describe()
                        ));
                    }
                }
            }
        })
        .await;
        locator.expect("scroll_until_visible", result);
        self
    }

    /// Stop the app and launch it again, with the data it has saved.
    ///
    /// # Panics
    ///
    /// Panics when the app can't start.
    pub async fn restart(&self) -> &Self {
        let agent = self.agent().clone();
        let bundle = self.opened.bundle.clone();
        let arguments = self.opened.launch_arguments.clone();
        let result = driver::run(async move { agent.open(&bundle, &arguments).await }).await;
        result.unwrap_or_else(|error| panic!("couldn't restart the app: {error}"));
        self
    }

    /// Run any other [`agent-device`](https://agent-device.dev) command on the app, such as
    /// `["back"]`, `["keyboard", "dismiss"]` or `["swipe", "200", "600", "200", "200"]`, and return the data it answers with.
    ///
    /// # Panics
    ///
    /// Panics when the command fails.
    pub async fn agent_device(&self, command: &[&str]) -> Value {
        let agent = self.agent().clone();
        let owned: Vec<String> = command.iter().map(|&part| part.to_owned()).collect();
        let result = driver::run(async move {
            let command: Vec<&str> = owned.iter().map(String::as_str).collect();
            agent.run(&command).await
        })
        .await;
        result.unwrap_or_else(|error| fail("agent_device", &command.join(" "), &error))
    }

    /// Stop the app and let the next test in, before releasing the test's server.
    pub async fn close(self) {
        let Self { opened, server } = self;
        // Stopping the app waits for other programs. Away from the test's thread, so a server
        // running on it can still answer the app.
        let _ = driver::handle().spawn_blocking(move || drop(opened)).await;
        drop(server);
    }

    async fn until_shown(&self, action: &str, text: &str, shown: bool) -> &Self {
        let agent = self.agent().clone();
        let expected = TextPattern::from(text);
        let result = driver::run(async move {
            wait(&agent, ASSERTION_TIMEOUT, |screen| {
                if screen.shows(&expected) == shown {
                    Ok(())
                } else if shown {
                    Err("the screen doesn't show it".to_owned())
                } else {
                    Err("the screen still shows it".to_owned())
                }
            })
            .await
        })
        .await;
        if let Err(error) = result {
            fail(action, text, &error);
        }
        self
    }
}

/// Where to look for what the screen doesn't show yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Further up.
    Up,
    /// Further down.
    Down,
    /// Further left.
    Left,
    /// Further right.
    Right,
}

impl Direction {
    const fn name(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// Read the screen until `check` accepts it.
async fn wait<T>(
    agent: &Agent,
    timeout: Duration,
    mut check: impl FnMut(&Screen) -> Result<T, String>,
) -> Result<T, String> {
    // Reading the screen for the first time can take longer than the whole wait.
    let mut screen = agent.screen().await?;
    let deadline = Instant::now() + timeout;
    loop {
        match check(&screen) {
            Ok(found) => return Ok(found),
            Err(reason) if Instant::now() >= deadline => {
                return Err(format!(
                    "{reason} after {timeout:?}. On the screen:\n{}",
                    screen.describe()
                ));
            }
            Err(_) => tokio::time::sleep(POLL_INTERVAL).await,
        }
        screen = agent.screen().await?;
    }
}

/// Wait for this machine's other tests to be done with `name`, until the file drops.
async fn turn(name: &str) -> Result<File, String> {
    let name = format!("laravel-browser-mobile-{name}.lock");
    let file = machine::open_shared(&name)
        .map_err(|error| format!("couldn't open {name} in the temporary directory: {error}"))?;
    let deadline = Instant::now() + TURN_TIMEOUT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                tokio::time::sleep(TURN_INTERVAL).await;
            }
            Err(TryLockError::WouldBlock) => {
                return Err(format!(
                    "another test still had the phone after {TURN_TIMEOUT:?}; a test must close the app before it opens it again"
                ));
            }
            Err(TryLockError::Error(error)) => {
                return Err(format!("couldn't lock {name}: {error}"));
            }
        }
    }
}

fn fail(action: &str, target: &str, error: &str) -> ! {
    panic!("{action}({target:?}) failed in the app: {error}");
}
