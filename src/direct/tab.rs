use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::watch;

use super::context::HttpCredentials;
use super::page::{ConsoleMessage, Place};
use super::{Error, dialogs, downloads, popups};

/// The world [`page.js`](page.js) runs in.
pub(super) const WORLD: &str = "laravel-direct";

/// What runs in it, and what a step loads into it when it needs more.
pub(super) const SCRIPT: &str = include_str!("page.js");
pub(super) const SELECTORS: &str = include_str!("selectors.js");
pub(super) const ON_BLOOD: &str = concat!(include_str!("page.js"), include_str!("blood.js"));

/// What the events of a tab said so far. The pipe's thread writes it and the steps wait on it.
#[derive(Debug)]
pub(super) struct Tab {
    state: Mutex<State>,
    changed: watch::Sender<()>,
    /// Whether every request of it gets an empty page, and its server never hears of it.
    is_blank: bool,
    /// Held while a setting goes to the tab and to its children, so that two at once don't mix.
    pub(super) setting: tokio::sync::Mutex<()>,
    /// What it shares with the other tabs of its context.
    pub(super) family: Arc<Family>,
}

/// What the tabs of a context have together. A tab's state is locked before this, and never after.
#[derive(Debug, Default)]
pub(super) struct Family {
    /// The origins of the documents that any frame showed, also in the tabs that closed.
    origins: Mutex<Vec<String>>,
    /// The context's own tab and those that [`Page::popup`](super::Page::popup) gave, with their sessions. The
    /// browser has the open ones, and nobody the others.
    tabs: Mutex<Vec<(String, Weak<Tab>)>>,
}

impl Family {
    fn lock<T>(list: &Mutex<T>) -> MutexGuard<'_, T> {
        list.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn origins(&self) -> Vec<String> {
        Self::lock(&self.origins).clone()
    }

    pub(super) fn set_origins(&self, origins: Vec<String>) {
        *Self::lock(&self.origins) = origins;
    }

    fn show(&self, origin: String) {
        let mut origins = Self::lock(&self.origins);
        if !origins.contains(&origin) {
            origins.push(origin);
        }
    }

    pub(super) fn add(&self, session: &str, tab: &Arc<Tab>) {
        let mut tabs = Self::lock(&self.tabs);
        tabs.retain(|(_, tab)| tab.strong_count() > 0);
        tabs.push((session.to_owned(), Arc::downgrade(tab)));
    }

    pub(super) fn tabs(&self) -> Vec<(String, Arc<Tab>)> {
        (Self::lock(&self.tabs).iter())
            .filter_map(|(session, tab)| Some((session.clone(), tab.upgrade()?)))
            .collect()
    }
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
    /// Why the document that Blood Browser still shows isn't the one that Chrome would.
    stale: Option<String>,
    /// Whether the tab is of Blood Browser.
    is_blood: bool,
    /// The loader of the navigation that began last.
    going: String,
    /// The frames of the page, the main one too, and what each asks of the network.
    pub(super) frames: HashMap<String, Requests>,
    /// Whether the network of the page and of all its frames was quiet at once, in the documents there are.
    was_quiet: bool,
    /// Whether a frame went to another process, where scripts for every frame can't reach it.
    pub(super) has_far_frames: bool,
    /// The page's own world in every frame, by its number: the frame, and the name that Chrome takes.
    pub(super) worlds: HashMap<i64, (String, String)>,
    /// The page's own world and this driver's in every frame, also of another process, by the name that Chrome takes.
    inner: HashMap<String, World>,
    /// What the main frame's documents sent to each function of [`Page::listen`](super::Page::listen).
    pub(super) heard: Vec<(String, String)>,
    /// The downloads since a step first asked for one.
    pub(super) downloads: downloads::Downloads,
    /// How many steps are writing the document, and how many times it was opened for one.
    pub(super) writers: usize,
    pub(super) written: usize,
    /// The dialogs of the page and of its frames.
    pub(super) dialogs: dialogs::Dialogs,
    /// The steps that wait for the page to open a tab, and what opened for them.
    pub(super) popups: popups::Popups,
    /// What a drag of the browser carries, once it began.
    pub(super) dragged: Option<Value>,
    /// The credentials of the context, and the requests that got some.
    pub(super) credentials: Vec<HttpCredentials>,
    authenticated: HashSet<String>,
    /// What the test set in the tab, for its workers and its frames in another process.
    pub(super) settings: Vec<Arc<Setting>>,
}

