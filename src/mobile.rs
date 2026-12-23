use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::http::HeaderValue;
use laravel::Application;
use serde_json::Value;
use tokio::time::{Instant, timeout_at};

use self::agent::{Agent, Phone, Turns};
use self::api_port::{ApiPort, Backend};
use self::emulator::Emulator;
use self::locator::MobileLocator;
use self::pattern::TextPattern;
use self::screen::{By, Screen};
use self::simulator::Simulators;
use self::turn::{Turn, say};
use crate::browse::valid_case;
use crate::{Browse, TestServer, driver};

mod agent;
mod api_port;
mod emulator;
pub(crate) mod locator;
pub(crate) mod pattern;
pub(crate) mod screen;
#[cfg(all(test, unix))]
mod script;
mod simulator;
mod turn;

const DEFAULT_API_PORT: u16 = 9898;
const ACTION_TIMEOUT: Duration = Duration::from_secs(10);
const ASSERTION_TIMEOUT: Duration = Duration::from_secs(5);
const SCROLL_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// The first command on a Mac builds the program Apple requires to touch the screen.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// How long each of the two ways to stop the app can take.
const STOP_TIMEOUT: Duration = Duration::from_secs(30);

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
    /// on the simulator with this UDID, or with this name when it's the only one.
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
        let mut opened = driver::run_while_awaited(async move { app.start(&base, backend).await })
            .await
            .unwrap_or_else(|error| panic!("couldn't open the app: {error}"));
        opened.in_test = true;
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
        let mut opened = match self.platform {
            Platform::Ios => self.prepare_ios(executable, &path, backend).await?,
            Platform::Android => self.prepare_android(executable, &path, backend).await?,
        };
        let Err(error) = opened.launch().await else {
            return Ok(opened);
        };
        Err(match opened.stop().await {
            Ok(()) => error,
            Err(stopping) => format!("{error}; and then the app couldn't be stopped: {stopping}"),
        })
    }

    async fn prepare_ios(
        &self,
        executable: PathBuf,
        path: &Path,
        backend: Backend,
    ) -> Result<Opened, String> {
        let bundle = simulator::bundle_id(path).await?;
        // Simulators share the ports of the Mac. Always the port first, and then one simulator
        // at a time, so two tests can't wait for each other.
        let port = self.api_port;
        let port_turn =
            Turn::take(&format!("port-{port}"), &format!("port {port} for its API")).await?;
        let simulator = Simulators::list().await?.pick(&self.device)?;
        stop_left_on_ios(&executable, &port_turn).await?;
        let udid = &simulator.udid;
        let phone_turn = Turn::take(udid, &format!("the simulator {udid}")).await?;
        simulator.boot().await?;
        simulator.install_clean(path, &bundle).await?;
        let api = ApiPort::serve(port, backend).await?;
        let agent = Agent {
            executable,
            phone: Phone::Simulator(simulator),
            bundle,
            turns: Arc::new(Turns {
                noted: port_turn,
                _other: phone_turn,
            }),
        };
        Ok(Opened::new(agent, self.launch_arguments.clone(), api))
    }

    async fn prepare_android(
        &self,
        executable: PathBuf,
        path: &Path,
        backend: Backend,
    ) -> Result<Opened, String> {
        let name = &self.device;
        let name_turn =
            Turn::take(&format!("name-{name}"), &format!("the emulator `{name}`")).await?;
        let serial = Agent::boot(&executable, name).await?;
        // The same emulator can also be named by its serial number.
        let phone_turn = Turn::take(
            &format!("serial-{serial}"),
            &format!("the emulator {serial}"),
        )
        .await?;
        let phone = Phone::Emulator(Emulator::new(emulator::adb(), serial, self.api_port));
        stop_left_on_android(&executable, &phone, &phone_turn).await?;
        let mut agent = Agent {
            executable,
            phone,
            bundle: String::new(),
            turns: Arc::new(Turns {
                noted: phone_turn,
                _other: name_turn,
            }),
        };
        agent.bundle = agent.install(path).await?;
        // Each emulator has ports of its own, so several can have the API on the same one.
        let api = ApiPort::serve(0, backend).await?;
        Ok(Opened::new(agent, self.launch_arguments.clone(), api))
    }
}

