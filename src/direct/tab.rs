use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::watch;

use super::Error;
use super::page::ConsoleMessage;

/// The world [`page.js`](page.js) runs in.
pub(super) const WORLD: &str = "laravel-direct";

/// What runs in it, and what a step loads into it when it needs more.
pub(super) const SCRIPT: &str = include_str!("page.js");
pub(super) const SELECTORS: &str = include_str!("selectors.js");

/// What the events of a tab said so far. The pipe's thread writes it and the steps wait on it.
#[derive(Debug)]
pub(super) struct Tab {
    state: Mutex<State>,
    changed: watch::Sender<()>,
}

#[derive(Debug, Default)]
pub(super) struct State {
    /// The main frame, whose documents this follows.
    pub(super) frame: String,
    /// The loader of the document the frame shows.
    pub(super) loader: String,
    pub(super) url: String,
    /// How many documents the frame has shown.
    pub(super) commits: u64,
    /// How many times the document changed its URL and stayed.
    pub(super) moves: u64,
    /// The lifecycle events of the current document.
    pub(super) lifecycle: HashSet<String>,
    /// The states of a navigation: the page will ask for it in a later task, it asked the browser for
    /// it, and the browser began it. Each ends when the next begins or its document shows.
    is_scheduled: bool,
    pub(super) is_asked: bool,
    is_started: bool,
    /// The worlds of the current document: the page's own, and this driver's.
    pub(super) page_world: Option<String>,
    pub(super) driver_world: Option<String>,
    pub(super) console: Vec<ConsoleMessage>,
    pub(super) errors: Vec<String>,
    pub(super) closed: Option<String>,
    /// The origins of the documents that any frame showed.
    pub(super) origins: Vec<String>,
    /// The loader of each document the frame showed, in order.
    pub(super) loaders: Vec<String>,
    /// The frames that this session has, the main one too, and what each asks of the network.
    pub(super) frames: HashMap<String, Requests>,
    /// Whether a frame went to another process, where this session can't follow it.
    pub(super) has_far_frames: bool,
    /// The page's own world in every frame, by its number: the frame, and the name that Chrome takes.
    pub(super) worlds: HashMap<i64, (String, String)>,
    /// What the main frame's documents sent to each function of [`Page::listen`](super::Page::listen).
    pub(super) heard: Vec<(String, String)>,
    /// What a drag of the browser carries, once it began.
    pub(super) dragged: Option<Value>,
}

/// How long a frame asks for nothing before Playwright says that its network is idle.
const QUIET: Duration = Duration::from_millis(500);

/// The requests of a frame, as Playwright counts them: without the icon of the page, `data:` and streams of
/// events.
#[derive(Debug)]
pub(super) struct Requests {
    open: HashSet<String>,
    /// Since when there is none.
    quiet: Option<Instant>,
    /// Whether its document had a quiet network before one that is open now.
    was_quiet: bool,
}

impl Requests {
    fn new() -> Self {
        Self {
            open: HashSet::new(),
            quiet: Some(Instant::now()),
            was_quiet: false,
        }
    }

    fn begin(&mut self, id: String) {
        self.was_quiet |= self.quiet.is_some_and(|since| since.elapsed() >= QUIET);
        self.quiet = None;
        self.open.insert(id);
    }

    fn end(&mut self, id: &str) {
        if self.open.remove(id) && self.open.is_empty() {
            self.quiet = Some(Instant::now());
        }
    }

    /// Another document: only its own request, which has the name of its loader, goes on.
    fn restart(&mut self, loader: &str) {
        self.open.retain(|id| id == loader);
        self.quiet = self.open.is_empty().then(Instant::now);
        self.was_quiet = false;
    }

    /// When its network is quiet, unless something else is asked for before.
    fn quiet_at(&self) -> Option<Instant> {
        if self.was_quiet {
            return Some(Instant::now());
        }
        self.quiet.map(|since| since + QUIET)
    }
}

impl State {
    /// When the network of the page and its frames is quiet, if nothing else is asked for before.
    pub(super) fn quiet_at(&self) -> Option<Instant> {
        self.frames
            .values()
            .map(Requests::quiet_at)
            .try_fold(Instant::now(), |last, one| Some(last.max(one?)))
    }

    /// Whether the page is about to be replaced.
    pub(super) const fn is_leaving(&self) -> bool {
        self.is_scheduled || self.is_started
    }

