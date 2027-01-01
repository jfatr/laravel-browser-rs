use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, PipeReader, PipeWriter, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::Error;
use super::context::{Context, ContextOptions};
use super::tab::{ON_BLOOD, SCRIPT, Setting, Source, Tab};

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
/// quits when its pipe closes, and is killed if it didn't ten seconds after [`Chrome::_alive`] closed,
/// which the shell has as its standard error.
const START: &str = r#"
profile=$(mktemp -d "${TMPDIR:-/tmp}/laravel-direct-XXXXXX") || exit 1
trap '' INT TERM HUP
exec 3<&0 4>&1 0</dev/null 1>/dev/null
"$0" "$@" "--user-data-dir=$profile" 2>/dev/null &
chrome=$!
exec 3<&- 4>&-
{
    read -r _ <&2
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        kill -0 "$chrome" 2>/dev/null || exit
        sleep 1
    done
    kill -KILL "$chrome"
} 2<&2 &
guard=$!
wait "$chrome"
kill -KILL "$guard"
rm -rf -- "$profile"
"#;

/// How Blood Browser begins its own version.
const BLOOD: &str = "blood-browser ";

/// How long Chrome may take to answer what is no step of a page, such as opening a context.
const ANSWER: Duration = Duration::from_secs(30);

/// What Chrome says when a page goes before it answers, and what this says for a frame of another process.
pub(super) const GONE: &str = "Inspected target navigated or closed";