/// How long a frame asks for nothing before Playwright says that its network is idle.
const QUIET: Duration = Duration::from_millis(500);

/// The requests of a frame and of its workers, as Playwright counts them: without the icon of the page, `data:`
/// and streams of events.
#[derive(Debug)]
pub(super) struct Requests {
    /// The ones that go on, with the session that has each.
    open: HashMap<String, Home>,
    /// Since when there is none.
    quiet: Option<Instant>,
    /// The frame it is in. The main one is in none.
    parent: Option<String>,
    /// Where it runs. What another session says of it is old.
    pub(super) home: Home,
}

/// A session: of a child, or the tab's own.
pub(super) type Home = Option<String>;

impl Requests {
    fn new(parent: Option<String>, home: Home) -> Self {
        Self {
            open: HashMap::new(),
            quiet: Some(Instant::now()),
            parent,
            home,
        }
    }

    fn begin(&mut self, id: String, session: Home) {
        self.quiet = None;
        self.open.insert(id, session);
    }

    fn end(&mut self, id: &str) {
        self.open.remove(id);
        self.rest();
    }

    /// Keep only some of the requests.
    fn keep(&mut self, is_kept: impl Fn(&str, &Home) -> bool) {
        self.open.retain(|id, session| is_kept(id, session));
        self.rest();
    }

    /// It is quiet from now on if nothing is left, and if it wasn't before.
    fn rest(&mut self) {
        if self.open.is_empty() {
            self.quiet.get_or_insert_with(Instant::now);
        }
    }

    /// Another document: only its own request, which has the name of its loader, goes on.
    fn restart(&mut self, loader: &str) {
        self.quiet = None;
        self.keep(|id, _| id == loader);
    }

    /// Its document goes on in another session, and what it asked for too.
    fn move_to(&mut self, home: &Home) {
        for session in self.open.values_mut() {
            if *session == self.home {
                session.clone_from(home);
            }
        }
        self.home.clone_from(home);
    }
}

/// A world of a frame, of the page or of this driver.
#[derive(Debug)]
struct World {
    frame: String,
    is_page: bool,
    home: Home,
}

