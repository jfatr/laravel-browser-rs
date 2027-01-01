use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Value, json};

use super::chrome::{Browser, GONE, Undo, parse};
use super::context::{ContextOptions, Device, metrics};
use super::frames::{Path as Frames, is_gone, within};
use super::popups::Holder;
use super::tab::{End, Home, SELECTORS, Setting, Tab, WORLD, thrown};
use super::{Error, files, keyboard};

/// How long a step's answer may take beyond the step's own time.
pub(super) const MARGIN: Duration = Duration::from_millis(500);

/// How long the browser may take to begin a navigation that the page asked for.
const ASKED: Duration = Duration::from_millis(500);

/// Something the page wrote to its console.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConsoleMessage {
    /// Its type, such as `log`, `error` or `warning`.
    pub kind: String,
    /// Its text.
    pub text: String,
}

/// A button of the mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Button {
    /// The main one.
    #[default]
    Left,
    /// The one of the context menu.
    Right,
    /// The wheel.
    Middle,
}

/// How [`Page::click_with`] clicks.
#[derive(Debug, Clone)]
pub struct Click {
    /// The button.
    pub button: Button,
    /// How many times, such as 2 for a double click.
    pub count: u8,
    /// Keys held meanwhile: `Alt`, `Control`, `Meta` or `Shift`.
    pub modifiers: Vec<&'static str>,
    /// Click without waiting until the element can take it.
    pub force: bool,
}

impl Default for Click {
    fn default() -> Self {
        Self {
            button: Button::Left,
            count: 1,
            modifiers: Vec::new(),
            force: false,
        }
    }
}

/// What [`Page::wait_for_state`] waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// It has a size and isn't hidden by a style.
    Visible,
    /// It isn't visible, or isn't there any more.
    Hidden,
    /// It keeps its place.
    Stable,
    /// It isn't disabled.
    Enabled,
    /// It is disabled.
    Disabled,
    /// It is enabled and not read-only.
    Editable,
}

/// The place of an element in the window, in pixels of CSS.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    /// From the left.
    pub x: f64,
    /// From the top.
    pub y: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
}

/// How far a document has to be loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Ready {
    /// The page shows it.
    Commit,
    /// Its `DOMContentLoaded` event.
    DomContentLoaded,
    /// Its `load` event.
    #[default]
    Load,
    /// No request for half a second. With [`ContextOptions::follows_network`] none of its frames and workers either,
    /// wherever they run.
    NetworkIdle,
}

impl Ready {
    /// Chrome's name of the event. `commit` can come before the document is shown.
    pub(super) fn is_met(self, seen: &std::collections::HashSet<String>) -> bool {
        match self {
            Self::Commit => true,
            Self::DomContentLoaded => seen.contains("DOMContentLoaded"),
            Self::Load => seen.contains("load"),
            Self::NetworkIdle => seen.contains("networkIdle"),
        }
    }
}

/// The tab of a [`Context`](super::Context).
///
/// Selectors are Playwright's, as `selectors.js` reads them, joined by `>>`:
/// - CSS across shadow roots, with `:has()`, `:is()`, `:not()`, `:scope`, `:visible`, `:has-text()`,
///   `:text()`, `:text-is()`, `:text-matches()` and `:nth-match()` anywhere in it;
/// - `text=`, `role=`, `xpath=`, `id=`, `data-testid=`, `data-test-id=`, `data-test=`, `nth=` and
///   `visible=`;
/// - what Playwright's `getBy...` and `filter` write: `internal:role=`, `text=`, `label=`, `attr=`,
///   `testid=`, `has-text=`, `has-not-text=`, `has=`, `has-not=`, `and=`, `or=` and `chain=`.
///
/// `internal:control=enter-frame` goes into a frame, as [`Page::frame`] does.
///
/// `:near()` and the other pseudo-classes about places, `:light()` and `*` to capture a part are
/// missing. They, a role that doesn't exist and anything else unknown are an [`Error::Selector`].
///
/// Every step waits for its element and fails with an [`Error`] when two match.
#[derive(Debug)]
pub struct Page {
    browser: Browser,
    session: String,
    /// The number of its context.
    context: String,
    /// Held while a step waits for a download.
    downloading: tokio::sync::Mutex<()>,
    /// The number of its window.
    window: Value,
    pub(super) tab: Arc<Tab>,
    pub(super) options: ContextOptions,
    timeout: Mutex<Duration>,
    held: Mutex<keyboard::Held>,
    /// How many times a step aimed.
    aims: AtomicU64,
    /// How long a navigation that names no limit waits.
    navigation_timeout: Mutex<Duration>,
    /// For a tab that a page opened, whose session goes with this.
    _holder: Option<Holder>,
}

/// A world to run a script in: its name, and the session of the process that has it, or none for the tab's own.
#[derive(Debug, Clone)]
pub(super) struct Place {
    pub(super) session: Home,
    pub(super) world: String,
}

/// Whether the document that ran a command was replaced before it answered.
pub(super) fn is_replaced(error: &Error) -> bool {
    matches!(error, Error::Protocol { message, .. } if [
        "Execution context was destroyed",
        "Cannot find context",
        "uniqueContextId not found",
        GONE,
        "Promise was collected",
    ]
    .iter()
    .any(|known| message.contains(known)))
}

/// What an operation throws in a world without `page.js`.
const NO_SCRIPT: &str = "ReferenceError: __direct is not defined";

pub(super) fn late(what: &str, limit: Duration) -> Error {
    Error::Timeout(format!("{what}: {} ms exceeded", limit.as_millis()))
}

/// Playwright's zero, which is no limit for a navigation.
pub(super) const fn or_forever(limit: Duration) -> Duration {
    if limit.is_zero() {
        Duration::MAX
    } else {
        limit
    }
}

impl Page {
    pub(super) const fn new(
        browser: Browser,
        session: String,
        context: String,
        window: Value,
        tab: Arc<Tab>,
        options: ContextOptions,
    ) -> Self {
        Self {
            browser,
            session,
            context,
            downloading: tokio::sync::Mutex::const_new(()),
            window,
            tab,
            navigation_timeout: Mutex::new(options.timeout),
            timeout: Mutex::new(options.timeout),
            held: Mutex::new(keyboard::Held::new()),
            aims: AtomicU64::new(0),
            options,
            _holder: None,
        }
    }

    pub(super) fn is_on_blood(&self) -> bool {
        self.browser.chrome.is_blood
    }

    /// Another tab of the same context.
    pub(super) fn beside(
        &self,
        browser: Browser,
        session: String,
        window: Value,
        tab: Arc<Tab>,
        options: ContextOptions,
        holder: Holder,
    ) -> Self {
        Self {
            _holder: Some(holder),
            ..Self::new(browser, session, self.context.clone(), window, tab, options)
        }
    }

    pub(super) const fn browser(&self) -> &Browser {
        &self.browser
    }

