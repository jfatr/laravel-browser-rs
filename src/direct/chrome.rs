use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, PipeReader, PipeWriter, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::Error;
use super::context::{Context, ContextOptions};
use super::tab::Tab;

/// The switches Playwright 1.65 starts Chromium with, so both engines run the same browser.
const SWITCHES: &[&str] = &[
    "--disable-field-trial-config",
    "--disable-background-networking",
    "--disable-background-timer-throttling",
    "--disable-backgrounding-occluded-windows",
    "--disable-back-forward-cache",
    "--disable-breakpad",
    "--disable-component-extensions-with-background-pages",
    "--disable-component-update",
    "--no-default-browser-check",
    "--disable-default-apps",
    "--disable-dev-shm-usage",
    "--disable-extensions",
    "--disable-features=AvoidUnnecessaryBeforeUnloadCheckSync,DestroyProfileOnBrowserClose,HttpsUpgrades,HttpsFirstBalancedModeAutoEnable,LensOverlay,MediaRouter,PaintHolding,ThirdPartyStoragePartitioning,AvoidCorsURLLoaderRestartOnRedirect,TcpPortRandomizationWin,OptimizationHints,NetworkTimeServiceQuerying,AimEnabled,PreconnectToSearch",
    "--enable-features=CDPScreenshotNewSurface,SkipListAccountsWithoutGaiaCookies",
    "--allow-pre-commit-input",
    "--disable-hang-monitor",
    "--disable-ipc-flooding-protection",
    "--disable-popup-blocking",
    "--disable-prompt-on-repost",
    "--disable-renderer-backgrounding",
    "--force-color-profile=srgb",
    "--metrics-recording-only",
    "--no-first-run",
    "--password-store=basic",
    "--use-mock-keychain",
    "--no-service-autorun",
    "--disable-search-engine-choice-screen",
    "--unsafely-disable-devtools-self-xss-warnings",
    "--enable-unsafe-swiftshader",
    "--disable-stack-profiler",
    "--disable-infobars",
    "--disable-sync",
    "--headless",
    "--hide-scrollbars",
    "--mute-audio",
    "--blink-settings=primaryHoverType=2,availableHoverTypes=2,primaryPointerType=4,availablePointerTypes=4",
    // As Playwright's default, for containers without user namespaces.
    "--no-sandbox",
    "--remote-debugging-pipe",
    "--no-startup-window",
];

/// Moves the pipes to the descriptors 3 and 4 that Chrome reads and writes, which `Command` can't do
/// without unsafe code. The shell stays to delete the profile, however this process ends: Chrome
/// quits when its pipe closes.
const START: &str = r#"
profile=$(mktemp -d "${TMPDIR:-/tmp}/laravel-direct-XXXXXX") || exit 1
trap '' INT TERM HUP
"$0" "$@" "--user-data-dir=$profile" 3<&0 4>&1 0</dev/null 1>/dev/null
rm -rf -- "$profile"
"#;

/// How to start Chrome.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct LaunchOptions {
    /// The browser to run instead of the one [`find_chrome`] finds.
    pub executable: Option<PathBuf>,
    /// Switches to add.
    pub args: Vec<String>,
}

/// A Chrome this process started. It quits when the last handle to it goes, or with the process.
#[derive(Debug, Clone)]
pub struct Browser {
    pub(super) chrome: Arc<Chrome>,
}

impl Browser {
    /// Start Chrome.
    pub fn launch(options: &LaunchOptions) -> Result<Self, Error> {
        let executable = match &options.executable {
            Some(executable) => executable.clone(),
            None => find_chrome()?,
        };
        let pipes = Chrome::start(&executable, &options.args).map_err(|error| {
            Error::Chrome(format!("couldn't start {}: {error}", executable.display()))
        })?;
        Ok(Self { chrome: pipes })
    }

    /// The process's Chrome, started on first use and again if it stopped.
    pub fn shared() -> Result<Self, Error> {
        static SHARED: Mutex<Option<Browser>> = Mutex::new(None);
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        match &*shared {
            Some(browser) if !browser.chrome.has_quit() => Ok(browser.clone()),
            _ => Ok(shared
                .insert(Self::launch(&LaunchOptions::default())?)
                .clone()),
        }
    }

    /// Whether it still runs.
    pub fn is_running(&self) -> bool {
        !self.chrome.has_quit()
    }

    /// The browser's name and version, such as `HeadlessChrome/159.0.8154.112`.
    pub async fn version(&self) -> Result<String, Error> {
        let version = self
            .chrome
            .call(None, "Browser.getVersion", json!({}))
            .await?;
        Ok(version["product"].as_str().unwrap_or_default().to_owned())
    }