/// Who says an event: a child session of the tab, or none for the tab's own, and the frame that it is of.
#[derive(Debug, Clone, Default)]
pub(super) struct Source {
    pub(super) session: Home,
    pub(super) frame: String,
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
        if self.was_quiet {
            return Some(Instant::now());
        }
        (self.frames.values())
            .map(|frame| frame.quiet.map(|since| since + QUIET))
            .try_fold(Instant::now(), |last, one| Some(last.max(one?)))
    }

    /// Remember whether the network is quiet now, before something changes it.
    fn note_quiet(&mut self) {
        self.was_quiet = (self.quiet_at()).is_some_and(|at| at <= Instant::now());
    }

    /// Take away the frames inside of one.
    fn empty(&mut self, frame: &str) {
        let inside: Vec<String> = (self.frames.iter())
            .filter(|(_, one)| one.parent.as_deref() == Some(frame))
            .map(|(id, _)| id.clone())
            .collect();
        for id in inside {
            self.frames.remove(&id);
            self.empty(&id);
        }
    }

    /// A frame runs in this session from now on. What it asked for before goes on.
    pub(super) fn settle(&mut self, id: &str, parent: Option<String>, home: &Home) {
        self.has_far_frames |= home.is_some();
        if let Some(frame) = self.frames.get_mut(id) {
            frame.move_to(home);
            self.empty(id);
        } else {
            self.note_quiet();
            let frame = Requests::new(parent, home.clone());
            self.frames.insert(id.to_owned(), frame);
        }
    }

    /// A child session is gone, with the frames that still ran in it and what it asked for.
    fn forget(&mut self, session: &Home) {
        let gone: Vec<String> = (self.frames.iter())
            .filter(|(_, frame)| frame.home == *session)
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            self.frames.remove(&id);
            self.empty(&id);
        }
        self.inner.retain(|_, world| world.home != *session);
        for frame in self.frames.values_mut() {
            frame.keep(|_, one| one != session);
        }
    }

    /// A world in the document of a frame, where the frame runs now: the page's own, or this driver's.
    pub(super) fn world_in(&self, frame: &str, is_page: bool) -> Option<Place> {
        let home = &self.frames.get(frame)?.home;
        let is_it = |one: &World| one.frame == frame && one.is_page == is_page && one.home == *home;
        let (world, _) = self.inner.iter().find(|(_, one)| is_it(one))?;
        Some(Place {
            session: home.clone(),
            world: world.clone(),
        })
    }

    /// The frame that a world is of.
    pub(super) fn frame_of(&self, world: &str) -> Option<String> {
        self.inner.get(world).map(|world| world.frame.clone())
    }

    /// Whether the frame is known and runs in another session than the one that speaks of it.
    fn is_elsewhere(&self, frame: &str, session: &Home) -> bool {
        (self.frames.get(frame)).is_some_and(|frame| frame.home != *session)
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

    /// A page didn't load, which leaves Blood Browser where it was. Chrome shows a page of its own.
    fn fail_to_load(&mut self, params: &Value) {
        let error = params["errorText"].as_str().unwrap_or_default();
        let is_going = !self.going.is_empty() && params["requestId"] == self.going.as_str();
        if !self.is_blood || !is_going || params["canceled"] == true || error == "net::ERR_ABORTED"
        {
            return;
        }
        self.stale = Some(format!(
            "{error}: Blood Browser shows the page before it instead of an error, run this test on Chrome"
        ));
        self.url = "chrome-error://chromewebdata/".into();
        self.ends.push(End::Document {
            loader: std::mem::take(&mut self.going),
            is_failure: true,
        });
        self.stay();
    }

    /// An error when Chrome would show another document.
    pub(super) fn fresh(&self) -> Result<(), Error> {
        let stale = self.stale.clone();
        stale.map_or(Ok(()), |reason| Err(Error::Navigation(reason)))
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

    /// The URL of a page that loaded, with the number of navigations it had, when that isn't `seen`.
    pub(super) fn loaded(&self, seen: Option<usize>) -> Option<(usize, String)> {
        let is_new = seen != Some(self.ends.len()) && self.lifecycle.contains("load");
        is_new.then(|| (self.ends.len(), self.url.clone()))
    }

    /// The navigation that began ends without a document.
    fn come_to_nothing(&mut self) {
        if self.is_started {
            self.ends.push(End::Nothing { start: self.starts });
        }
        self.stay();
    }

    /// Keep a setting, in the place of the one before it. Scripts add up.
    pub(super) fn keep(&mut self, setting: Arc<Setting>) {
        if setting.method != "Page.addScriptToEvaluateOnNewDocument" {
            self.settings.retain(|kept| kept.method != setting.method);
        }
        self.settings.push(setting);
    }

    /// What to answer to a server that asks who it is. One that refuses the credentials asks again, and its
    /// refusal is the page then. A proxy never gets those of a site.
    pub(super) fn authenticate(&mut self, params: &Value) -> Value {
        let id = params["requestId"].as_str().unwrap_or_default();
        let answer = if params["authChallenge"]["source"] == "Proxy" {
            json!({ "response": "Default" })
        } else if self.authenticated.contains(id) {
            json!({ "response": "CancelAuth" })
        } else {
            let origin = origin(params["request"]["url"].as_str().unwrap_or_default());
            let is_for = |one: &&HttpCredentials| one.origin.is_none() || one.origin == origin;
            match self.credentials.iter().find(is_for) {
                Some(one) => {
                    self.authenticated.insert(id.to_owned());
                    json!({ "response": "ProvideCredentials", "username": one.username, "password": one.password })
                }
                None => json!({ "response": "Default" }),
            }
        };
        json!({ "requestId": id, "authChallengeResponse": answer })
    }

    /// Whether the page is about to be replaced.
    pub(super) const fn is_leaving(&self) -> bool {
        self.is_scheduled || self.is_started
    }

    /// What the events say of the frames inside of the page, and of the worlds of all.
    fn follow_frames(&mut self, source: &Source, event: &str, params: &Value) {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        match event {
            "Runtime.executionContextCreated" => {
                let context = &params["context"];
                let is_page = context["auxData"]["isDefault"] == true;
                if let Some(frame) = context["auxData"]["frameId"].as_str()
                    && (is_page || context["name"] == WORLD)
                {
                    let world = World {
                        frame: frame.to_owned(),
                        is_page,
                        home: source.session.clone(),
                    };
                    self.inner.insert(text(&context["uniqueId"]), world);
                }
                // A child has numbers of its own.
                if source.session.is_none()
                    && is_page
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
                if let Some(world) = params["executionContextUniqueId"].as_str() {
                    self.inner.remove(world);
                }
                if source.session.is_none() {
                    let number = params["executionContextId"].as_i64();
                    self.worlds.retain(|known, _| Some(*known) != number);
                }
            }
            "Runtime.executionContextsCleared" => {
                self.inner.retain(|_, world| world.home != source.session);
                if source.session.is_none() {
                    self.worlds.clear();
                }
            }
            "Page.frameAttached" => {
                let parent = params["parentFrameId"].as_str().map(str::to_owned);
                self.settle(&text(&params["frameId"]), parent, &source.session);
            }
            "Network.requestWillBeSent" => {
                let url = params["request"]["url"].as_str().unwrap_or_default();
                let is_counted = params["type"] != "EventSource"
                    && !url.starts_with("data:")
                    && !url.ends_with("/favicon.ico");
                // A worker's have no frame: they are of the one that it is in.
                let frame = params["frameId"].as_str().unwrap_or(&source.frame);
                if is_counted && self.frames.contains_key(frame) {
                    self.note_quiet();
                    if let Some(frame) = self.frames.get_mut(frame) {
                        frame.begin(text(&params["requestId"]), source.session.clone());
                    }
                }
            }
            "Network.loadingFinished" | "Network.loadingFailed" => {
                let id = params["requestId"].as_str().unwrap_or_default();
                // Another session may say it than the one that said it began.
                for frame in self.frames.values_mut() {
                    frame.end(id);
                }
            }
            "Page.frameDetached" => {
                let id = text(&params["frameId"]);
                let is_swap = params["reason"] == "swap";
                self.has_far_frames |= is_swap;
                if !self.is_elsewhere(&id, &source.session) {
                    self.empty(&id);
                    // One that only changes its process stays, with what it asks for.
                    if !is_swap {
                        self.frames.remove(&id);
                    }
                }
            }
            "Page.frameNavigated" => {
                let id = text(&params["frame"]["id"]);
                if self.is_elsewhere(&id, &source.session) {
                    return;
                }
                if id == self.frame {
                    self.has_far_frames = false;
                    self.frames.retain(|frame, _| *frame == id);
                }
                let loader = params["frame"]["loaderId"].as_str().unwrap_or_default();
                self.was_quiet = false;
                let parent = params["frame"]["parentId"].as_str().map(str::to_owned);
                (self.frames.entry(id))
                    .or_insert_with(|| Requests::new(parent, source.session.clone()))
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
    pub(super) fn new(frame: &str, is_blood: bool) -> Self {
        Self {
            state: Mutex::new(State {
                frame: frame.to_owned(),
                is_blood,
                url: "about:blank".into(),
                frames: HashMap::from([(frame.to_owned(), Requests::new(None, None))]),
                ..State::default()
            }),
            changed: watch::channel(()).0,
            is_blank: false,
            setting: tokio::sync::Mutex::default(),
            family: Arc::default(),
        }
    }

    /// Another one of the same context.
    pub(super) fn beside(&self, frame: &str) -> Self {
        Self {
            family: Arc::clone(&self.family),
            ..Self::new(frame, self.state().is_blood)
        }
    }

    /// One whose requests get an empty page.
    pub(super) fn blank(frame: &str) -> Self {
        Self {
            is_blank: true,
            ..Self::new(frame, false)
        }
    }

    /// What to do with a request that Chrome holds: only a blank tab, and one with credentials, asks for that.
    pub(super) fn paused(&self, params: &Value) -> (&'static str, Value) {
        let id = &params["requestId"];
        if !self.is_blank {
            return ("Fetch.continueRequest", json!({ "requestId": id }));
        }
        let answer = json!({
            "requestId": id, "responseCode": 200,
            "responseHeaders": [{ "name": "Content-Type", "value": "text/html" }],
            // <html></html>
            "body": "PGh0bWw+PC9odG1sPg==",
        });
        ("Fetch.fulfillRequest", answer)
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

    /// Wait for one of the worlds of the document. There is none in a page that didn't load on Blood Browser.
    pub(super) async fn world(
        &self,
        read: impl Fn(&State) -> &Option<String> + Send + Sync,
    ) -> Result<String, Error> {
        self.wait(|state| {
            let world = || read(state).clone().map(Ok);
            state
                .fresh()
                .map_or_else(|error| Some(Err(error)), |()| world())
        })
        .await?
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

    /// Wake whoever waits, after something else than an event changed the state.
    pub(super) fn notify(&self) {
        self.changed.send_replace(());
    }

    /// An error once the tab is closed.
    pub(super) fn check(&self) -> Result<(), Error> {
        match &self.state().closed {
            Some(reason) => Err(Error::Closed(reason.clone())),
            None => Ok(()),
        }
    }

    /// What Chrome answered. When it refuses a command because the tab was closed meanwhile, that is the error.
    pub(super) fn answered<T>(&self, answer: Result<T, Error>) -> Result<T, Error> {
        if matches!(answer, Err(Error::Protocol { .. })) {
            self.check()?;
        }
        answer
    }

    pub(super) fn close(&self, reason: &str) {
        self.state().closed.get_or_insert_with(|| reason.to_owned());
        self.changed.send_replace(());
    }

    /// What the browser says of its tabs and its downloads, whosever they are.
    pub(super) fn follow_downloads(&self, event: &str, params: &Value) {
        let is_own = {
            let state = &mut *self.state();
            (state.downloads).follow(event, params, |frame| state.frames.contains_key(frame))
        };
        if is_own {
            self.changed.send_replace(());
        }
    }

    /// A child session is gone.
    pub(super) fn forget(&self, session: &str) {
        self.state().forget(&Some(session.to_owned()));
        self.changed.send_replace(());
    }

    pub(super) fn receive(&self, source: &Source, event: &str, params: &Value) {
        let mut state = self.state();
        state.follow_frames(source, event, params);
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
            "Runtime.executionContextsCleared" if source.session.is_none() => {
                state.page_world = None;
                state.driver_world = None;
            }
            "Page.frameNavigated" => {
                let frame = &params["frame"];
                let is_main = is_main(&frame["id"]);
                if let Some(origin) = origin(frame["url"].as_str().unwrap_or_default()) {
                    self.family.show(origin);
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
                state.stale = None;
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
                state.going = params["loaderId"].as_str().unwrap_or_default().to_owned();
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
            | "Network.loadingFinished" => {}
            "Network.loadingFailed" => state.fail_to_load(params),
            // A page can write in its own document for ever, so its events only count for a step.
            "Page.documentOpened" => {
                if state.writers == 0 || !is_main(&params["frame"]["id"]) {
                    return;
                }
                state.written += 1;
                state.lifecycle.clear();
            }
            "Page.windowOpen" => state.popups.ask(params),
            "Page.javascriptDialogClosed" => state.dialogs.close(params),
            "Input.dragIntercepted" => state.dragged = Some(params["data"].clone()),
            _ => return,
        }
        drop(state);
        self.changed.send_replace(());
    }
}

/// The origin of an HTTP(S) URL. Chrome wrote it, so its host is in lower case and has no default port.
pub(super) fn origin(url: &str) -> Option<String> {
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

    use super::{Arc, End, Error, Family, Source, Tab};

    /// Whoever waits may look only after the page went on, and hears how the first navigation ended.
    #[test]
    fn a_navigation_that_came_to_nothing_is_not_hidden_by_a_later_one() {
        let tab = Tab::new("main", false);
        let before = tab.state().before();
        let begin = || {
            let begun = json!({ "frameId": "main", "navigationType": "differentDocument" });
            tab.receive(&Source::default(), "Page.frameStartedNavigating", &begun);
        };
        let stop = || {
            tab.receive(
                &Source::default(),
                "Page.frameStoppedLoading",
                &json!({ "frameId": "main" }),
            )
        };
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
        tab.receive(
            &Source::default(),
            "Page.frameNavigated",
            &json!({ "frame": frame }),
        );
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
        let tab = Tab::new("main", false);
        let begun = json!({ "frameId": "main", "navigationType": "reload", "loaderId": "a" });
        tab.receive(&Source::default(), "Page.frameStartedNavigating", &begun);
        let before = tab.state().before();
        tab.receive(
            &Source::default(),
            "Page.frameStoppedLoading",
            &json!({ "frameId": "main" }),
        );
        assert!(tab.state().since(before).next().is_none());

        tab.receive(&Source::default(), "Page.frameStartedNavigating", &begun);
        let frame = json!({ "id": "main", "loaderId": "a", "url": "http://localhost/a" });
        tab.receive(
            &Source::default(),
            "Page.frameNavigated",
            &json!({ "frame": frame }),
        );
        let moved = json!({ "frameId": "main", "url": "http://localhost/b" });
        tab.receive(&Source::default(), "Page.navigatedWithinDocument", &moved);
        let state = tab.state();
        assert!(matches!(
            state.since(before).next(),
            Some(End::Document { .. })
        ));
    }

    /// A step through the history may stay in the document, and a reload never does.
    #[test]
    fn a_page_that_moves_does_not_end_its_reload() {
        let tab = Tab::new("main", false);
        let before = tab.state().before();
        let moved = json!({ "frameId": "main", "url": "http://localhost/b" });
        tab.receive(&Source::default(), "Page.navigatedWithinDocument", &moved);
        assert!(tab.state().reloaded(before).is_none());
        assert!(matches!(
            tab.state().since(before).next(),
            Some(End::Within)
        ));

        let begun = json!({ "frameId": "main", "navigationType": "reload" });
        tab.receive(&Source::default(), "Page.frameStartedNavigating", &begun);
        tab.receive(
            &Source::default(),
            "Page.frameStoppedLoading",
            &json!({ "frameId": "main" }),
        );
        assert!(matches!(
            tab.state().reloaded(before),
            Some(End::Nothing { .. })
        ));
    }

    /// Tabs that closed don't pile up in a context that opens many.
    #[test]
    fn a_family_forgets_the_tabs_that_nobody_has() {
        let own = Arc::new(Tab::new("main", false));
        own.family.add("main", &own);
        for _ in 0..5 {
            own.family.add("popup", &Arc::new(own.beside("popup")));
        }
        assert_eq!(own.family.tabs().len(), 1);
        assert_eq!(Family::lock(&own.family.tabs).len(), 2);
    }
}