/// Stop the app that a killed test left with this port. It would keep calling its API, and reach
/// the next test.
async fn stop_left_on_ios(executable: &Path, port: &Turn) -> Result<(), String> {
    let Some(note) = port.note()? else {
        return Ok(());
    };
    if let Some((udid, bundle)) = note.split_once(' ') {
        let _turn = Turn::take(udid, &format!("the simulator {udid}")).await?;
        // A test may have used it, or someone shut it down, during the wait.
        if Simulators::list().await?.is_booted(udid) {
            let phone = Phone::Simulator(simulator::Simulator {
                udid: udid.to_owned(),
            });
            let left = |error| {
                format!(
                    "an app that a test left running couldn't be stopped: {error}; run `xcrun simctl shutdown {udid}`"
                )
            };
            // First what the driver may still be doing for that test, such as launching the app.
            agent::end_session(executable, &phone).await.map_err(left)?;
            phone.terminate(bundle).await.map_err(left)?;
        }
    }
    port.erase()
}

/// Like [`stop_left_on_ios`], for the app noted with this emulator.
async fn stop_left_on_android(executable: &Path, phone: &Phone, turn: &Turn) -> Result<(), String> {
    let Phone::Emulator(emulator) = phone else {
        return Ok(());
    };
    let Some(note) = turn.note()? else {
        return Ok(());
    };
    agent::end_session(executable, phone).await?;
    emulator.clean_up(&note).await?;
    turn.erase()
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
    /// Panics when the phone or the app can't start. While another test has the phone it waits,
    /// and says so after ten seconds: a test that opens the app twice must close it first.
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
/// Dropping it, or `close`, stops the app and lets the next test in.
#[derive(Debug)]
pub struct Mobile<S = TestServer> {
    // Dropped in this order: the app stops before the server it talks to.
    opened: Opened,
    server: S,
}

/// The app on the phone, from before it's launched until it's stopped.
#[derive(Debug)]
struct Opened {
    // Dropped in this order: the port is free before the next test gets its turn.
    api: ApiPort,
    agent: Agent,
    launch_arguments: Vec<String>,
    stop_timeout: Duration,
    /// Whether it was tried to its end, well or not.
    stopped: bool,
    /// Whether the test has it, to be told what fails. Until then a task does.
    in_test: bool,
}

impl Opened {
    const fn new(agent: Agent, launch_arguments: Vec<String>, api: ApiPort) -> Self {
        Self {
            api,
            agent,
            launch_arguments,
            stop_timeout: STOP_TIMEOUT,
            stopped: false,
            in_test: false,
        }
    }

    /// Launch the installed app for the first time.
    async fn launch(&mut self) -> Result<(), String> {
        let Agent {
            phone,
            bundle,
            turns,
            ..
        } = &mut self.agent;
        // Noted before the API's port leads anywhere.
        match phone {
            Phone::Simulator(simulator) => {
                turns.noted.write(&format!("{} {bundle}", simulator.udid))?;
            }
            Phone::Emulator(emulator) => {
                emulator.clear(bundle).await?;
                emulator.plan(self.api.port).await?;
                turns.noted.write(&emulator.note(bundle))?;
                emulator.reach().await?;
            }
        }
        self.agent.open(&self.launch_arguments).await
    }

    async fn stop(&mut self) -> Result<(), String> {
        let stopping = stop(self.agent.clone(), self.stop_timeout);
        let result = driver::run_while_awaited(stopping).await;
        // Not before: one that is cut halfway is done again when this drops.
        self.stopped = true;
        result
    }

    /// Stop the app and wait for the answers to what it had sent. Tells apart what failed of
    /// each.
    async fn close(mut self) -> (Result<(), String>, Result<(), String>) {
        let stopped = self.stop().await;
        let answered = driver::run_while_awaited(self.api.close()).await;
        (stopped, answered)
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        if self.stopped {
            return;
        }
        let stopping = stop(self.agent.clone(), self.stop_timeout);
        let in_test = self.in_test;
        // In a thread of its own, as one that runs tasks can't wait for others.
        let stopping = std::thread::spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| error.to_string())
                .and_then(|runtime| runtime.block_on(stopping));
            if let Err(error) = &result
                && !in_test
            {
                say(&format!("couldn't stop the app: {error}"));
            }
            result
        });
        if !in_test {
            return;
        }
        let result = stopping
            .join()
            .unwrap_or_else(|_| Err("stopping it panicked".to_owned()));
        if let Err(error) = result {
            let error = format!("couldn't stop the app: {error}");
            if std::thread::panicking() {
                say(&error);
            } else {
                panic!("{error}");
            }
        }
    }
}