    /// Open a context of its own, with one tab: no cookies or storage from any other.
    pub async fn context(&self, base_url: &str) -> Result<Context, Error> {
        self.context_with(base_url, ContextOptions::default()).await
    }

    /// [`Browser::context`] with other settings.
    pub async fn context_with(
        &self,
        base_url: &str,
        options: ContextOptions,
    ) -> Result<Context, Error> {
        Context::open(self.clone(), base_url, options).await
    }

    /// How many commands were sent to Chrome so far.
    pub fn commands_sent(&self) -> u64 {
        self.chrome.last_id.load(Ordering::Relaxed)
    }
}

/// The browser to run: `LARAVEL_BROWSER_CHROME`, or the newest headless shell that Playwright installed.
pub fn find_chrome() -> Result<PathBuf, Error> {
    if let Some(path) = std::env::var_os("LARAVEL_BROWSER_CHROME").filter(|path| !path.is_empty()) {
        return Ok(path.into());
    }
    let browsers = std::env::var_os("PLAYWRIGHT_BROWSERS_PATH")
        .map(PathBuf::from)
        .or_else(|| {
            let home = PathBuf::from(std::env::var_os("HOME")?);
            Some(home.join(if cfg!(target_os = "macos") {
                "Library/Caches/ms-playwright"
            } else {
                ".cache/ms-playwright"
            }))
        })
        .unwrap_or_default();
    newest_shell(&browsers).ok_or_else(|| {
        Error::Chrome(format!(
            "no Chrome headless shell in {}; install one or set LARAVEL_BROWSER_CHROME to its path",
            browsers.display()
        ))
    })
}

fn newest_shell(browsers: &Path) -> Option<PathBuf> {
    let mut found: Vec<(u32, PathBuf)> = std::fs::read_dir(browsers)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let revision = name
                .to_str()?
                .strip_prefix("chromium_headless_shell-")?
                .parse()
                .ok()?;
            let shell = std::fs::read_dir(entry.path())
                .ok()?
                .flatten()
                .map(|build| build.path().join("chrome-headless-shell"))
                .find(|shell| shell.is_file())?;
            Some((revision, shell))
        })
        .collect();
    found.sort();
    found.pop().map(|(_, shell)| shell)
}

type Reply = Result<Value, Error>;

#[derive(Debug)]
struct Pending {
    method: &'static str,
    session: Option<String>,
    sender: oneshot::Sender<Reply>,
}

#[derive(Debug, Default)]
struct Routes {
    replies: HashMap<u64, Pending>,
    tabs: HashMap<String, Arc<Tab>>,
}

#[derive(Debug)]
pub(super) struct Chrome {
    commands: Mutex<Option<PipeWriter>>,
    routes: Mutex<Routes>,
    last_id: AtomicU64,
    has_quit: Arc<AtomicBool>,
}

impl Chrome {
    fn start(executable: &Path, args: &[String]) -> std::io::Result<Arc<Self>> {
        let (input, commands) = std::io::pipe()?;
        let (events, output) = std::io::pipe()?;
        let child = Command::new("/bin/sh")
            .args(["-c", START])
            .arg(executable)
            .args(SWITCHES)
            .args(args)
            .stdin(input)
            .stdout(output)
            .stderr(Stdio::null())
            .spawn()?;
        let chrome = Arc::new(Self {
            commands: Mutex::new(Some(commands)),
            routes: Mutex::default(),
            last_id: AtomicU64::new(0),
            has_quit: Arc::default(),
        });
        // The reader holds no strong handle: Chrome quits when the last user of it goes.
        let reader = Arc::downgrade(&chrome);
        let has_quit = Arc::clone(&chrome.has_quit);
        std::thread::Builder::new()
            .name("chrome-pipe".into())
            .spawn(move || read(&reader, &has_quit, events, child))?;
        Ok(chrome)
    }

    fn routes(&self) -> MutexGuard<'_, Routes> {
        self.routes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn has_quit(&self) -> bool {
        self.has_quit.load(Ordering::Acquire)
    }

    pub(super) fn add_tab(&self, session: &str, tab: Arc<Tab>) {
        self.routes().tabs.insert(session.to_owned(), tab);
    }

    pub(super) fn remove_tab(&self, session: &str) {
        self.routes().tabs.remove(session);
    }