/// How long a setting waits for the workers and the frames in another process that a tab has.
const BUSY: Duration = Duration::from_millis(500);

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
        Self::start(&executable, &options.args, false)
    }

    /// Start [Blood Browser](https://github.com/context-dot-dev/blood-browser) instead, for a quick pass
    /// while tests are being written. It isn't Chrome: a test that passes on it has to pass on Chrome too.
    ///
    /// Nothing looks for it or downloads it: `options` has the path of its executable. The browser says
    /// what it is, and any other one is an error.
    pub async fn launch_blood(options: &LaunchOptions) -> Result<Self, Error> {
        let Some(executable) = &options.executable else {
            return Err(Error::Chrome(
                "Blood Browser needs the path of its executable".into(),
            ));
        };
        let browser = Self::start(executable, &options.args, true)?;
        let version = browser.version().await.map_err(|error| {
            let path = executable.display();
            Error::Chrome(format!("couldn't start Blood Browser at {path}: {error}"))
        })?;
        if version.starts_with(BLOOD) {
            return Ok(browser);
        }
        let path = executable.display();
        Err(Error::Chrome(format!(
            "{path} says that it is {version}, not Blood Browser"
        )))
    }

    fn start(executable: &Path, args: &[String], is_blood: bool) -> Result<Self, Error> {
        let chrome = Chrome::start(executable, args, is_blood).map_err(|error| {
            Error::Chrome(format!("couldn't start {}: {error}", executable.display()))
        })?;
        Ok(Self { chrome })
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

    /// The browser's name and version, such as `HeadlessChrome/159.0.8154.112` or `blood-browser 0.1.12`.
    pub async fn version(&self) -> Result<String, Error> {
        let version = self.chrome.ask("Browser.getVersion", json!({})).await?;
        // Blood gives a version of Chrome as its product, for the clients that look at it.
        let own = version["revision"].as_str();
        let name = own.filter(|own| own.starts_with(BLOOD));
        let name = name.or_else(|| version["product"].as_str());
        Ok(name.unwrap_or_default().to_owned())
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

/// Takes away what a command made, from its answer, in the session that the command was for.
pub(super) type Undo = fn(&Chrome, Option<&str>, &Value);

/// An answer to come. It is never dropped while the routes are locked: that may ask for the state of a tab,
/// which is locked before them.
#[derive(Debug)]
struct Pending {
    method: &'static str,
    session: Option<String>,
    sender: oneshot::Sender<Reply>,
    /// For what the command makes, when nobody takes the answer.
    undo: Option<Undo>,
    /// Who is gone once it came, or once it never will.
    gone: Gone,
}

/// Sessions of a frame that ended. The tab forgets them when this goes.
#[derive(Debug, Default)]
struct Gone(Vec<(String, Arc<Tab>)>);

impl Drop for Gone {
    fn drop(&mut self) {
        for (session, tab) in self.0.drain(..) {
            tab.forget(&session);
        }
    }
}

#[derive(Debug, Default)]
struct Routes {
    replies: HashMap<u64, Pending>,
    tabs: HashMap<String, Arc<Tab>>,
    /// The sessions of the workers of a tab and of its frames in another process.
    children: HashMap<String, Inner>,
}

#[derive(Debug)]
struct Inner {
    tab: Arc<Tab>,
    is_frame: bool,
    /// The frame that it is, or the one that a worker is in.
    frame: String,
    /// The session that said it is there.
    parent: String,
}

impl Routes {
    /// Take away a tab and the sessions of its children, which it gives too.
    fn remove_tab(&mut self, session: &str) -> Option<(Arc<Tab>, Vec<String>)> {
        let tab = self.tabs.remove(session)?;
        let children = (self.children)
            .extract_if(|_, child| Arc::ptr_eq(&child.tab, &tab))
            .map(|(session, _)| session)
            .collect();
        Some((tab, children))
    }

    /// Take away a child session and those that came with it.
    fn remove_child(&mut self, session: &str) -> Vec<(String, Arc<Tab>)> {
        let mut gone: Vec<(String, Arc<Tab>)> = (self.children.remove(session).into_iter())
            .map(|child| (session.to_owned(), child.tab))
            .collect();
        let inside: Vec<String> = (self.children.iter())
            .filter(|(_, child)| child.parent == session)
            .map(|(session, _)| session.clone())
            .collect();
        for session in inside {
            gone.extend(self.remove_child(&session));
        }
        gone
    }

    /// Take the replies that a session still owes.
    fn owed(&mut self, session: &str) -> Vec<Pending> {
        self.replies
            .extract_if(|_, pending| pending.session.as_deref() == Some(session))
            .map(|(_, pending)| pending)
            .collect()
    }
}

#[derive(Debug)]
pub(super) struct Chrome {
    /// What the thread of [`write`] sends. Chrome quits when this goes.
    commands: mpsc::Sender<Vec<u8>>,
    routes: Mutex<Routes>,
    /// How many steps want new tabs to wait: see `popups.rs`.
    pub(super) holders: Mutex<usize>,
    /// Closes when this goes, or when the process ends.
    _alive: PipeWriter,
    last_id: AtomicU64,
    has_quit: Arc<AtomicBool>,
    /// Whether it is Blood Browser instead.
    pub(super) is_blood: bool,
}

impl Chrome {
    fn start(executable: &Path, args: &[String], is_blood: bool) -> std::io::Result<Arc<Self>> {
        let (input, commands) = std::io::pipe()?;
        let (events, output) = std::io::pipe()?;
        let (watched, alive) = std::io::pipe()?;
        let (sender, queue) = mpsc::channel();
        let child = Command::new("/bin/sh")
            .args(["-c", START])
            .arg(executable)
            .args(SWITCHES)
            .args(args)
            .stdin(input)
            .stdout(output)
            .stderr(watched)
            .spawn()?;
        let chrome = Arc::new(Self {
            commands: sender,
            routes: Mutex::default(),
            holders: Mutex::default(),
            _alive: alive,
            last_id: AtomicU64::new(0),
            has_quit: Arc::default(),
            is_blood,
        });
        // The reader holds no strong handle: Chrome quits when the last user of it goes.
        let reader = Arc::downgrade(&chrome);
        let has_quit = Arc::clone(&chrome.has_quit);
        std::thread::Builder::new()
            .name("chrome-pipe".into())
            .spawn(move || read(&reader, &has_quit, events, child))?;
        std::thread::Builder::new()
            .name("chrome-commands".into())
            .spawn(move || write(&queue, commands))?;
        Ok(chrome)
    }

    fn routes(&self) -> MutexGuard<'_, Routes> {
        self.routes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What runs in each document.
    pub(super) const fn script(&self) -> &'static str {
        if self.is_blood { ON_BLOOD } else { SCRIPT }
    }

    pub(super) fn tabs(&self) -> Vec<Arc<Tab>> {
        self.routes().tabs.values().cloned().collect()
    }

    pub(super) fn has_quit(&self) -> bool {
        self.has_quit.load(Ordering::Acquire)
    }

    pub(super) fn add_tab(&self, session: &str, tab: Arc<Tab>) {
        self.routes().tabs.insert(session.to_owned(), tab);
    }

    pub(super) fn remove_tab(&self, session: &str) {
        self.routes().remove_tab(session);
    }

    /// Send a command. Chrome runs those of one session in the order they were sent, so several can go out
    /// before the first reply is awaited. It waits for nothing: whoever awaits the reply sets the limit.
    pub(super) fn send(
        &self,
        session: Option<&str>,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Reply> + Send + use<> {
        let receiver = self.begin(session, method, params);
        received(receiver)
    }

    /// Send a command, whose answer [`received`] awaits.
    pub(super) fn begin(
        &self,
        session: Option<&str>,
        method: &'static str,
        params: Value,
    ) -> oneshot::Receiver<Reply> {
        self.begin_with(session, method, params, None, Gone::default())
    }

    fn begin_with(
        &self,
        session: Option<&str>,
        method: &'static str,
        params: Value,
        undo: Option<Undo>,
        gone: Gone,
    ) -> oneshot::Receiver<Reply> {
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
                undo,
                gone,
            },
        );
        let sent = self.commands.send(message).is_ok();
        // Quitting drops every pending reply, which may have happened before this one was added.
        if !sent || self.has_quit() {
            let unanswered = self.routes().replies.remove(&id);
            drop(unanswered);
        }
        receiver
    }

    /// Set something of a tab, of its workers and of its frames in another process, those there are and those
    /// to come. Two at once go one after the other, and the tab's state stays locked while its children are told,
    /// here and in [`Chrome::attach_child`], so the last thing that each hears is the last one set.
    pub(super) async fn set(
        &self,
        session: &str,
        tab: &Arc<Tab>,
        setting: &Arc<Setting>,
    ) -> Result<(), Error> {
        let one_at_a_time = tab.setting.lock().await;
        let method = setting.method;
        self.send(Some(session), method, setting.params.clone())
            .await?;
        let sent: Vec<_> = {
            let mut state = tab.state();
            state.keep(Arc::clone(setting));
            let children: Vec<String> = (self.routes().children.iter())
                .filter(|(_, child)| Arc::ptr_eq(&child.tab, tab))
                .filter(|(_, child)| child.is_frame || setting.is_for_workers())
                .map(|(session, _)| session.clone())
                .collect();
            (children.iter())
                .map(|child| self.send(Some(child), method, setting.params.clone()))
                .collect()
        };
        drop(one_at_a_time);
        // One that ended has nothing to set, and one that is busy will find it when it goes on.
        let told = async {
            for reply in sent {
                let _ = reply.await;
            }
        };
        let _ = tokio::time::timeout(BUSY, told).await;
        Ok(())
    }

    /// Send a command to the browser itself and wait for its answer.
    pub(super) async fn ask(&self, method: &'static str, params: Value) -> Reply {
        limited(method, self.send(None, method, params)).await
    }

    /// Send a command that makes something, which `undo` takes away when nobody takes the answer, such as when
    /// the test that asked for it ended.
    pub(super) async fn make(
        self: &Arc<Self>,
        session: Option<&str>,
        method: &'static str,
        params: Value,
        undo: Undo,
    ) -> Reply {
        let mut making = Making {
            chrome: Arc::clone(self),
            session: session.map(str::to_owned),
            undo,
            answer: self.begin_with(session, method, params, Some(undo), Gone::default()),
        };
        (&mut making.answer).await.unwrap_or_else(|_| Err(quit()))
    }

    fn receive(&self, mut message: Value) {
        if let Some(id) = message["id"].as_u64() {
            let pending = self.routes().replies.remove(&id);
            if let Some(Pending {
                method,
                session,
                sender,
                undo,
                gone,
            }) = pending
            {
                let answer = match message["error"]["message"].as_str() {
                    Some(error) if self.is_blood => Err(Error::Protocol {
                        method,
                        message: format!(
                            "{error} (this is Blood Browser: run this test on Chrome)"
                        ),
                    }),
                    Some(error) => Err(Error::Protocol {
                        method,
                        message: error.to_owned(),
                    }),
                    None => Ok(message["result"].take()),
                };
                if let (Err(Ok(made)), Some(undo)) = (sender.send(answer), undo) {
                    undo(self, session.as_deref(), &made);
                }
                drop(gone);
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
            // What only the steps that wait for a tab ask for: see `popups.rs`.
            if event == "Target.attachedToTarget" {
                self.tab_opened(&message["params"]);
            }
            // What only the steps that wait for a download ask for: see `downloads.rs`.
            if event == "Target.targetCreated" || event.starts_with("Browser.download") {
                for tab in self.tabs() {
                    tab.follow_downloads(event, &message["params"]);
                }
            }
            return;
        };
        let (tab, source) = {
            let routes = self.routes();
            match (routes.tabs.get(session), routes.children.get(session)) {
                (Some(tab), _) => (Arc::clone(tab), Source::default()),
                (None, Some(child)) => {
                    let source = Source {
                        session: Some(session.to_owned()),
                        frame: child.frame.clone(),
                    };
                    (Arc::clone(&child.tab), source)
                }
                (None, None) => return,
            }
        };
        match event {
            "Target.attachedToTarget" => {
                self.attach_child(session, &source, &message["params"], &tab);
            }
            "Target.detachedFromTarget" => {
                let child = message["params"]["sessionId"].as_str().unwrap_or_default();
                let (is_frame, gone, owed) = {
                    let mut routes = self.routes();
                    let is_frame = (routes.children.get(child)).is_some_and(|child| child.is_frame);
                    let gone = routes.remove_child(child);
                    let owed: Vec<_> = (gone.iter())
                        .flat_map(|(session, _)| routes.owed(session))
                        .collect();
                    (is_frame, Gone(gone), owed)
                };
                // A step inside of the frame goes there again.
                for pending in owed {
                    let _ = pending.sender.send(Err(Error::Protocol {
                        method: pending.method,
                        message: GONE.into(),
                    }));
                }
                // One that came back to the process of the page says so after this. As Playwright, wait for
                // what the page says until it answers.
                if is_frame {
                    let nothing = json!({});
                    drop(self.begin_with(Some(session), "Page.enable", nothing, None, gone));
                }
            }
            // A frame in another process asks in its own session.
            "Fetch.requestPaused" => {
                let (method, params) = tab.paused(&message["params"]);
                drop(self.send(Some(session), method, params));
            }
            "Fetch.authRequired" => {
                let answer = tab.state().authenticate(&message["params"]);
                drop(self.send(Some(session), "Fetch.continueWithAuth", answer));
            }
            // The rest of what a child says is about its own documents, not about the tab's.
            _ if source.session.is_some() => {
                if [
                    "Runtime.consoleAPICalled",
                    "Runtime.exceptionThrown",
                    "Runtime.executionContextCreated",
                    "Runtime.executionContextDestroyed",
                    "Runtime.executionContextsCleared",
                    "Log.entryAdded",
                    "Page.frameNavigated",
                    "Page.frameAttached",
                    "Page.frameDetached",
                    "Page.windowOpen",
                    "Network.requestWillBeSent",
                    "Network.loadingFinished",
                    "Network.loadingFailed",
                ]
                .contains(&event)
                {
                    tab.receive(&source, event, &message["params"]);
                }
            }
            // The page waits for it, and so does each command to it.
            "Page.javascriptDialogOpening" => {
                let answer = tab.state().dialogs.open(&message["params"]);
                drop(self.send(Some(session), "Page.handleJavaScriptDialog", answer));
            }
            "Inspector.targetCrashed" => self.end_session(session, "it crashed"),
            _ => tab.receive(&source, event, &message["params"]),
        }
    }

    /// Hear what a worker, or a frame in another process, writes and throws. It waits for this before it
    /// runs anything, as with Playwright.
    fn attach_child(&self, parent: &str, source: &Source, params: &Value, tab: &Arc<Tab>) {
        let Some(session) = params["sessionId"].as_str() else {
            return;
        };
        let is_frame = params["targetInfo"]["type"] == "iframe";
        if is_frame {
            for method in ["Page.enable", "Log.enable"] {
                drop(self.send(Some(session), method, json!({})));
            }
        }
        let target = &params["targetInfo"];
        {
            let mut state = tab.state();
            let within = [target["parentFrameId"].as_str(), Some(&source.frame)];
            let within = (within.into_iter().flatten())
                .find(|frame| state.frames.contains_key(*frame))
                .map_or_else(|| state.frame.clone(), str::to_owned);
            let frame = if is_frame {
                let frame = target["targetId"].as_str().unwrap_or_default();
                state.settle(frame, Some(within), &Some(session.to_owned()));
                frame.to_owned()
            } else {
                within
            };
            let child = Inner {
                tab: Arc::clone(tab),
                is_frame,
                frame,
                parent: parent.to_owned(),
            };
            self.routes().children.insert(session.to_owned(), child);
            for setting in &state.settings {
                if is_frame || setting.is_for_workers() {
                    drop(self.send(Some(session), setting.method, setting.params.clone()));
                }
            }
        }
        drop(self.send(Some(session), "Runtime.enable", json!({})));
        drop(self.send(Some(session), "Target.setAutoAttach", children()));
        drop(self.send(Some(session), "Runtime.runIfWaitingForDebugger", json!({})));
    }

    /// A tab is gone, or nobody wants it any more: every step in it and in its frames ends now.
    pub(super) fn end_session(&self, session: &str, reason: &str) {
        let (tab, replies) = {
            let mut routes = self.routes();
            let (tab, children) = routes.remove_tab(session).unzip();
            let mut replies = routes.owed(session);
            for child in children.into_iter().flatten() {
                replies.extend(routes.owed(&child));
            }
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

/// What `Target.setAutoAttach` takes to give the workers and the frames of another process to a session.
pub(super) fn children() -> Value {
    json!({
        "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true,
        "filter": [{ "type": "iframe" }, { "type": "worker" }],
    })
}

/// The answer to a command that [`Chrome::begin`] sent.
pub(super) async fn received(answer: oneshot::Receiver<Reply>) -> Reply {
    answer.await.unwrap_or_else(|_| Err(quit()))
}

fn quit() -> Error {
    Error::Chrome("Chrome quit".into())
}

/// Wait for an answer of the browser for as long as [`ANSWER`].
pub(super) async fn limited<T>(
    what: &str,
    answer: impl Future<Output = Result<T, Error>> + Send,
) -> Result<T, Error> {
    tokio::time::timeout(ANSWER, answer)
        .await
        .map_err(|_| Error::Timeout(format!("{what}: {} ms exceeded", ANSWER.as_millis())))?
}

/// The answer to [`Chrome::make`], which is undone if it came and nobody took it.
struct Making {
    chrome: Arc<Chrome>,
    session: Option<String>,
    undo: Undo,
    answer: oneshot::Receiver<Reply>,
}

impl Drop for Making {
    fn drop(&mut self) {
        // One that comes from now on is undone by who receives it.
        self.answer.close();
        if let Ok(Ok(made)) = self.answer.try_recv() {
            (self.undo)(&self.chrome, self.session.as_deref(), &made);
        }
    }
}

/// Write the commands to Chrome's pipe, which waits when Chrome doesn't read. Those that queued up
/// meanwhile go together.
fn write(queue: &mpsc::Receiver<Vec<u8>>, mut commands: PipeWriter) {
    while let Ok(mut message) = queue.recv() {
        for next in queue.try_iter() {
            message.extend(next);
        }
        if commands.write_all(&message).is_err() {
            break;
        }
    }
}

/// Read JSON whose strings may have half of a surrogate pair, as JavaScript's may. Each of those is read
/// as U+FFFD, which is what Playwright gives.
pub(super) fn parse(text: &[u8]) -> serde_json::Result<Value> {
    serde_json::from_slice(text).or_else(|_| serde_json::from_slice(&well_formed(text)))
}

fn well_formed(text: &[u8]) -> Vec<u8> {
    let unit = |at: usize| {
        let digits = text.get(at..at + 6)?.strip_prefix(b"\\u")?;
        u16::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()
    };
    let mut written = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let length = match (unit(at), unit(at + 6)) {
            (Some(0xd800..=0xdbff), Some(0xdc00..=0xdfff)) => 12,
            (Some(0xd800..=0xdfff), _) => {
                written.extend(b"\\ufffd");
                at += 6;
                continue;
            }
            // An escape is read whole: what follows two backslashes is no escape.
            _ if text[at] == b'\\' => 2,
            _ => 1,
        };
        let end = text.len().min(at + length);
        written.extend(&text[at..end]);
        at = end;
    }
    written
}

fn read(
    chrome: &std::sync::Weak<Chrome>,
    has_quit: &AtomicBool,
    events: PipeReader,
    mut child: Child,
) {
    let mut events = BufReader::with_capacity(64 * 1024, events);
    let mut message = Vec::new();
    let mut reason = "Chrome quit".to_owned();
    while events
        .read_until(0, &mut message)
        .is_ok_and(|length| length > 0)
    {
        message.pop();
        let Some(chrome) = chrome.upgrade() else {
            break;
        };
        match parse(&message) {
            Ok(message) => chrome.receive(message),
            // It may have been the answer that a step waits for.
            Err(error) => {
                reason = format!("Chrome wrote what can't be read: {error}");
                break;
            }
        }
        message.clear();
    }
    has_quit.store(true, Ordering::Release);
    if let Some(chrome) = chrome.upgrade() {
        let Routes { replies, tabs, .. } = std::mem::take(&mut *chrome.routes());
        for pending in replies.into_values() {
            let _ = pending.sender.send(Err(Error::Chrome(reason.clone())));
        }
        for tab in tabs.into_values() {
            tab.close(&reason);
        }
    }
    // Chrome sees its pipe end and quits; the shell then deletes the profile.
    drop(events);
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn half_of_a_pair_is_read_as_a_replacement() {
        for (text, read) in [
            (r#""\ud83d\ude00""#, "\u{1f600}"),
            (r#""\uD83Dx""#, "\u{fffd}x"),
            (r#""\ude00\ud83d""#, "\u{fffd}\u{fffd}"),
            (r#""\ud83d\ud83d\ude00""#, "\u{fffd}\u{1f600}"),
            (r#""\\ud83d \ud83d""#, "\\ud83d \u{fffd}"),
            (r#""\\\ud83d\n""#, "\\\u{fffd}\n"),
        ] {
            assert_eq!(parse(text.as_bytes()).unwrap(), read, "{text}");
        }
        assert!(parse(br#"{"a":"#).is_err());
        assert!(parse(br#""\ud8"#).is_err());
    }
}