    pub(super) fn chrome(&self) -> &super::chrome::Chrome {
        &self.browser.chrome
    }

    pub(super) fn context(&self) -> &str {
        &self.context
    }

    pub(super) const fn downloading(&self) -> &tokio::sync::Mutex<()> {
        &self.downloading
    }

    /// The keys that [`hold_key`](Self::hold_key) holds.
    pub(super) fn held(&self) -> MutexGuard<'_, keyboard::Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How long a step waits, from [`ContextOptions::timeout`] or [`set_timeout`](Self::set_timeout).
    pub fn timeout(&self) -> Duration {
        *self.timeout.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How long each later step waits, but for navigations and assertions.
    pub fn set_timeout(&self, limit: Duration) {
        *self.timeout.lock().unwrap_or_else(PoisonError::into_inner) = limit;
    }

    pub(super) const fn tab(&self) -> &Arc<Tab> {
        &self.tab
    }

    pub(super) async fn clear_cache(&self) -> Result<(), Error> {
        self.ask("Network.clearBrowserCache", json!({}))
            .await
            .map(drop)
    }

    pub(super) fn send(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, Error>> + Send + use<> {
        // It goes out now, in its order, and not when somebody waits for the answer.
        let tab = Arc::clone(&self.tab);
        let sent =
            (tab.check()).map(|()| (self.browser.chrome).send(Some(&self.session), method, params));
        async move { tab.answered(sent?.await) }
    }

    /// The same, to a frame that may have a session of its own.
    pub(super) fn send_to(
        &self,
        session: &Home,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, Error>> + Send + use<> {
        let tab = Arc::clone(&self.tab);
        let session = session.as_deref().unwrap_or(&self.session);
        let sent = (tab.check()).map(|()| self.browser.chrome.send(Some(session), method, params));
        async move { tab.answered(sent?.await) }
    }

    /// Send a command that begins something in the page, which `undo` ends when nobody takes the answer.
    pub(super) async fn make(
        &self,
        method: &'static str,
        params: Value,
        undo: Undo,
    ) -> Result<Value, Error> {
        self.tab.check()?;
        let made = (self.browser.chrome).make(Some(&self.session), method, params, undo);
        self.tab.answered(made.await)
    }

    /// End what [`Page::make`] began, from its answer.
    pub(super) fn end(&self, made: &Value, undo: Undo) {
        undo(&self.browser.chrome, Some(&self.session), made);
    }

    /// Send a command that is no step of its own, and wait for its answer as long as a step does.
    pub(super) async fn ask(&self, method: &'static str, params: Value) -> Result<Value, Error> {
        let limit = self.timeout();
        tokio::time::timeout(limit + MARGIN, self.send(method, params))
            .await
            .map_err(|_| late(method, limit))?
    }

    /// The same, in a step that has until `deadline`.
    pub(super) async fn ask_by(
        &self,
        method: &'static str,
        params: Value,
        deadline: Deadline,
    ) -> Result<Value, Error> {
        tokio::time::timeout(deadline.left(), self.send(method, params))
            .await
            .map_err(|_| deadline.late(method))?
    }

    /// A number for a step of the pointer.
    pub(super) fn next_step(&self) -> u64 {
        self.aims.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// When a step that begins now has to be done, with all its parts.
    pub(super) fn deadline(&self) -> Deadline {
        Deadline::after(self.timeout())
    }

    /// Set something of the tab and of all that runs in it, within the time of a step.
    async fn set(&self, method: &'static str, params: Value) -> Result<(), Error> {
        self.tab.check()?;
        let limit = self.timeout();
        let setting = Arc::new(Setting { method, params });
        let set = (self.browser.chrome).set(&self.session, &self.tab, &setting);
        let set = tokio::time::timeout(limit + MARGIN, set)
            .await
            .map_err(|_| late(method, limit))?;
        self.tab.answered(set)
    }

    /// This driver's world in the current document. The empty document that a tab begins with gets one
    /// when a step asks for it, because most tests go somewhere else first.
    pub(super) async fn world(&self) -> Result<String, Error> {
        let frame = {
            let state = self.tab.state();
            let is_first = !state.has_document() && state.driver_world.is_none();
            is_first.then(|| state.frame.clone())
        };
        if let Some(frame) = frame {
            let created = json!({ "frameId": frame, "worldName": WORLD });
            let created = self.send("Page.createIsolatedWorld", created).await?;
            let script = self.browser.chrome.script();
            let script =
                json!({ "expression": script, "contextId": created["executionContextId"] });
            self.send("Runtime.evaluate", script).await?;
        }
        self.tab.world(|state| &state.driver_world).await
    }

    /// Run an operation of `page.js`, again in the next document when a navigation replaces this one.
    /// No operation acts on the page before it answers, except `fill` and `select`, which would
    /// have acted on a document that's gone.
    pub(super) async fn run(
        &self,
        operation: &str,
        argument: Value,
        limit: Duration,
    ) -> Result<Value, Error> {
        self.run_until(operation, argument, limit, limit + MARGIN)
            .await
    }

    /// The same, for a page that may take until `answer` to say what it saw within `limit`.
    pub(super) async fn run_until(
        &self,
        operation: &str,
        mut argument: Value,
        limit: Duration,
        answer: Duration,
    ) -> Result<Value, Error> {
        let frames = argument["selector"].as_str().map(Frames::of).transpose()?;
        if let Some(Some(path)) = frames {
            argument["selector"] = json!(path.inside);
            return self
                .run_inside(&path.frames, operation, argument, limit, answer)
                .await;
        }
        let deadline = Instant::now() + limit;
        let attempt = async {
            loop {
                let world = self.world().await?;
                let left = deadline.saturating_duration_since(Instant::now());
                argument["timeout"] = json!(left.as_secs_f64() * 1000.0);
                let place = Place {
                    session: None,
                    world,
                };
                match self.ask_world(&place, operation, &argument).await {
                    Err(error) if is_replaced(&error) => {
                        if Instant::now() >= deadline {
                            return Err(late(&format!("{operation}, the page left"), limit));
                        }
                        self.forget(&place.world);
                    }
                    reply => return reply,
                }
            }
        };
        let reply = tokio::time::timeout(answer, attempt)
            .await
            .map_err(|_| late(&format!("{operation}, the page didn't answer"), answer))??;
        done(reply)
    }

    /// Run an operation once, in the document of a place. One that is gone is an error.
    pub(super) async fn run_in(
        &self,
        place: &Place,
        operation: &str,
        argument: &Value,
    ) -> Result<Value, Error> {
        done(self.ask_world(place, operation, argument).await?)
    }

    /// Chrome's reply to an operation. A world that has less than it needs gets that first: `selectors.js`, or all
    /// of it, when whoever made the world left before it loaded `page.js`. The operation did nothing until then.
    pub(super) async fn ask_world(
        &self,
        place: &Place,
        operation: &str,
        argument: &Value,
    ) -> Result<Value, Error> {
        let run = format!("__direct.run({}, {argument})", Value::from(operation));
        loop {
            let run = json!({
                "expression": run, "uniqueContextId": place.world, "awaitPromise": true, "returnByValue": true,
            });
            let reply = self
                .send_to(&place.session, "Runtime.evaluate", run)
                .await?;
            let thrown = reply["exceptionDetails"]["exception"]["description"].as_str();
            let missing = if reply["result"]["value"]["kind"] == "load" {
                SELECTORS
            } else if thrown.is_some_and(|thrown| thrown.starts_with(NO_SCRIPT)) {
                self.chrome().script()
            } else {
                return Ok(reply);
            };
            let script = json!({ "expression": missing, "uniqueContextId": place.world });
            let loaded = self.send_to(&place.session, "Runtime.evaluate", script);
            let loaded = loaded.await?;
            if !loaded["exceptionDetails"].is_null() {
                return Ok(loaded);
            }
        }
    }

    /// The event that a world is gone may come after the error that says so.
    fn forget(&self, world: &str) {
        let mut state = self.tab.state();
        if state.driver_world.as_deref() == Some(world) {
            state.driver_world = None;
        }
    }

    /// A look at the page as it is now, which Playwright sends without a limit: an answer within the margin
    /// is good.
    pub(super) async fn act(&self, operation: &str, argument: Value) -> Result<Value, Error> {
        self.run(operation, argument, self.timeout()).await
    }

    /// A step, or a part of one, that has until `deadline`: what the page did after it is late.
    pub(super) async fn act_by(
        &self,
        operation: &str,
        argument: Value,
        deadline: Deadline,
    ) -> Result<Value, Error> {
        let done = self.run(operation, argument, deadline.left()).await?;
        if deadline.is_over() {
            return Err(deadline.late(&format!("{operation}, the page answered late")));
        }
        Ok(done)
    }

    /// An assertion looks for the last time once its time is over. A page that is busy just then, as one that
    /// renders on a loaded machine is, has the time of an action to answer: Playwright waits for the look that
    /// it began, too.
    async fn expect(&self, operation: &str, argument: Value) -> Result<(), Error> {
        let limit = self.options.assertion_timeout;
        let answer = limit.max(self.timeout()) + MARGIN;
        self.run_until(operation, argument, limit, answer)
            .await
            .map(drop)
    }

    /// Send input and wait until the page handled all of it. A page that input takes away handled it.
    pub(super) async fn input(
        &self,
        commands: Vec<(&'static str, Value)>,
        deadline: Deadline,
    ) -> Result<(), Error> {
        let replies: Vec<_> = commands
            .into_iter()
            .map(|(method, params)| self.send(method, params))
            .collect();
        let handled = async {
            for reply in replies {
                match reply.await {
                    Err(error) if !is_replaced(&error) => return Err(error),
                    _ => {}
                }
            }
            Ok(())
        };
        tokio::time::timeout(deadline.left(), handled)
            .await
            .map_err(|_| deadline.late("the page didn't take the input"))?
    }

    /// Wait until the navigation that a step asked for shows its document, as Playwright's actions do.
    pub(super) async fn arrive(&self, deadline: Deadline) -> Result<(), Error> {
        // The browser's process may say that it began a navigation after the page's process answered.
        // One it refuses, such as by a policy, never begins.
        let is_asked = self.tab.state().is_asked;
        if is_asked {
            let begun = self.tab.wait(|state| (!state.is_asked).then_some(()));
            let wait = deadline.within(ASKED);
            match tokio::time::timeout(wait, begun).await {
                Ok(begun) => begun?,
                Err(_) if wait == ASKED => self.tab.state().is_asked = false,
                // It may begin yet: the next step waits for it.
                Err(_) => return Err(deadline.late("waiting for scheduled navigations")),
            }
        }
        let arrived = self.tab.wait(|state| (!state.is_leaving()).then_some(()));
        tokio::time::timeout(deadline.left(), arrived)
            .await
            .map_err(|_| deadline.late("waiting for scheduled navigations"))?
    }

    // --- Navigation -------------------------------------------------------------------------------

    /// How long [`goto`](Self::goto), [`reload`](Self::reload), [`back`](Self::back) and
    /// [`forward`](Self::forward) wait from now on, as Playwright's default navigation timeout. Zero
    /// waits without a limit. It begins as [`ContextOptions::timeout`], and changes no other step.
    pub fn set_navigation_timeout(&self, limit: Duration) {
        *self.navigation_timeout.lock().unwrap() = limit;
    }

    /// What [`set_navigation_timeout`](Self::set_navigation_timeout) says.
    pub fn navigation_timeout(&self) -> Duration {
        *self.navigation_timeout.lock().unwrap()
    }

    /// Load `url` and wait for its `load` event.
    pub async fn goto(&self, url: &str) -> Result<(), Error> {
        self.goto_until(url, Ready::Load, self.navigation_timeout())
            .await
    }

    /// Load `url` and wait until it is `ready`, for up to `limit`, or without one when it is zero.
    pub async fn goto_until(&self, url: &str, ready: Ready, limit: Duration) -> Result<(), Error> {
        self.load(url, "Page.navigate", json!({ "url": url }), ready, limit)
            .await
    }

    /// Wait until the current document is `ready`.
    pub async fn wait_until(&self, ready: Ready) -> Result<(), Error> {
        let limit = self.timeout();
        let reached = async {
            if ready == Ready::NetworkIdle && self.options.follows_network {
                return self.tab.quiet().await;
            }
            self.tab
                .wait(|state| ready.is_met(&state.lifecycle).then_some(()))
                .await
        };
        tokio::time::timeout(limit, reached)
            .await
            .map_err(|_| late(&format!("waiting until {ready:?}"), limit))?
    }

    /// Go back in the tab's history. Does nothing on its first page.
    pub async fn back(&self) -> Result<(), Error> {
        self.travel(-1).await
    }

    /// Go forward in the tab's history. Does nothing on its last page.
    pub async fn forward(&self) -> Result<(), Error> {
        self.travel(1).await
    }

    async fn travel(&self, steps: i64) -> Result<(), Error> {
        self.tab.state().fresh()?;
        let arrived = async {
            let history = self.send("Page.getNavigationHistory", json!({})).await?;
            let at = history["currentIndex"].as_i64().unwrap_or_default() + steps;
            let entry = usize::try_from(at)
                .ok()
                .and_then(|at| history["entries"].get(at));
            let Some(entry) = entry else {
                return Ok(());
            };
            let before = self.tab.state().before();
            let id = json!({ "entryId": entry["id"] });
            self.send("Page.navigateToHistoryEntry", id).await?;
            let url = entry["url"].as_str().unwrap_or_default();
            self.tab
                .wait(|state| state.since(before).next().map(|end| end.arrival(url)))
                .await??;
            // Within the document too, which may still be loading.
            self.tab
                .wait(|state| Ready::Load.is_met(&state.lifecycle).then_some(()))
                .await
        };
        let limit = self.navigation_timeout();
        tokio::time::timeout(or_forever(limit), arrived)
            .await
            .map_err(|_| late("going through the history", limit))?
    }

    /// Load the page again.
    pub async fn reload(&self) -> Result<(), Error> {
        self.tab.state().fresh()?;
        let url = self.url();
        self.load(
            &url,
            "Page.reload",
            json!({}),
            Ready::Load,
            self.navigation_timeout(),
        )
        .await
    }

    async fn load(
        &self,
        url: &str,
        method: &'static str,
        params: Value,
        ready: Ready,
        limit: Duration,
    ) -> Result<(), Error> {
        let is_followed = ready == Ready::NetworkIdle && self.options.follows_network;
        let before = self.tab.state().before();
        let loaded = async {
            let reply = self.send(method, params).await?;
            if let Some(error) = reply["errorText"].as_str() {
                return Err(Error::Navigation(format!("{error} at {url}")));
            }
            let loader = reply["loaderId"].as_str();
            self.tab
                .wait(|state| match loader {
                    Some(loader) => state.document(before).map(|first| {
                        // Another document came first, such as one that the page went to by itself.
                        (first == loader).then_some(()).ok_or_else(|| {
                            Error::Navigation(format!(
                                "navigating to {url} was interrupted by another navigation"
                            ))
                        })
                    }),
                    None if method == "Page.reload" => {
                        state.reloaded(before).map(|end| end.arrival(url))
                    }
                    // Another fragment of the same page loads nothing.
                    None => (state.since(before))
                        .any(|end| matches!(end, End::Within))
                        .then_some(Ok(())),
                })
                .await??;
            // The page may have gone on to another document since, which is the one to wait for then.
            if is_followed {
                return self.tab.quiet().await;
            }
            self.tab
                .wait(|state| ready.is_met(&state.lifecycle).then_some(()))
                .await
        };
        match tokio::time::timeout(or_forever(limit), loaded).await {
            Ok(result) => result,
            Err(_) => {
                drop(self.send("Page.stopLoading", json!({})));
                Err(late(
                    &format!("navigating to {url}, waiting until {ready:?}"),
                    limit,
                ))
            }
        }
    }

    /// Whether the page is on its way to another document.
    pub fn is_leaving(&self) -> bool {
        self.tab.state().is_leaving()
    }

    /// The page's URL, from the events of its navigations.
    pub fn url(&self) -> String {
        self.tab.state().url.clone()
    }

    /// Wait until the page's path, without the query string, is `path`.
    pub async fn assert_path(&self, path: &str) -> Result<(), Error> {
        let limit = self.options.assertion_timeout;
        let reached = self.tab.wait(|state| is_at(&state.url, path).then_some(()));
        tokio::time::timeout(limit, reached).await.map_err(|_| {
            Error::Assertion(format!(
                "expected the path {path}, but the URL was {} after {} ms",
                self.url(),
                limit.as_millis()
            ))
        })?
    }

    // --- Actions ----------------------------------------------------------------------------------

    /// Click the element `selector` matches, once it is visible, enabled, still and not covered.
    pub async fn click(&self, selector: &str) -> Result<(), Error> {
        self.click_with(selector, &Click::default()).await
    }

    /// Click with another button, more than once or with keys held.
    pub async fn click_with(&self, selector: &str, click: &Click) -> Result<(), Error> {
        self.click_by(selector, click, self.deadline()).await
    }

    async fn click_by(
        &self,
        selector: &str,
        click: &Click,
        deadline: Deadline,
    ) -> Result<(), Error> {
        let keys = keyboard::hold(&self.held(), &click.modifiers)?;
        let button = match click.button {
            Button::Left => "left",
            Button::Right => "right",
            Button::Middle => "middle",
        };
        let aim = json!({ "enabled": true, "force": click.force, "events": "mouse" });
        self.point_at("click", selector, aim, deadline, |point, _| {
            let mouse = |kind: &str, button: &str, count: u8| {
                (
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": kind,
                        "x": point[0],
                        "y": point[1],
                        "button": button,
                        "clickCount": count,
                        "modifiers": keys.modifiers,
                    }),
                )
            };
            let mut commands = key_commands(keys.down.clone());
            commands.push(mouse("mouseMoved", "none", 0));
            for count in 1..=click.count {
                commands.push(mouse("mousePressed", button, count));
                commands.push(mouse("mouseReleased", button, count));
            }
            commands.extend(key_commands(keys.up.clone()));
            commands
        })
        .await
        .map(drop)
    }

    /// Move the pointer over an element.
    pub async fn hover(&self, selector: &str) -> Result<(), Error> {
        let aim = json!({ "enabled": false, "events": "hover" });
        let deadline = self.deadline();
        self.point_at("hover", selector, aim, deadline, |point, _| {
            vec![self.mouse("mouseMoved", point, "none", 0)]
        })
        .await
        .map(drop)
    }

    /// Aim at an element, send the input that `commands` gives for the point and the number of the try, and
    /// look where the events that `aim` names landed. It tries again while something else gets them, which the
    /// page doesn't hear of. Gives the point.
    pub(super) async fn point_at(
        &self,
        step: &str,
        selector: &str,
        mut aim: Value,
        deadline: Deadline,
        commands: impl Fn(&Value, usize) -> Vec<(&'static str, Value)> + Send + Sync,
    ) -> Result<Value, Error> {
        if let Some(path) = Frames::of(selector)? {
            return self
                .point_inside(step, &path, aim, deadline, commands)
                .await;
        }
        aim["selector"] = json!(selector);
        aim["steady"] = json!(self.options.steady);
        for number in 0.. {
            let guard = Guard::new(self);
            aim["step"] = json!(guard.step);
            let point = self.act_by("aim", aim.clone(), deadline).await?["point"].take();
            self.input(commands(&point, number), deadline).await?;
            let own = json!({ "step": guard.step });
            let landed = self.act_by("landed", own, deadline).await?;
            guard.landed();
            if step != "drag" {
                self.arrive(deadline).await?;
            }
            match landed.as_str() {
                Some(obstacle) if obstacle != "done" => {
                    // With no limit too, or it would try without an end.
                    if deadline.left().is_zero() {
                        return Err(deadline.late(&format!("{step} {selector}, {obstacle}")));
                    }
                }
                _ => return Ok(point),
            }
        }
        unreachable!("it tries until its deadline")
    }

    /// Scroll until the first element that matches now is in the window, once it is still.
    pub async fn scroll_into_view(&self, selector: &str) -> Result<(), Error> {
        self.act_by("scroll", json!({ "selector": selector }), self.deadline())
            .await
            .map(drop)
    }

    /// Wait until the first element that matches now is in a state.
    pub async fn wait_for_state(&self, selector: &str, state: State) -> Result<(), Error> {
        let state = format!("{state:?}").to_lowercase();
        self.act_by(
            "state",
            json!({ "selector": selector, "state": state }),
            self.deadline(),
        )
        .await
        .map(drop)
    }

    /// Give an element the focus.
    pub async fn focus(&self, selector: &str) -> Result<(), Error> {
        self.act_by(
            "focus",
            json!({ "selector": selector, "keep": true }),
            self.deadline(),
        )
        .await
        .map(drop)
    }

    /// Click the button or link whose accessible name contains `text`.
    pub async fn press(&self, text: &str) -> Result<(), Error> {
        self.click(&named(text)).await
    }

    /// Replace the content of a field.
    pub async fn fill(&self, selector: &str, value: &str) -> Result<(), Error> {
        let deadline = self.deadline();
        let wanted = json!({ "selector": selector, "value": value });
        let filled = self.act_by("fill", wanted, deadline).await?;
        if filled["typed"] != true {
            return Ok(());
        }
        if value.is_empty() {
            let events = self.held().press("Delete")?;
            return self.input(key_commands(events), deadline).await;
        }
        let text = json!({ "text": filled["value"].as_str().unwrap_or(value) });
        self.input(vec![("Input.insertText", text)], deadline).await
    }

    /// Blood Browser edits with Meta as with Control, which Chrome does on macOS only.
    pub(super) fn check_keys(&self, keys: &str) -> Result<(), Error> {
        let (held, key) = keys.rsplit_once('+').unwrap_or((keys, ""));
        let edits = ["", "a", "c", "v", "x", "y", "z"].contains(&key.to_lowercase().as_str());
        let is_meta = edits && held.split('+').any(|key| key == "Meta");
        if !self.is_on_blood() || !is_meta || cfg!(target_os = "macos") {
            return Ok(());
        }
        Err(Error::Element(format!(
            "Blood Browser takes {keys} as it does with Control: run this test on Chrome"
        )))
    }

    async fn focus_to_type(
        &self,
        selector: &str,
        text: &str,
        deadline: Deadline,
    ) -> Result<(), Error> {
        let mut wanted = json!({ "selector": selector });
        if self.is_on_blood() {
            wanted["text"] = json!(text);
        }
        self.act_by("focus", wanted, deadline).await.map(drop)
    }

    /// Type `text` where the caret of a field is, key by key: at the start if it wasn't focused.
    pub async fn type_text(&self, selector: &str, text: &str) -> Result<(), Error> {
        let deadline = self.deadline();
        self.focus_to_type(selector, text, deadline).await?;
        let events = keyboard::type_text(&self.held(), text);
        self.input(events, deadline).await?;
        self.settle(deadline).await
    }

    /// Focus an element and press a key, or keys together, such as `Enter` or `Control+A`.
    pub async fn press_key(&self, selector: &str, keys: &str) -> Result<(), Error> {
        self.check_keys(keys)?;
        let events = self.held().press(keys)?;
        let deadline = self.deadline();
        let text = if keys.chars().nth(1).is_none() {
            keys
        } else {
            ""
        };
        self.focus_to_type(selector, text, deadline).await?;
        self.input(key_commands(events), deadline).await?;
        self.settle(deadline).await
    }

    /// Type `text` as [`Page::type_text`] does, with a pause after each letter.
    pub async fn type_slowly(
        &self,
        selector: &str,
        text: &str,
        pause: Duration,
    ) -> Result<(), Error> {
        let deadline = self.deadline();
        self.focus_to_type(selector, text, deadline).await?;
        for letter in text.chars() {
            let events = keyboard::type_text(&self.held(), letter.encode_utf8(&mut [0; 4]));
            self.input(events, deadline).await?;
            tokio::time::timeout(deadline.left(), tokio::time::sleep(pause))
                .await
                .map_err(|_| deadline.late(&format!("typing into {selector}")))?;
        }
        self.settle(deadline).await
    }

    /// Wait for the document of a navigation that keys or a choice asked for.
    pub(super) async fn settle(&self, deadline: Deadline) -> Result<(), Error> {
        self.act_by("landed", json!({}), deadline).await?;
        self.arrive(deadline).await
    }

    /// Select options by value or label.
    pub async fn select(&self, selector: &str, choices: &[&str]) -> Result<Vec<String>, Error> {
        let deadline = self.deadline();
        let wanted = json!({ "selector": selector, "choices": choices });
        let selected = self.act_by("select", wanted, deadline).await?;
        self.settle(deadline).await?;
        Ok(strings(&selected["selected"]))
    }

    /// Give files to a file input, hidden or not, or to the one that a label is for, in place of those it
    /// has. No files clear it.
    ///
    /// The page gets copies of the files as they are now, and the `input` and `change` events that
    /// Playwright sends.
    pub async fn set_input_files(
        &self,
        selector: &str,
        paths: &[impl AsRef<Path> + Sync],
    ) -> Result<(), Error> {
        let files = (paths.iter().map(|path| files::Upload::new(path.as_ref())))
            .collect::<Result<Vec<_>, _>>()?;
        let read: Vec<_> = (files.iter())
            .filter(|file| file.content.is_none())
            .map(|file| file.path.as_path())
            .collect();
        let given: Vec<_> = (files.iter())
            .map(|file| json!({ "name": file.name, "type": files::type_of(&file.name), "content": file.content }))
            .collect();
        // The other half needs no selector, but the frame of this one.
        let frames = Frames::frames(selector)?;
        let given = json!({ "files": given, "selector": within(selector)? });
        let deadline = self.deadline();
        loop {
            let wanted = json!({ "selector": selector, "count": files.len() });
            self.act_by("takesFiles", wanted, deadline).await?;
            // An input of our own, outside the page, takes them from Chrome. The page never sees it.
            match tokio::time::timeout(deadline.left() + MARGIN, self.load_files(&read, &frames))
                .await
            {
                Ok(Err(error)) if is_gone(&error) => {}
                Ok(loaded) => loaded?,
                Err(_) => {
                    return Err(deadline.late(&format!(
                        "upload to {selector}, the page didn't take the files"
                    )));
                }
            }
            if self.act_by("giveFiles", given.clone(), deadline).await? == true {
                return self.settle(deadline).await;
            }
            // The input was replaced meanwhile.
            if deadline.left().is_zero() {
                return Err(deadline.late(&format!(
                    "upload to {selector}, element was detached from the DOM"
                )));
            }
        }
    }

    async fn load_files(&self, paths: &[&Path], frames: &[String]) -> Result<(), Error> {
        if paths.is_empty() {
            return Ok(());
        }
        let place = self.place_in(frames).await?;
        let gone = || Error::Protocol {
            method: "Runtime.evaluate",
            message: GONE.into(),
        };
        let place = place.ok_or_else(gone)?;
        let carrier = self
            .send_to(
                &place.session,
                "Runtime.evaluate",
                json!({ "expression": "__direct.carrier()", "uniqueContextId": place.world }),
            )
            .await?;
        let id = json!({ "objectId": carrier["result"]["objectId"] });
        // An exception is an object too.
        if id["objectId"].is_null() || !carrier["exceptionDetails"].is_null() {
            return Err(gone());
        }
        let files = json!({ "files": paths, "objectId": id["objectId"] });
        self.send_to(&place.session, "DOM.setFileInputFiles", files)
            .await?;
        self.send_to(&place.session, "Runtime.releaseObject", id)
            .await
            .map(drop)
    }

    /// Check a checkbox or radio button.
    pub async fn check(&self, selector: &str) -> Result<(), Error> {
        self.set_checked(selector, true).await
    }

    /// Uncheck a checkbox.
    pub async fn uncheck(&self, selector: &str) -> Result<(), Error> {
        self.set_checked(selector, false).await
    }

    async fn set_checked(&self, selector: &str, wanted: bool) -> Result<(), Error> {
        let deadline = self.deadline();
        let is_done = async || {
            let read = json!({ "selector": selector, "what": "checked" });
            let read = self.act_by("read", read, deadline).await?;
            Ok::<_, Error>((read["value"] == true) == wanted)
        };
        if is_done().await? {
            return Ok(());
        }
        self.click_by(selector, &Click::default(), deadline).await?;
        if is_done().await? {
            return Ok(());
        }
        Err(Error::Element(
            "Clicking the checkbox did not change its state".into(),
        ))
    }

    // --- Reads ------------------------------------------------------------------------------------

    async fn read(&self, selector: &str, what: &str, name: &str) -> Result<Value, Error> {
        let argument = json!({ "selector": selector, "what": what, "name": name });
        Ok(self.act_by("read", argument, self.deadline()).await?["value"].take())
    }

    /// The text an element shows.
    pub async fn text(&self, selector: &str) -> Result<String, Error> {
        Ok(string(&self.read(selector, "text", "").await?))
    }

    /// The text of an element and of all it contains, hidden or not.
    pub async fn text_content(&self, selector: &str) -> Result<String, Error> {
        Ok(string(&self.read(selector, "content", "").await?))
    }

    /// The markup inside an element.
    pub async fn inner_html(&self, selector: &str) -> Result<String, Error> {
        Ok(string(&self.read(selector, "html", "").await?))
    }

    /// The selector of the field that `name` names: by its id, else by its name, else by its whole text.
    pub async fn field(&self, name: &str) -> Result<String, Error> {
        Ok(string(&self.act("field", json!({ "name": name })).await?))
    }

    /// Whether one of the elements has the focus.
    pub async fn is_focused(&self, selector: &str) -> Result<bool, Error> {
        Ok(self.act("focused", json!({ "selector": selector })).await? == true)
    }

    /// Whether a checkbox is neither checked nor unchecked.
    pub async fn is_indeterminate(&self, selector: &str) -> Result<bool, Error> {
        Ok(self.read(selector, "indeterminate", "").await? == true)
    }

    /// The value of a field.
    pub async fn value(&self, selector: &str) -> Result<String, Error> {
        Ok(string(&self.read(selector, "value", "").await?))
    }

    /// An attribute of an element.
    pub async fn attribute(&self, selector: &str, name: &str) -> Result<Option<String>, Error> {
        let value = self.read(selector, "attribute", name).await?;
        Ok(value.as_str().map(str::to_owned))
    }

    /// Whether a checkbox or radio button is checked.
    pub async fn is_checked(&self, selector: &str) -> Result<bool, Error> {
        Ok(self.read(selector, "checked", "").await? == true)
    }

    /// Whether an element is visible now.
    pub async fn is_visible(&self, selector: &str) -> Result<bool, Error> {
        Ok(self.act("visible", json!({ "selector": selector })).await? == true)
    }

    /// Whether an element is enabled.
    pub async fn is_enabled(&self, selector: &str) -> Result<bool, Error> {
        Ok(self.read(selector, "enabled", "").await? == true)
    }

    /// Where the first element that matches now is, if it is there and has a place.
    pub async fn bounding_box(&self, selector: &str) -> Result<Option<Rect>, Error> {
        let rect = match Frames::of(selector)? {
            Some(path) => {
                let limit = self.timeout();
                let found = tokio::time::timeout(limit + MARGIN, self.box_outside(&path));
                (found.await).map_err(|_| late("rect, the frame didn't answer", limit))??
            }
            None => self.act("rect", json!({ "selector": selector })).await?,
        };
        let side = |name: &str| rect[name].as_f64().unwrap_or_default();
        Ok(rect.is_object().then(|| Rect {
            x: side("x"),
            y: side("y"),
            width: side("width"),
            height: side("height"),
        }))
    }

    /// How many elements match now.
    pub async fn count(&self, selector: &str) -> Result<usize, Error> {
        let count = self.act("count", json!({ "selector": selector })).await?;
        Ok(count
            .as_u64()
            .and_then(|count| usize::try_from(count).ok())
            .unwrap_or_default())
    }

    /// The texts of every element that matches now.
    pub async fn texts(&self, selector: &str) -> Result<Vec<String>, Error> {
        Ok(strings(
            &self.act("texts", json!({ "selector": selector })).await?,
        ))
    }

    /// The roles, names, states and texts of the page, as the lines that Playwright's `ariaSnapshot` gives in its
    /// `ai` mode. A frame is one line. `[ref=e5]` names an element for [`selector_of`](Self::selector_of).
    pub async fn tree(&self) -> Result<String, Error> {
        Ok(string(&self.act("tree", json!({})).await?))
    }

    /// A selector that finds the element of a ref of [`tree`](Self::tree) again, also in another run: by its test
    /// id, or its role and name, and by its place among those like it when nothing else tells it apart.
    pub async fn selector_of(&self, reference: &str) -> Result<String, Error> {
        let argument = json!({ "reference": reference });
        Ok(string(&self.act("selectorOf", argument).await?))
    }

    /// Run a script of the test in the page and await its value: an expression, or a function,
    /// which is called with `argument`. The value is the one playwright-rs gives.
    pub async fn evaluate(&self, script: &str, argument: Option<&Value>) -> Result<Value, Error> {
        let deadline = self.deadline();
        let world = self.tab.world(|state| &state.page_world);
        let world = (tokio::time::timeout(deadline.left(), world).await)
            .map_err(|_| deadline.late("evaluating a script"))??;
        let session = None;
        self.evaluate_in(&Place { session, world }, script, argument, deadline)
            .await
    }

    pub(super) async fn evaluate_in(
        &self,
        place: &Place,
        script: &str,
        argument: Option<&Value>,
        deadline: Deadline,
    ) -> Result<Value, Error> {
        let source = format!(
            "({})({}, {})",
            include_str!("evaluate.js"),
            Value::from(script),
            argument.unwrap_or(&Value::Null)
        );
        let evaluated = self.send_to(
            &place.session,
            "Runtime.evaluate",
            json!({
                "expression": source,
                "uniqueContextId": place.world,
                "awaitPromise": true,
                "returnByValue": true,
                "userGesture": true,
            }),
        );
        // Never run it again: a script may have acted before its document went away.
        let reply = tokio::time::timeout(deadline.left(), evaluated)
            .await
            .map_err(|_| deadline.late("evaluating a script"))?
            .map_err(|error| {
                if is_replaced(&error) {
                    return Error::Script(
                        "Execution context was destroyed, most likely because of a navigation"
                            .into(),
                    );
                }
                error
            })?;
        if !reply["exceptionDetails"].is_null() {
            return Err(Error::Script(thrown(&reply["exceptionDetails"])));
        }
        let written = reply["result"]["value"].as_str().unwrap_or("null");
        parse(written.as_bytes()).map_err(|error| Error::Script(error.to_string()))
    }

    // --- The tab ----------------------------------------------------------------------------------

    /// Run `script` in each later document of the tab, before its own scripts.
    pub async fn add_init_script(&self, script: &str) -> Result<(), Error> {
        self.set(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": script }),
        )
        .await
    }

    /// The size of the window and of its screen, and how many pixels of the screen make one of its own.
    pub async fn resize(&self, width: u32, height: u32, scale: f64) -> Result<(), Error> {
        // Together, so that the page sees one change.
        let device = Device {
            scale,
            ..self.options.device.clone().unwrap_or_default()
        };
        let [bounds, metrics] = size(&self.window, (width, height), &device)
            .map(|(method, params)| self.send(method, params));
        let limit = self.timeout();
        tokio::time::timeout(limit + MARGIN, async {
            bounds.await?;
            metrics.await.map(drop)
        })
        .await
        .map_err(|_| late("resizing the page", limit))?
    }

    /// The time zone that scripts see, such as `Europe/Madrid`.
    pub async fn set_timezone(&self, zone: &str) -> Result<(), Error> {
        self.set(
            "Emulation.setTimezoneOverride",
            json!({ "timezoneId": zone }),
        )
        .await
    }

    /// Cut the tab off from the network, or connect it again.
    pub async fn set_offline(&self, offline: bool) -> Result<(), Error> {
        self.set("Network.enable", json!({})).await?;
        self.set(
            "Network.emulateNetworkConditions",
            json!({
                "offline": offline, "latency": 0, "downloadThroughput": -1, "uploadThroughput": -1,
            }),
        )
        .await
    }

    /// Send these headers with every later request of the tab, in the place of the ones given before.
    pub async fn set_extra_headers(&self, headers: &[(String, String)]) -> Result<(), Error> {
        let headers: serde_json::Map<String, Value> = headers
            .iter()
            .map(|(name, value)| (name.clone(), json!(value)))
            .collect();
        self.set("Network.enable", json!({})).await?;
        let headers = json!({ "headers": headers });
        self.set("Network.setExtraHTTPHeaders", headers).await
    }

    // --- What the page left -----------------------------------------------------------------------

    /// What the page wrote to its console since the context opened.
    pub fn console_messages(&self) -> Vec<ConsoleMessage> {
        self.tab.state().console.clone()
    }

    /// What the page's scripts threw and nobody caught since the context opened.
    pub fn page_errors(&self) -> Vec<String> {
        self.tab.state().errors.clone()
    }

    /// A PNG of the window, or of the whole page.
    pub async fn screenshot(&self, full: bool) -> Result<Vec<u8>, Error> {
        let deadline = self.deadline();
        if !full {
            return self.capture(json!({}), deadline).await;
        }
        let metrics = (self.ask_by("Page.getLayoutMetrics", json!({}), deadline)).await?;
        self.capture_clip(&metrics["cssContentSize"], json!({}), deadline)
            .await
    }

    /// A PNG of the window, or of the whole page, with one pixel for each of CSS, no caret and no
    /// animation under way. Documents in frames keep theirs.
    pub async fn still_screenshot(&self, full: bool) -> Result<Vec<u8>, Error> {
        let deadline = self.deadline();
        let shot = async {
            let still = (self.act_by("still", json!({ "stops": true }), deadline)).await?;
            let area = if full {
                (self.ask_by("Page.getLayoutMetrics", json!({}), deadline)).await?["cssContentSize"]
                    .take()
            } else {
                still.clone()
            };
            let clip = json!({
                "x": area["x"], "y": area["y"], "width": area["width"], "height": area["height"],
                "scale": still["scale"],
            });
            self.capture(
                json!({ "captureBeyondViewport": full, "clip": clip }),
                deadline,
            )
            .await
        };
        self.moving_after(shot, deadline).await
    }

    /// A PNG of one element, with no caret.
    pub async fn screenshot_element(&self, selector: &str) -> Result<Vec<u8>, Error> {
        self.element_picture(selector, json!({})).await
    }

    pub(super) async fn element_picture(
        &self,
        selector: &str,
        format: Value,
    ) -> Result<Vec<u8>, Error> {
        if Frames::of(selector)?.is_some() {
            let why =
                format!("this engine takes no picture of an element inside of a frame: {selector}");
            return Err(Error::Selector(why));
        }
        let deadline = self.deadline();
        let shot = async {
            self.act_by("still", json!({ "stops": false }), deadline)
                .await?;
            let area = (self.act_by("box", json!({ "selector": selector }), deadline)).await?;
            self.capture_clip(&area, format, deadline).await
        };
        self.moving_after(shot, deadline).await
    }

    /// Take a picture and let the page move again, whatever came of it. A page that doesn't answer to that
    /// loses no picture: it moves once it can.
    async fn moving_after(
        &self,
        shot: impl Future<Output = Result<Vec<u8>, Error>> + Send,
        deadline: Deadline,
    ) -> Result<Vec<u8>, Error> {
        let shot = shot.await;
        drop(self.run("moving", json!({}), deadline.left()).await);
        shot
    }

    async fn capture_clip(
        &self,
        area: &Value,
        mut params: Value,
        deadline: Deadline,
    ) -> Result<Vec<u8>, Error> {
        // Whole pixels, as Playwright cuts them.
        let edge = |at: &str| area[at].as_f64().unwrap_or_default();
        let (x, y) = ((edge("x") + 1e-3).floor(), (edge("y") + 1e-3).floor());
        let (right, bottom) = (
            (edge("x") + edge("width") - 1e-3).ceil(),
            (edge("y") + edge("height") - 1e-3).ceil(),
        );
        params["captureBeyondViewport"] = json!(area["fits"] != true);
        params["clip"] =
            json!({ "x": x, "y": y, "width": right - x, "height": bottom - y, "scale": 1 });
        self.capture(params, deadline).await
    }

    async fn capture(&self, params: Value, deadline: Deadline) -> Result<Vec<u8>, Error> {
        let shot = self.send("Page.captureScreenshot", params);
        let shot = tokio::time::timeout(deadline.left(), shot)
            .await
            .map_err(|_| deadline.late("taking a screenshot"))??;
        base64::engine::general_purpose::STANDARD
            .decode(shot["data"].as_str().unwrap_or_default())
            .map_err(|error| Error::Protocol {
                method: "Page.captureScreenshot",
                message: error.to_string(),
            })
    }

    // --- Assertions -------------------------------------------------------------------------------

    /// Wait until the page shows `text`.
    pub async fn assert_see(&self, text: &str) -> Result<(), Error> {
        self.assert_text("css=body", text).await
    }

    /// Wait until the page no longer shows `text`.
    pub async fn assert_dont_see(&self, text: &str) -> Result<(), Error> {
        self.assert_no_text("css=body", text).await
    }

    pub(super) async fn assert_no_text(&self, selector: &str, text: &str) -> Result<(), Error> {
        self.expect(
            "expectText",
            json!({ "selector": selector, "text": text, "not": true }),
        )
        .await
    }

    /// Wait until an element shows `text`.
    pub async fn assert_text(&self, selector: &str, text: &str) -> Result<(), Error> {
        self.expect(
            "expectText",
            json!({ "selector": selector, "text": text, "not": false }),
        )
        .await
    }

    /// Wait until an element is visible, or hidden or absent.
    pub async fn assert_visibility(&self, selector: &str, visible: bool) -> Result<(), Error> {
        self.expect(
            "expectVisible",
            json!({ "selector": selector, "visible": visible }),
        )
        .await
    }

    /// Wait until an element is enabled or disabled.
    pub async fn assert_enabled(&self, selector: &str, enabled: bool) -> Result<(), Error> {
        self.expect(
            "expectState",
            json!({ "selector": selector, "what": "enabled", "wanted": enabled }),
        )
        .await
    }

    /// Wait until a checkbox is checked or not.
    pub async fn assert_checked(&self, selector: &str, checked: bool) -> Result<(), Error> {
        self.expect(
            "expectState",
            json!({ "selector": selector, "what": "checked", "wanted": checked }),
        )
        .await
    }

    /// Wait until a field has a value.
    pub async fn assert_value(&self, selector: &str, value: &str) -> Result<(), Error> {
        self.expect(
            "expectState",
            json!({ "selector": selector, "what": "value", "wanted": value }),
        )
        .await
    }

    /// Wait until so many elements match.
    pub async fn assert_count(&self, selector: &str, count: usize) -> Result<(), Error> {
        self.expect(
            "expectCount",
            json!({ "selector": selector, "count": count }),
        )
        .await
    }
}

/// What `page.js` gave, or why it failed.
fn done(mut reply: Value) -> Result<Value, Error> {
    if !reply["exceptionDetails"].is_null() {
        return Err(Error::Script(thrown(&reply["exceptionDetails"])));
    }
    let mut answer = reply
        .get_mut("result")
        .and_then(|result| result.get_mut("value"))
        .map(Value::take)
        .unwrap_or_default();
    let Some(kind) = answer["kind"].as_str() else {
        return Ok(answer["ok"].take());
    };
    let message = answer["message"].as_str().unwrap_or_default().to_owned();
    Err(match kind {
        "timeout" => Error::Timeout(message),
        "assertion" => Error::Assertion(message),
        "strict" => Error::Strict(message),
        "selector" => Error::Selector(message),
        "element" => Error::Element(message),
        _ => Error::Script(message),
    })
}

/// The limit that a step began with. What [`Page::set_timeout`] says meanwhile is for the next ones.
#[derive(Debug, Clone, Copy)]
pub(super) struct Deadline {
    at: Instant,
    limit: Duration,
}

impl Deadline {
    pub(super) fn after(limit: Duration) -> Self {
        Self {
            at: Instant::now() + limit,
            limit,
        }
    }

    pub(super) fn left(self) -> Duration {
        self.at.saturating_duration_since(Instant::now())
    }

    /// `wait`, or what is left when it is less. A limit of zero has no time to give and doesn't count.
    fn within(self, wait: Duration) -> Duration {
        if self.limit.is_zero() {
            return wait;
        }
        wait.min(self.left())
    }

    fn is_over(self) -> bool {
        !self.limit.is_zero() && Instant::now() > self.at
    }

    pub(super) const fn limit(self) -> Duration {
        self.limit
    }

    pub(super) fn late(self, what: &str) -> Error {
        late(what, self.limit)
    }

    /// The same step with the margin of an answer, for what it has to put back.
    pub(super) fn with_margin(self) -> Self {
        Self {
            at: self.at.max(Instant::now()) + MARGIN,
            ..self
        }
    }
}

/// What an aim leaves in the page, which stops the events that land on something else. A step that ends before
/// it knows where they landed takes it away without waiting, whatever ended it.
struct Guard<'a> {
    page: &'a Page,
    step: u64,
    is_landed: bool,
}

impl<'a> Guard<'a> {
    fn new(page: &'a Page) -> Self {
        Self {
            page,
            step: page.next_step(),
            is_landed: false,
        }
    }

    fn landed(mut self) {
        self.is_landed = true;
    }
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        let world = self.page.tab.state().driver_world.clone();
        if let (false, Some(world)) = (self.is_landed, world) {
            let leave = format!("__direct.run(\"leave\", {{ step: {} }})", self.step);
            let leave =
                json!({ "expression": leave, "uniqueContextId": world, "returnByValue": true });
            drop(self.page.send("Runtime.evaluate", leave));
        }
    }
}

/// The commands that give a window its size. As Playwright's do, they change the window itself, which is what
/// `outerWidth` says, and make the screen as large, on the same device.
pub(super) fn size(
    window: &Value,
    (width, height): (u32, u32),
    device: &Device,
) -> [(&'static str, Value); 2] {
    [
        (
            "Browser.setWindowBounds",
            json!({ "windowId": window, "bounds": { "width": width, "height": height } }),
        ),
        (
            "Emulation.setDeviceMetricsOverride",
            metrics((width, height), device),
        ),
    ]
}

pub(super) fn key_commands(events: Vec<Value>) -> Vec<(&'static str, Value)> {
    events
        .into_iter()
        .map(|event| ("Input.dispatchKeyEvent", event))
        .collect()
}

/// The buttons and links whose accessible name contains `text`, as Playwright's
/// `getByRole('button', { name }).or(getByRole('link', { name }))` writes them.
pub(super) fn named(text: &str) -> String {
    let name = text.replace('\\', "\\\\").replace('"', "\\\"");
    let link = format!("internal:role=link[name=\"{name}\"i]");
    format!(
        "internal:role=button[name=\"{name}\"i] >> internal:or={}",
        Value::from(link)
    )
}

pub(super) fn string(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn strings(values: &Value) -> Vec<String> {
    values
        .as_array()
        .into_iter()
        .flatten()
        .map(string)
        .collect()
}

/// Whether an HTTP(S) URL is at `path`, whatever query string or fragment follows it.
fn is_at(url: &str, path: &str) -> bool {
    url.strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .and_then(|rest| rest[rest.find('/')?..].strip_prefix(path))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['?', '#']))
}