    /// Write a command. Chrome runs those of one session in the order they were written, so several
    /// can go out before the first reply is awaited.
    pub(super) fn send(
        &self,
        session: Option<&str>,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Reply> + Send + use<> {
        let id = self.last_id.fetch_add(1, Ordering::Relaxed) + 1;
        let mut message = json!({ "id": id, "method": method, "params": params });
        if let Some(session) = session {
            message["sessionId"] = session.into();
        }
        let mut message = message.to_string().into_bytes();
        message.push(0);

        let (sender, receiver) = oneshot::channel();
        self.routes().replies.insert(
            id,
            Pending {
                method,
                session: session.map(str::to_owned),
                sender,
            },
        );
        let written = match &mut *self.commands.lock().unwrap_or_else(PoisonError::into_inner) {
            Some(commands) => commands.write_all(&message).is_ok(),
            None => false,
        };
        // Quitting drops every pending reply, which may have happened before this one was added.
        if !written || self.has_quit() {
            self.routes().replies.remove(&id);
        }
        async move {
            receiver
                .await
                .unwrap_or_else(|_| Err(Error::Chrome("Chrome quit".into())))
        }
    }

    pub(super) async fn call(
        &self,
        session: Option<&str>,
        method: &'static str,
        params: Value,
    ) -> Reply {
        self.send(session, method, params).await
    }

    fn receive(&self, mut message: Value) {
        if let Some(id) = message["id"].as_u64() {
            let pending = self.routes().replies.remove(&id);
            if let Some(Pending { method, sender, .. }) = pending {
                let _ = sender.send(match message["error"]["message"].as_str() {
                    Some(error) => Err(Error::Protocol {
                        method,
                        message: error.to_owned(),
                    }),
                    None => Ok(message["result"].take()),
                });
            }
            return;
        }
        let Some(event) = message["method"].as_str() else {
            return;
        };
        let Some(session) = message["sessionId"].as_str() else {
            if event == "Target.detachedFromTarget"
                && let Some(session) = message["params"]["sessionId"].as_str()
            {
                self.end_session(session, "it was closed");
            }
            return;
        };
        let tab = self.routes().tabs.get(session).cloned();
        let Some(tab) = tab else {
            return;
        };
        match event {
            // Playwright dismisses the dialogs that nobody listens to.
            "Page.javascriptDialogOpening" => {
                let accept = message["params"]["type"] == "beforeunload";
                drop(self.send(
                    Some(session),
                    "Page.handleJavaScriptDialog",
                    json!({ "accept": accept }),
                ));
            }
            // Only the tabs that read and write the storage of an origin ask for this.
            "Fetch.requestPaused" => drop(self.send(
                Some(session),
                "Fetch.fulfillRequest",
                json!({
                    "requestId": message["params"]["requestId"], "responseCode": 200,
                    "responseHeaders": [{ "name": "Content-Type", "value": "text/html" }],
                    // <html></html>
                    "body": "PGh0bWw+PC9odG1sPg==",
                }),
            )),
            "Inspector.targetCrashed" => self.end_session(session, "it crashed"),
            _ => tab.receive(event, &message["params"]),
        }
    }

    fn end_session(&self, session: &str, reason: &str) {
        let (tab, replies) = {
            let mut routes = self.routes();
            let tab = routes.tabs.remove(session);
            let ids: Vec<u64> = routes
                .replies
                .iter()
                .filter(|(_, pending)| pending.session.as_deref() == Some(session))
                .map(|(id, _)| *id)
                .collect();
            let replies: Vec<Pending> = ids
                .iter()
                .filter_map(|id| routes.replies.remove(id))
                .collect();
            (tab, replies)
        };
        if let Some(tab) = tab {
            tab.close(reason);
        }
        for pending in replies {
            let _ = pending.sender.send(Err(Error::Closed(reason.to_owned())));
        }
    }
}

fn read(
    chrome: &std::sync::Weak<Chrome>,
    has_quit: &AtomicBool,
    events: PipeReader,
    mut child: Child,
) {
    let mut events = BufReader::with_capacity(64 * 1024, events);
    let mut message = Vec::new();
    while events
        .read_until(0, &mut message)
        .is_ok_and(|length| length > 0)
    {
        message.pop();
        let Some(chrome) = chrome.upgrade() else {
            break;
        };
        if let Ok(message) = serde_json::from_slice(&message) {
            chrome.receive(message);
        }
        message.clear();
    }
    has_quit.store(true, Ordering::Release);
    if let Some(chrome) = chrome.upgrade() {
        let Routes { replies, tabs } = std::mem::take(&mut *chrome.routes());
        drop(replies);
        for tab in tabs.into_values() {
            tab.close("Chrome quit");
        }
    }
    // Chrome sees its pipe end and quits; the shell then deletes the profile.
    drop(events);
    let _ = child.wait();
}