/// End the driver's session, and stop the app whether that worked or not.
async fn stop(agent: Agent, timeout: Duration) -> Result<(), String> {
    let closed = tokio::time::timeout(timeout, agent.close())
        .await
        .unwrap_or_else(|_| Err(format!("agent-device close didn't end within {timeout:?}")));
    let stopped = tokio::time::timeout(timeout, async {
        let stopped = agent.phone.terminate(&agent.bundle).await;
        let let_go = match &agent.phone {
            Phone::Simulator(_) => Ok(()),
            Phone::Emulator(emulator) => emulator.let_go().await,
        };
        both(stopped, let_go)
    })
    .await
    .unwrap_or_else(|_| Err(format!("stopping the app didn't end within {timeout:?}")));
    // What this test couldn't undo, the next one does: also a launch that the driver goes on with.
    match both(closed, stopped) {
        Ok(()) => agent.turns.noted.erase(),
        failed => failed,
    }
}

/// What failed of two things that are done whatever happens to the other.
fn both(first: Result<(), String>, second: Result<(), String>) -> Result<(), String> {
    match (first, second) {
        (Err(first), Err(second)) => Err(format!("{first}; {second}")),
        (first, second) => first.and(second),
    }
}

impl Mobile {
    /// The application's server for this test, to read its URL or take what it reported.
    pub const fn server(&self) -> &TestServer {
        &self.server
    }

    /// Stop the app, wait for the requests it had sent, and let the next test in. Dropping it
    /// doesn't wait for them, so what they report could be missed.
    ///
    /// # Panics
    ///
    /// Panics when the app can't be stopped, when its requests are still running after ten
    /// seconds, such as a long poll, and as [`TestServer::shutdown`] does.
    pub async fn close(self) {
        let (stopped, answered) = self.opened.close().await;
        let keeps_running = answered.is_err();
        let closed = both(stopped, answered);
        // The server panics with what the application reported, which would hide this.
        if let Err(error) = &closed {
            say(&format!("couldn't close the app: {error}"));
        }
        if keeps_running {
            // Its shutdown would wait again for the same requests.
            drop(self.server);
        } else {
            self.server.shutdown().await;
        }
        closed.unwrap_or_else(|error| panic!("couldn't close the app: {error}"));
    }
}

