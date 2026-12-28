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
    /// Held while a setting goes to the tab and to its children, so that two at once don't mix.
    pub(super) setting: tokio::sync::Mutex<()>,
}

#[derive(Debug, Default)]
pub(super) struct State {
    /// The main frame, whose documents this follows.
    pub(super) frame: String,
    /// The loader of the document the frame shows.
    pub(super) loader: String,
    pub(super) url: String,
    /// How each navigation of the frame ended, in order. Whoever waits for one may look later, when the page
    /// has gone on.
    ends: Vec<End>,
    /// How many times the frame began to go to another document.
    starts: usize,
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
    /// What the test set in the tab, for its workers and its frames in another process.
    pub(super) settings: Vec<Setting>,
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

/// How a navigation of a frame ended.
#[derive(Debug)]
pub(super) enum End {
    /// It shows a document.
    Document {
        loader: String,
        /// Whether it is Chrome's own page about a URL that didn't load.
        is_failure: bool,
    },
    /// The document changed its URL and stayed.
    Within,
    /// Nothing came of the start of this number, such as when it became a download.
    Nothing { start: usize },
}

impl End {
    /// What it means for a navigation to `url`. As with Playwright, another document that the page went to by
    /// itself will do.
    pub(super) fn arrival(&self, url: &str) -> Result<(), Error> {
        let problem = match self {
            Self::Nothing { .. } => "net::ERR_ABORTED at",
            Self::Document {
                is_failure: true, ..
            } => "failed to load",
            Self::Document { .. } | Self::Within => return Ok(()),
        };
        Err(Error::Navigation(format!("{problem} {url}")))
    }
}

/// Where a tab was at some time, to tell what came later.
#[derive(Debug, Clone, Copy)]
pub(super) struct Before {
    starts: usize,
    ends: usize,
}

/// A command that sets something of a tab.
#[derive(Debug, Clone)]
pub(super) struct Setting {
    pub(super) method: &'static str,
    pub(super) params: Value,
}

impl Setting {
    pub(super) fn is_for_workers(&self) -> bool {
        self.method.starts_with("Network.") || self.method == "Emulation.setUserAgentOverride"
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

    pub(super) const fn before(&self) -> Before {
        Before {
            starts: self.starts,
            ends: self.ends.len(),
        }
    }

    /// How the navigations since `before` ended, in order, without the end of one that began before it.
    pub(super) fn since(&self, before: Before) -> impl Iterator<Item = &End> {
        (self.ends[before.ends..].iter())
            .filter(move |end| !matches!(end, End::Nothing { start } if *start <= before.starts))
    }

    /// How a reload since `before` ended. The page may change its URL meanwhile, which is no end of it.
    pub(super) fn reloaded(&self, before: Before) -> Option<&End> {
        self.since(before).find(|end| !matches!(end, End::Within))
    }

    pub(super) fn has_document(&self) -> bool {
        (self.ends.iter()).any(|end| matches!(end, End::Document { .. }))
    }

    /// The loader of the first document since `before`.
    pub(super) fn document(&self, before: Before) -> Option<&str> {
        self.since(before).find_map(|end| match end {
            End::Document { loader, .. } => Some(loader.as_str()),
            _ => None,
        })
    }

    /// The navigation that began ends without a document.
    fn come_to_nothing(&mut self) {
        if self.is_started {
            self.ends.push(End::Nothing { start: self.starts });
        }
        self.stay();
    }

    /// Keep a setting, in the place of the one before it. Scripts add up.
    pub(super) fn keep(&mut self, setting: Setting) {
        if setting.method != "Page.addScriptToEvaluateOnNewDocument" {
            self.settings.retain(|kept| kept.method != setting.method);
        }
        self.settings.push(setting);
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
                    self.frames.retain(|frame, _| *frame == id);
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
            setting: tokio::sync::Mutex::default(),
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
                state.ends.push(End::Document {
                    loader: loader.to_owned(),
                    is_failure: frame["unreachableUrl"].is_string(),
                });
                state.stay();
            }
            "Page.navigatedWithinDocument" => {
                if !is_main(&params["frameId"]) {
                    return;
                }
                state.url = params["url"].as_str().unwrap_or_default().to_owned();
                state.ends.push(End::Within);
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
                state.starts += 1;
            }
            "Page.frameStoppedLoading" => {
                if !is_main(&params["frameId"]) {
                    return;
                }
                state.come_to_nothing();
            }
            // The download may be of a link, while the page goes elsewhere.
            "Page.downloadWillBegin" => {
                state.is_scheduled = false;
                state.is_asked = false;
            }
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
                // The worker's own session says it: see `Chrome::attach_child`.
                if entry["source"] == "worker" {
                    return;
                }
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{End, Error, Tab};

    /// Whoever waits may look only after the page went on, and hears how the first navigation ended.
    #[test]
    fn a_navigation_that_came_to_nothing_is_not_hidden_by_a_later_one() {
        let tab = Tab::new("main");
        let before = tab.state().before();
        let begin = || {
            let begun = json!({ "frameId": "main", "navigationType": "differentDocument" });
            tab.receive("Page.frameStartedNavigating", &begun);
        };
        let stop = || tab.receive("Page.frameStoppedLoading", &json!({ "frameId": "main" }));
        let is_refused = || {
            let state = tab.state();
            let end = state
                .since(before)
                .next()
                .map(|end| end.arrival("/nothing"));
            matches!(end, Some(Err(Error::Navigation(_))))
        };
        begin();
        stop();
        assert!(is_refused(), "at once");

        begin();
        let frame = json!({ "id": "main", "loaderId": "about", "url": "http://localhost/about" });
        tab.receive("Page.frameNavigated", &json!({ "frame": frame }));
        stop();
        assert!(is_refused(), "after another page");

        begin();
        stop();
        assert!(
            is_refused(),
            "after another page and a second one that came to nothing"
        );
    }

    /// A navigation asked for after another ran out of time doesn't end with that one.
    #[test]
    fn the_end_of_an_earlier_navigation_is_no_end_of_the_next() {
        let tab = Tab::new("main");
        let begun = json!({ "frameId": "main", "navigationType": "reload", "loaderId": "a" });
        tab.receive("Page.frameStartedNavigating", &begun);
        let before = tab.state().before();
        tab.receive("Page.frameStoppedLoading", &json!({ "frameId": "main" }));
        assert!(tab.state().since(before).next().is_none());

        tab.receive("Page.frameStartedNavigating", &begun);
        let frame = json!({ "id": "main", "loaderId": "a", "url": "http://localhost/a" });
        tab.receive("Page.frameNavigated", &json!({ "frame": frame }));
        let moved = json!({ "frameId": "main", "url": "http://localhost/b" });
        tab.receive("Page.navigatedWithinDocument", &moved);
        let state = tab.state();
        assert!(matches!(
            state.since(before).next(),
            Some(End::Document { .. })
        ));
    }

    /// A step through the history may stay in the document, and a reload never does.
    #[test]
    fn a_page_that_moves_does_not_end_its_reload() {
        let tab = Tab::new("main");
        let before = tab.state().before();
        let moved = json!({ "frameId": "main", "url": "http://localhost/b" });
        tab.receive("Page.navigatedWithinDocument", &moved);
        assert!(tab.state().reloaded(before).is_none());
        assert!(matches!(
            tab.state().since(before).next(),
            Some(End::Within)
        ));

        let begun = json!({ "frameId": "main", "navigationType": "reload" });
        tab.receive("Page.frameStartedNavigating", &begun);
        tab.receive("Page.frameStoppedLoading", &json!({ "frameId": "main" }));
        assert!(matches!(
            tab.state().reloaded(before),
            Some(End::Nothing { .. })
        ));
    }
}