    /// What the events say of the frames inside of the page, and of the worlds of all.
    fn follow_frames(&mut self, event: &str, params: &Value) {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        match event {
            "Runtime.executionContextCreated" => {
                let context = &params["context"];
                if context["auxData"]["isDefault"] == true
                    && let Some(number) = context["id"].as_i64()
                {
                    let world = (
                        text(&context["auxData"]["frameId"]),
                        text(&context["uniqueId"]),
                    );
                    self.worlds.insert(number, world);
                }
            }
            "Runtime.executionContextDestroyed" => {
                let number = params["executionContextId"].as_i64();
                self.worlds.retain(|known, _| Some(*known) != number);
            }
            "Runtime.executionContextsCleared" => self.worlds.clear(),
            "Page.frameAttached" => {
                self.frames
                    .insert(text(&params["frameId"]), Requests::new());
            }
            "Network.requestWillBeSent" => {
                let url = params["request"]["url"].as_str().unwrap_or_default();
                let is_counted = params["type"] != "EventSource"
                    && !url.starts_with("data:")
                    && !url.ends_with("/favicon.ico");
                if is_counted && let Some(frame) = self.frames.get_mut(&text(&params["frameId"])) {
                    frame.begin(text(&params["requestId"]));
                }
            }
            "Network.loadingFinished" | "Network.loadingFailed" => {
                let id = params["requestId"].as_str().unwrap_or_default();
                for frame in self.frames.values_mut() {
                    frame.end(id);
                }
            }
            "Page.frameDetached" => {
                self.frames.remove(&text(&params["frameId"]));
                self.has_far_frames |= params["reason"] == "swap";
            }
            "Page.frameNavigated" => {
                let id = text(&params["frame"]["id"]);
                if id == self.frame {
                    self.has_far_frames = false;
                }
                let loader = params["frame"]["loaderId"].as_str().unwrap_or_default();
                (self.frames.entry(id))
                    .or_insert_with(Requests::new)
                    .restart(loader);
            }
            "Runtime.bindingCalled" => {
                let number = params["executionContextId"].as_i64().unwrap_or_default();
                if self
                    .worlds
                    .get(&number)
                    .is_some_and(|(frame, _)| *frame == self.frame)
                {
                    let call = (text(&params["name"]), text(&params["payload"]));
                    self.heard.push(call);
                }
            }
            _ => {}
        }
    }

    const fn stay(&mut self) {
        self.is_scheduled = false;
        self.is_asked = false;
        self.is_started = false;
    }
}

impl Tab {
    pub(super) fn new(frame: &str) -> Self {
        Self {
            state: Mutex::new(State {
                frame: frame.to_owned(),
                url: "about:blank".into(),
                frames: HashMap::from([(frame.to_owned(), Requests::new())]),
                ..State::default()
            }),
            changed: watch::channel(()).0,
        }
    }

    pub(super) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait until `ready` gives something. Whoever calls it sets the deadline.
    pub(super) async fn wait<T>(
        &self,
        ready: impl Fn(&State) -> Option<T> + Send,
    ) -> Result<T, Error> {
        let mut changed = self.changed.subscribe();
        loop {
            changed.borrow_and_update();
            {
                let state = self.state();
                if let Some(reason) = &state.closed {
                    return Err(Error::Closed(reason.clone()));
                }
                if let Some(value) = ready(&state) {
                    return Ok(value);
                }
            }
            if changed.changed().await.is_err() {
                return Err(Error::Closed("its driver is gone".into()));
            }
        }
    }

    /// Wait until the network of the page and its frames is quiet.
    pub(super) async fn quiet(&self) -> Result<(), Error> {
        let mut changed = self.changed.subscribe();
        loop {
            changed.borrow_and_update();
            let at = {
                let state = self.state();
                if let Some(reason) = &state.closed {
                    return Err(Error::Closed(reason.clone()));
                }
                state.quiet_at()
            };
            let time = match at {
                Some(at) if at <= Instant::now() => return Ok(()),
                Some(at) => at.saturating_duration_since(Instant::now()),
                None => Duration::MAX,
            };
            if let Ok(Err(_)) = tokio::time::timeout(time, changed.changed()).await {
                return Err(Error::Closed("its driver is gone".into()));
            }
        }
    }

    pub(super) fn close(&self, reason: &str) {
        self.state().closed.get_or_insert_with(|| reason.to_owned());
        self.changed.send_replace(());
    }