impl Mobile<()> {
    /// Stop the app, wait until the server answers the requests it had sent, and let the next
    /// test in. The server can still be working after it answers, and the errors it has are the
    /// caller's to look at.
    ///
    /// # Panics
    ///
    /// Panics when the app can't be stopped, or a request has no answer after ten seconds, such
    /// as a long poll.
    pub async fn close(self) {
        let (stopped, answered) = self.opened.close().await;
        both(stopped, answered).unwrap_or_else(|error| panic!("couldn't close the app: {error}"));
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
    /// Panics when it doesn't show up in time, or `locator` comes from another phone.
    pub async fn scroll_until_visible(
        &self,
        locator: &MobileLocator<'_>,
        direction: Direction,
    ) -> &Self {
        assert!(
            locator.is_on(self.agent()),
            "scroll_until_visible: {locator} comes from another phone; make it from this one"
        );
        let agent = self.agent().clone();
        let steps = locator.steps().to_vec();
        let timeout = locator.own_timeout().unwrap_or(SCROLL_TIMEOUT);
        let result = driver::run_while_awaited(async move {
            let mut peeked = false;
            // Whether the screen was read again since the last scroll.
            let mut reread = false;
            let found = wait_scrolling(&agent, timeout, |screen| {
                // Scrolling could take away what a cut reading isn't sure of.
                let found = screen.find_all(&steps).map_err(|reason| (reason, None))?;
                match found[..] {
                    [] => {
                        // The element can be in what wasn't read. A second reading like that
                        // scrolls, or a screen that's never read whole would stay where it is.
                        reread = !reread && screen.whole().is_err();
                        let scroll = (!reread).then_some(direction);
                        Err(("0 elements match".to_owned(), scroll))
                    }
                    // One that is still so after scrolling is at the end of the list.
                    [element] if !peeked && screen.is_cut(element, direction) => {
                        peeked = true;
                        reread = false;
                        let reason = "only the edge of the element is in sight";
                        Err((reason.to_owned(), Some(direction)))
                    }
                    [_] => Ok(Ok(())),
                    ref found => Ok(Err(format!(
                        "{} elements match. On the screen:\n{}",
                        found.len(),
                        screen.describe()
                    ))),
                }
            });
            found.await?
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
        let arguments = self.opened.launch_arguments.clone();
        let result = driver::run_while_awaited(async move { agent.open(&arguments).await }).await;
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
        let result = driver::run_while_awaited(async move {
            let command: Vec<&str> = owned.iter().map(String::as_str).collect();
            agent.run(&command).await
        })
        .await;
        result.unwrap_or_else(|error| fail("agent_device", &command.join(" "), &error))
    }

    async fn until_shown(&self, action: &str, text: &str, shown: bool) -> &Self {
        let agent = self.agent().clone();
        let expected = TextPattern::from(text);
        let result = driver::run_while_awaited(async move {
            wait(&agent, ASSERTION_TIMEOUT, |screen| {
                match (screen.shows(&expected), shown) {
                    (true, true) => Ok(()),
                    (false, false) => screen.whole(),
                    (false, true) => Err("the screen doesn't show it".to_owned()),
                    (true, false) => Err("the screen still shows it".to_owned()),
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
    wait_scrolling(agent, timeout, |screen| {
        check(screen).map_err(|reason| (reason, None))
    })
    .await
}

/// Like [`wait`], but `check` also says where to scroll, if anywhere, before the next reading.
async fn wait_scrolling<T>(
    agent: &Agent,
    timeout: Duration,
    mut check: impl FnMut(&Screen) -> Result<T, (String, Option<Direction>)>,
) -> Result<T, String> {
    // Reading the screen for the first time can take longer than the whole wait.
    let mut read = agent.screen().await;
    let deadline = Instant::now() + timeout;
    let mut shown = String::new();
    loop {
        let (reason, scroll) = match read {
            Ok(screen) => match check(&screen) {
                Ok(found) => return Ok(found),
                Err(rejected) => {
                    shown = format!(". On the screen:\n{}", screen.describe());
                    rejected
                }
            },
            Err(failure) if failure.retriable => (failure.message, None),
            Err(failure) => return Err(failure.message),
        };
        let next = async {
            match scroll {
                Some(direction) => {
                    agent.run(&["scroll", direction.name()]).await?;
                }
                None => tokio::time::sleep(POLL_INTERVAL).await,
            }
            agent.screen().await
        };
        read = match timeout_at(deadline, next).await {
            Ok(next) => next,
            Err(_) => return Err(format!("{reason} after {timeout:?}{shown}")),
        };
    }
}

fn fail(action: &str, target: &str, error: &str) -> ! {
    panic!("{action}({target:?}) failed in the app: {error}");
}

#[cfg(all(test, unix))]
mod tests {
    use super::script::Script;
    use super::simulator::Simulator;
    use super::*;

    const SHORT: Duration = Duration::from_secs(1);
    /// A driver that closes, and that reads a screen of the app without anything in it.
    const DRIVER: &str = r#"case "$1" in
    snapshot) echo '{"success": true, "data": {"nodes": [{"bundleId": "com.shop", "kind": "other"}]}}' ;;
    *) echo '{"success": true, "data": {}}' ;;
esac"#;
    const FAILS: &str = r#"echo "{\"success\": false, \"error\": {\"message\": \"$1 broke\"}}""#;

    async fn opened(driver: &Script, adb: &Script, name: &str) -> Opened {
        opened_on("http://127.0.0.1:9".into(), driver, adb, name).await
    }

    async fn opened_on(url: String, driver: &Script, adb: &Script, name: &str) -> Opened {
        let turn = |of: &str| format!("test-{}-{name}-{of}", std::process::id());
        let agent = Agent {
            executable: driver.path(),
            phone: Phone::Emulator(Emulator::new(adb.path(), "emulator-1".into(), 9898)),
            bundle: "com.shop".into(),
            turns: Arc::new(Turns {
                noted: Turn::take(&turn("noted"), name).await.unwrap(),
                _other: Turn::take(&turn("other"), name).await.unwrap(),
            }),
        };
        // This process keeps them open.
        turn::remove(&turn("noted"));
        turn::remove(&turn("other"));
        let api = ApiPort::serve(0, Backend { url, case: None })
            .await
            .unwrap();
        let mut opened = Opened::new(agent, Vec::new(), api);
        opened.in_test = true;
        opened
    }

    fn dropped(opened: Opened) -> Result<(), String> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(opened)))
            .map_err(|panic| *panic.downcast::<String>().unwrap())
    }

    fn stops(adb: &Script) -> usize {
        let calls = adb.calls();
        let stops = calls.iter().filter(|call| call.contains("force-stop"));
        stops.count()
    }

    #[tokio::test]
    async fn an_action_nobody_waits_for_ends() {
        let (driver, adb) = (Script::new(DRIVER), Script::new(""));
        let mobile = Mobile {
            opened: opened(&driver, &adb, "cancelled").await,
            server: (),
        };
        let click = mobile.click("#save");
        assert!(tokio::time::timeout(SHORT, click).await.is_err());
        tokio::time::sleep(SHORT).await;
        let calls = driver.calls();
        assert!(calls[0].starts_with("snapshot"));
        assert_eq!(Arc::strong_count(&mobile.agent().turns), 1);
        tokio::time::sleep(SHORT).await;
        assert_eq!(driver.calls(), calls);
        mobile.close().await;
        assert_eq!(stops(&adb), 1);
    }

    #[tokio::test]
    async fn a_failed_start_tells_its_own_error_first() {
        let (driver, adb) = (Script::new(FAILS), Script::new(""));
        let mut opened = opened(&driver, &adb, "start").await;
        let error = opened.launch().await.unwrap_err();
        assert!(error.contains("open broke"), "{error}");
        let note = opened.agent.turns.noted.note().unwrap().unwrap();
        assert!(note.starts_with("com.shop 9898 tcp:"), "{note}");
        assert!(opened.stop().await.unwrap_err().contains("close broke"));
        // The app was stopped, but the driver may still be launching it.
        assert_eq!(opened.agent.turns.noted.note(), Ok(Some(note)));
        assert_eq!(dropped(opened), Ok(()), "it was tried to its end");
        assert_eq!(stops(&adb), 1);
    }

    #[tokio::test]
    async fn a_session_that_ended_by_itself_closes_well() {
        let driver = Script::new(
            r#"echo '{"success": false, "error": {"code": "SESSION_NOT_FOUND", "message": "It was idle."}}'"#,
        );
        let adb = Script::new("");
        let mut opened = opened(&driver, &adb, "idle").await;
        opened.agent.turns.noted.write("com.shop").unwrap();
        opened.stop().await.unwrap();
        assert_eq!(opened.agent.turns.noted.note(), Ok(None));
        assert_eq!(stops(&adb), 1);
    }

    #[tokio::test]
    async fn what_a_killed_test_left_is_stopped_after_its_session() {
        let adb = Script::new("");
        for (driver, ends) in [(Script::new(FAILS), false), (Script::new(DRIVER), true)] {
            let mut next = opened(&driver, &adb, "left").await;
            next.stopped = true;
            let (agent, turn) = (&next.agent, &next.agent.turns.noted);
            turn.write("com.left").unwrap();
            let left = stop_left_on_android(&agent.executable, &agent.phone, turn).await;
            assert_eq!(left.is_ok(), ends);
            assert_eq!(turn.note().unwrap().is_none(), ends);
            assert_eq!(stops(&adb), usize::from(ends));
        }
    }

    #[tokio::test]
    async fn dropping_an_app_that_cant_be_stopped_fails_the_test() {
        let (driver, adb) = (Script::new(FAILS), Script::new("echo gone >&2; exit 1"));
        let opened = opened(&driver, &adb, "drop").await;
        opened.agent.turns.noted.write("com.shop").unwrap();
        let turns = Arc::clone(&opened.agent.turns);
        let error = dropped(opened).unwrap_err();
        assert!(
            error.contains("close broke") && error.contains("gone"),
            "{error}"
        );
        // The next test will stop it.
        assert_eq!(turns.noted.note().unwrap().as_deref(), Some("com.shop"));
    }

    #[tokio::test]
    async fn a_stop_that_never_ends_fails_and_one_cut_halfway_is_done_again() {
        let (driver, adb) = (Script::new("exec sleep 60"), Script::new(""));
        let mut stuck = opened(&driver, &adb, "stuck").await;
        stuck.stop_timeout = SHORT;
        assert!(stuck.stop().await.unwrap_err().contains("didn't end"));
        assert_eq!(stops(&adb), 1);

        let mut cut = opened(&driver, &adb, "cut").await;
        cut.stop_timeout = SHORT;
        let halfway = tokio::time::timeout(SHORT / 5, cut.stop()).await;
        assert!(halfway.is_err());
        assert_eq!(stops(&adb), 1);
        assert!(dropped(cut).unwrap_err().contains("didn't end"));
        assert_eq!(stops(&adb), 2);
    }

    #[tokio::test]
    #[should_panic(expected = "comes from another phone")]
    async fn scrolling_one_phone_for_an_element_of_another_is_told() {
        let (driver, adb) = (Script::new(DRIVER), Script::new(""));
        let one = Mobile {
            opened: opened(&driver, &adb, "one").await,
            server: (),
        };
        let other = Mobile {
            opened: opened(&driver, &adb, "other").await,
            server: (),
        };
        let locator = other.get_by_text("Save");
        one.scroll_until_visible(&locator, Direction::Down).await;
    }

    #[tokio::test]
    async fn a_reading_that_takes_too_long_ends_with_the_wait() {
        let driver = Script::new(&format!(
            "[ -f \"$0.read\" ] && exec sleep 60\n[ \"$1\" = snapshot ] && : > \"$0.read\"\n{DRIVER}"
        ));
        let adb = Script::new("");
        let mut opened = opened(&driver, &adb, "slow").await;
        opened.stop_timeout = SHORT;
        let started = Instant::now();
        let agent = opened.agent.clone();
        let error = wait(&agent, SHORT, |_| Err::<(), _>("no".to_owned())).await;
        assert!(error.unwrap_err().starts_with("no after 1s"));
        assert!(started.elapsed() < Duration::from_secs(20));
        opened.stop().await.unwrap_err();
    }

    /// A driver whose first reading fails with `error`, and the next ones work.
    fn fails_once(error: &str) -> Script {
        Script::new(&format!(
            "if [ \"$1\" = snapshot ] && [ ! -f \"$0.read\" ]; then\n: > \"$0.read\"\necho '{{\"success\": false, \"error\": {error}}}'\nexit\nfi\n{DRIVER}"
        ))
    }

    #[tokio::test]
    async fn a_reading_is_tried_again_when_the_driver_says_so() {
        let adb = Script::new("");
        let read = async |driver: Script| {
            let mut opened = opened(&driver, &adb, "again").await;
            let read = wait(&opened.agent, SHORT, |_| Ok(())).await;
            opened.stop().await.unwrap();
            read
        };
        let passing = r#"{"message": "The app is busy.", "retriable": true}"#;
        assert_eq!(read(fails_once(passing)).await, Ok(()));
        let final_one = r#"{"message": "No such device."}"#;
        let error = read(fails_once(final_one)).await.unwrap_err();
        assert!(error.contains("No such device.") && !error.contains("after"));

        let always = format!(
            r#"[ "$1" = snapshot ] || {{ echo '{{"success": true}}'; exit; }}
echo '{{"success": false, "error": {passing}}}'"#
        );
        let error = read(Script::new(&always)).await.unwrap_err();
        assert!(
            error.contains("The app is busy.") && error.ends_with("after 1s"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_closed_app_isnt_mistaken_for_what_android_shows_instead() {
        // Another program shows the text the test looks for.
        let driver = Script::new(
            r#"case "$1" in
    snapshot) echo '{"success": true, "data": {"nodes": [{"bundleId": "com.other", "kind": "text", "label": "Photos", "enabled": true, "rect": {"x": 0, "y": 0, "width": 9, "height": 9}}]}}' ;;
    *) echo '{"success": true, "data": {}}' ;;
esac"#,
        );
        let sees = async |adb: &Script| {
            let mut opened = opened(&driver, adb, "closed").await;
            let photos = "Photos".into();
            let sees = wait(&opened.agent, SHORT, |screen| {
                screen.shows(&photos).then_some(()).ok_or(String::new())
            })
            .await;
            opened.stop().await.unwrap();
            sees
        };
        let stopped = Script::new("");
        assert!(sees(&stopped).await.unwrap_err().contains("isn't running"));
        let behind_a_dialog = Script::new(r#"case "$*" in *pidof*) echo 123 ;; esac"#);
        assert_eq!(sees(&behind_a_dialog).await, Ok(()));
        let restarting = Script::new(
            r#"case "$*" in *pidof*) [ -f "$0.asked" ] && echo 123; : > "$0.asked" ;; esac"#,
        );
        assert_eq!(sees(&restarting).await, Ok(()));
    }

    #[tokio::test]
    async fn closing_doesnt_wait_twice_for_a_request_that_never_ends() {
        static ASKED: tokio::sync::Notify = tokio::sync::Notify::const_new();
        async fn forever() -> &'static str {
            ASKED.notify_one();
            std::future::pending().await
        }
        let app = Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_providers(|providers| {
                providers.add(crate::BrowserServiceProvider);
            })
            .with_routing(|routing, _| {
                routing.api(|route: &mut laravel::routing::Router| {
                    route.get("/forever", forever);
                });
            })
            .create();
        assert!(*app.config().server.shutdown_timeout > SHORT * 5);

        let (driver, adb) = (Script::new(DRIVER), Script::new(""));
        let server = TestServer::start(&app).await;
        let mut opened = opened_on(server.url(), &driver, &adb, "forever").await;
        opened.api.close_timeout = SHORT;
        let url = format!("http://127.0.0.1:{}/api/forever", opened.api.port);
        let request = tokio::spawn(crate::loopback::client(None).get(url).send());
        tokio::time::timeout(SHORT * 5, ASKED.notified())
            .await
            .expect("the request didn't arrive");

        let started = Instant::now();
        let closing = Mobile { opened, server }.close();
        let closed = tokio::task::LocalSet::new()
            .run_until(async { tokio::task::spawn_local(closing).await })
            .await;
        let error = *closed
            .unwrap_err()
            .into_panic()
            .downcast::<String>()
            .unwrap();
        assert!(error.contains("still running"), "{error}");
        assert!(started.elapsed() < SHORT * 4);
        request.abort();
    }

    #[tokio::test]
    async fn scrolling_goes_on_while_only_the_edge_of_the_element_is_in_sight() {
        // Each scroll shows more of the element, from nothing on, at the bottom of the screen.
        let driver = Script::new(
            r#"scrolls=$(grep -c ^scroll "$(dirname "$0")/calls")
case "$1:$scrolls" in
    snapshot:0) node='' ;;
    snapshot:*) node=', {"index": 1, "parentIndex": 0, "bundleId": "com.shop", "kind": "text", "label": "Paid", "rect": {"x": 0, "y": '$((800 - scrolls * 5))', "width": 90, "height": '$((scrolls * 5))'}}' ;;
esac
echo '{"success": true, "data": {"nodes": [{"index": 0, "bundleId": "com.shop", "kind": "application", "rect": {"x": 0, "y": 0, "width": 400, "height": 800}}'"$node"']}}'"#,
        );
        let adb = Script::new("");
        let mobile = Mobile {
            opened: opened(&driver, &adb, "edge").await,
            server: (),
        };
        let paid = mobile.get_by_text("Paid");
        mobile.scroll_until_visible(&paid, Direction::Down).await;
        let calls = driver.calls();
        let scrolls = calls.iter().filter(|call| call.starts_with("scroll"));
        assert_eq!(scrolls.count(), 2);
        mobile.close().await;
    }

    #[tokio::test]
    async fn an_element_in_sight_isnt_scrolled_away_by_a_reading_cut_short() {
        let driver = Script::new(
            r#"cut=false
[ "$1" = snapshot ] && [ ! -f "$0.read" ] && : > "$0.read" && cut=true
echo '{"success": true, "data": {"truncated": '$cut', "nodes": [{"index": 0, "bundleId": "com.shop", "kind": "application", "rect": {"x": 0, "y": 0, "width": 400, "height": 800}}, {"index": 1, "parentIndex": 0, "bundleId": "com.shop", "kind": "text", "label": "Paid", "rect": {"x": 0, "y": 40, "width": 90, "height": 30}}]}}'"#,
        );
        let adb = Script::new("");
        let mobile = Mobile {
            opened: opened(&driver, &adb, "cut-short").await,
            server: (),
        };
        let paid = mobile.get_by_text("Paid").first();
        mobile.scroll_until_visible(&paid, Direction::Down).await;
        let calls = driver.calls();
        let count = |command: &str| {
            calls
                .iter()
                .filter(|call| call.starts_with(command))
                .count()
        };
        assert_eq!((count("snapshot"), count("scroll")), (2, 0));
        mobile.close().await;
    }

    #[tokio::test]
    async fn a_reading_cut_short_without_the_element_is_done_again_before_scrolling() {
        // What each reading shows of the element, and whether it's cut.
        for (readings, scrolls) in [
            ("nothing:true all:false", 0),
            ("nothing:true nothing:true all:true", 1),
            ("nothing:true edge:false nothing:true all:false", 1),
        ] {
            let driver = Script::new(&format!(
                r#"set -- "$1" {readings}
shift "$(grep -c ^snapshot "$(dirname "$0")/calls")"
case "$1" in
    all:*) rect='"y": 40, "height": 30' ;;
    edge:*) rect='"y": 797, "height": 3' ;;
    *) rect='' ;;
esac
node=''
[ -z "$rect" ] || node=', {{"index": 1, "parentIndex": 0, "bundleId": "com.shop", "kind": "text", "label": "Paid", "rect": {{"x": 0, "width": 90, '"$rect"'}}}}'
echo '{{"success": true, "data": {{"truncated": '"${{1#*:}}"', "nodes": [{{"index": 0, "bundleId": "com.shop", "kind": "application", "rect": {{"x": 0, "y": 0, "width": 400, "height": 800}}}}'"$node"']}}}}'"#
            ));
            let adb = Script::new("");
            let mobile = Mobile {
                opened: opened(&driver, &adb, "missed").await,
                server: (),
            };
            let paid = mobile.get_by_text("Paid");
            mobile.scroll_until_visible(&paid, Direction::Down).await;
            let calls = driver.calls();
            let count = |command: &str| {
                let calls = calls.iter();
                calls.filter(|call| call.starts_with(command)).count()
            };
            let read = readings.split(' ').count();
            assert_eq!(
                (count("snapshot"), count("scroll")),
                (read, scrolls),
                "{readings}"
            );
            mobile.close().await;
        }
    }

    #[tokio::test]
    async fn behind_a_window_of_ios_only_what_it_shows_is_visible() {
        let driver = Script::new(
            r#"echo '{"success": true, "data": {"nodes": [{"index": 0, "kind": "alert", "label": "Save Password?", "rect": {"x": 0, "y": 0, "width": 400, "height": 800}}, {"index": 1, "parentIndex": 0, "kind": "button", "label": "Not Now", "rect": {"x": 0, "y": 40, "width": 90, "height": 30}}]}}'"#,
        );
        let adb = Script::new("");
        let mut opened = opened(&driver, &adb, "window").await;
        opened.agent.phone = Phone::Simulator(Simulator {
            udid: "none".into(),
        });
        // There's no simulator to stop it in.
        opened.stopped = true;
        let mobile = Mobile { opened, server: () };
        assert!(mobile.get_by_text("Not Now").is_visible().await);
        let home = mobile.get_by_text("Home").timeout(SHORT);
        assert!(!home.is_visible().await);
        let hidden = std::panic::AssertUnwindSafe(home.assert_hidden());
        let error = futures_util::FutureExt::catch_unwind(hidden).await;
        let error = *error.err().unwrap().downcast::<String>().unwrap();
        assert!(error.contains("behind a window of the system"), "{error}");
    }