    pub(super) fn receive(&self, event: &str, params: &Value) {
        let mut state = self.state();
        state.follow_frames(event, params);
        let is_main = |id: &Value| id.as_str() == Some(state.frame.as_str());
        match event {
            "Runtime.executionContextCreated" => {
                let context = &params["context"];
                if !is_main(&context["auxData"]["frameId"]) {
                    return;
                }
                let id = context["uniqueId"].as_str().map(str::to_owned);
                if context["auxData"]["isDefault"] == true {
                    state.page_world = id;
                } else if context["name"] == WORLD {
                    state.driver_world = id;
                }
            }
            "Runtime.executionContextDestroyed" => {
                let id = params["executionContextUniqueId"].as_str();
                if state.page_world.as_deref() == id {
                    state.page_world = None;
                }
                if state.driver_world.as_deref() == id {
                    state.driver_world = None;
                }
            }
            "Runtime.executionContextsCleared" => {
                state.page_world = None;
                state.driver_world = None;
            }
            "Page.frameNavigated" => {
                let frame = &params["frame"];
                let is_main = is_main(&frame["id"]);
                if let Some(origin) = origin(frame["url"].as_str().unwrap_or_default())
                    && !state.origins.contains(&origin)
                {
                    state.origins.push(origin);
                }
                if !is_main {
                    return;
                }
                let loader = frame["loaderId"].as_str().unwrap_or_default();
                if state.loader != loader {
                    state.loader = loader.to_owned();
                    state.lifecycle.clear();
                }
                let fragment = frame["urlFragment"].as_str().unwrap_or_default();
                state.url = format!("{}{fragment}", frame["url"].as_str().unwrap_or_default());
                state.loaders.push(loader.to_owned());
                state.commits += 1;
                state.stay();
            }
            "Page.navigatedWithinDocument" => {
                if !is_main(&params["frameId"]) {
                    return;
                }
                state.url = params["url"].as_str().unwrap_or_default().to_owned();
                state.moves += 1;
            }
            "Page.lifecycleEvent" => {
                if !is_main(&params["frameId"]) {
                    return;
                }
                // The events of a document can come before the one that says it is shown.
                let loader = params["loaderId"].as_str().unwrap_or_default();
                if state.loader != loader {
                    if params["name"] != "init" && params["name"] != "commit" {
                        return;
                    }
                    state.loader = loader.to_owned();
                    state.lifecycle.clear();
                }
                let name = params["name"].as_str().unwrap_or_default().to_owned();
                state.lifecycle.insert(name);
            }
            // The submission of a form begins in a later task, but is announced at once. A page that
            // refreshes itself after some time isn't waited for.
            "Page.frameScheduledNavigation" => {
                if !is_main(&params["frameId"]) || params["delay"].as_f64() != Some(0.0) {
                    return;
                }
                state.is_scheduled = true;
            }
            "Page.frameRequestedNavigation" => {
                if !is_main(&params["frameId"]) || params["disposition"] != "currentTab" {
                    return;
                }
                state.is_asked = true;
            }
            // It began, or came to nothing, such as a link to a fragment or one that Chrome blocks.
            "Page.frameClearedScheduledNavigation" => {
                if !is_main(&params["frameId"]) {
                    return;
                }
                state.is_scheduled = false;
            }
            "Page.frameStartedNavigating" => {
                let within = params["navigationType"].as_str().is_some_and(|kind| {
                    kind.contains("sameDocument") || kind == "historySameDocument"
                });
                if !is_main(&params["frameId"]) || within {
                    return;
                }
                state.is_asked = false;
                state.is_started = true;
            }
            "Page.frameStoppedLoading" => {
                if !is_main(&params["frameId"]) {
                    return;
                }
                state.stay();
            }
            "Page.downloadWillBegin" => state.stay(),
            "Runtime.consoleAPICalled" => {
                let text: Vec<String> = params["args"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(shown)
                    .collect();
                let kind = params["type"].as_str().unwrap_or_default().to_owned();
                state.console.push(ConsoleMessage {
                    kind,
                    text: text.join(" "),
                });
            }
            "Log.entryAdded" => {
                let entry = &params["entry"];
                state.console.push(ConsoleMessage {
                    kind: entry["level"].as_str().unwrap_or_default().to_owned(),
                    text: entry["text"].as_str().unwrap_or_default().to_owned(),
                });
            }
            "Runtime.exceptionThrown" => {
                let thrown = thrown(&params["exceptionDetails"]);
                state.errors.push(thrown);
            }
            // Only the wait for a quiet network looks at these.
            "Page.frameAttached"
            | "Page.frameDetached"
            | "Network.requestWillBeSent"
            | "Network.loadingFinished"
            | "Network.loadingFailed" => {}
            "Input.dragIntercepted" => state.dragged = Some(params["data"].clone()),
            _ => return,
        }
        drop(state);
        self.changed.send_replace(());
    }
}

/// The origin of an HTTP(S) URL. Chrome wrote it, so its host is in lower case and has no default port.
fn origin(url: &str) -> Option<String> {
    let scheme = ["http://", "https://"]
        .into_iter()
        .find(|scheme| url.starts_with(scheme))?;
    let host = url[scheme.len()..].split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?;
    Some(format!("{scheme}{host}"))
}

fn shown(argument: &Value) -> String {
    match &argument["value"] {
        Value::String(text) => text.clone(),
        Value::Null => ["unserializableValue", "description", "type"]
            .iter()
            .find_map(|key| argument[key].as_str())
            .unwrap_or_default()
            .to_owned(),
        value => value.to_string(),
    }
}

/// What a script threw, with its stack when it is an error.
pub(super) fn thrown(details: &Value) -> String {
    let exception = &details["exception"];
    match exception["description"].as_str() {
        Some(description) => description.to_owned(),
        None if exception.is_object() => shown(exception),
        None => details["text"].as_str().unwrap_or_default().to_owned(),
    }
}