    #[tokio::test]
    async fn a_thin_element_in_sight_isnt_scrolled_away() {
        let driver = Script::new(
            r#"echo '{"success": true, "data": {"nodes": [{"index": 0, "bundleId": "com.shop", "kind": "application", "rect": {"x": 0, "y": 0, "width": 400, "height": 800}}, {"index": 1, "parentIndex": 0, "bundleId": "com.shop", "kind": "text", "label": "Paid", "rect": {"x": 0, "y": 40, "width": 90, "height": 3}}]}}'"#,
        );
        let adb = Script::new("");
        let mobile = Mobile {
            opened: opened(&driver, &adb, "thin").await,
            server: (),
        };
        let paid = mobile.get_by_text("Paid");
        mobile.scroll_until_visible(&paid, Direction::Down).await;
        assert!(!driver.calls().iter().any(|call| call.starts_with("scroll")));
        mobile.close().await;
    }

    #[tokio::test]
    async fn an_uncertain_tap_counts_when_it_took_the_element_away() {
        // It leads to another screen of the app, stays where it was, or closes the app.
        for (after, arrives) in [
            ("com.shop:Paid", true),
            ("com.shop:Pay", false),
            ("com.home:Photos", false),
        ] {
            let (program, label) = after.split_once(':').unwrap();
            let driver = Script::new(&format!(
                r#"node() {{ echo '{{"success": true, "data": {{"nodes": [{{"bundleId": "'"$1"'", "kind": "button", "label": "'"$2"'", "enabled": true, "hittable": true, "rect": {{"x": 0, "y": 0, "width": 90, "height": 40}}}}]}}}}'; }}
case "$1" in
    press) : > "$0.pressed"; echo '{{"success": false, "error": {{"message": "XCTest recorded a failure while executing tap"}}}}' ;;
    snapshot) if [ -f "$0.pressed" ]; then node {program} {label}; else node com.shop Pay; fi ;;
    *) echo '{{"success": true}}' ;;
esac"#
            ));
            let adb = Script::new("");
            let mobile = Mobile {
                opened: opened(&driver, &adb, "tap").await,
                server: (),
            };
            let pay = mobile.get_by_text("Pay");
            let click = std::panic::AssertUnwindSafe(pay.click());
            let clicked = futures_util::FutureExt::catch_unwind(click).await;
            assert_eq!(clicked.is_ok(), arrives, "{after}");
            mobile.close().await;
        }
    }
}
