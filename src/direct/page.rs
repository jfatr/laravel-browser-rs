use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Value, json};

use super::chrome::{Browser, parse};
use super::context::ContextOptions;
use super::tab::{End, SCRIPT, SELECTORS, Tab, WORLD, thrown};
use super::{Error, files, keyboard};

/// How long a step's answer may take beyond the step's own time.
const MARGIN: Duration = Duration::from_millis(500);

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
    /// No request for half a second. With [`ContextOptions::follows_network`] in its frames neither.
    NetworkIdle,
}

impl Ready {
    /// Chrome's name of the event. `commit` can come before the document is shown.
    pub(super) fn is_met(self, state: &super::tab::State) -> bool {
        let seen = &state.lifecycle;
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
/// Frames, `:near()` and the other pseudo-classes about places, `:light()` and `*` to capture a part
/// are missing. They, a role that doesn't exist and anything else unknown are an [`Error::Selector`].
///
/// Every step waits for its element and fails with an [`Error`] when two match.
#[derive(Debug)]
pub struct Page {
    browser: Browser,
    session: String,
    /// The number of its window.
    window: Value,
    pub(super) tab: Arc<Tab>,
    pub(super) options: ContextOptions,
    timeout: Mutex<Duration>,
    held: Mutex<keyboard::Held>,
    /// How long a navigation that names no limit waits.
    navigation_timeout: Mutex<Duration>,
}

/// Whether the document that ran a command was replaced before it answered.
pub(super) fn is_replaced(error: &Error) -> bool {
    matches!(error, Error::Protocol { message, .. } if [
        "Execution context was destroyed",
        "Cannot find context",
        "uniqueContextId not found",
        "Inspected target navigated or closed",
        "Promise was collected",
    ]
    .iter()
    .any(|known| message.contains(known)))
}

pub(super) fn late(what: &str, limit: Duration) -> Error {
    Error::Timeout(format!("{what}: {} ms exceeded", limit.as_millis()))
}

/// Playwright's zero, which is no limit for a navigation.
const fn or_forever(limit: Duration) -> Duration {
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
        window: Value,
        tab: Arc<Tab>,
        options: ContextOptions,
    ) -> Self {
        Self {
            browser,
            session,
            window,
            tab,
            navigation_timeout: Mutex::new(options.timeout),
            timeout: Mutex::new(options.timeout),
            held: Mutex::new(keyboard::Held::new()),
            options,
        }
    }

    pub(super) fn session(&self) -> &str {
        &self.session
    }

    /// The keys that [`hold_key`](Self::hold_key) holds.
    pub(super) fn held(&self) -> MutexGuard<'_, keyboard::Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn closed(&self) {
        self.tab.close("its context was dropped");
    }

    /// How long a step waits, from [`ContextOptions::timeout`] or [`set_timeout`](Self::set_timeout).
    pub fn timeout(&self) -> Duration {
        *self.timeout.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How long each later step waits, but for navigations and assertions.
    pub fn set_timeout(&self, limit: Duration) {
        *self.timeout.lock().unwrap_or_else(PoisonError::into_inner) = limit;
    }

    /// The origins of the documents that the tab showed.
    pub(super) fn origins(&self) -> Vec<String> {
        self.tab.state().origins.clone()
    }

    pub(super) fn set_origins(&self, origins: Vec<String>) {
        self.tab.state().origins = origins;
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
        self.browser
            .chrome
            .send(Some(&self.session), method, params)
    }

    /// Send a command that is no step of its own, and wait for its answer as long as a step does.
    async fn ask(&self, method: &'static str, params: Value) -> Result<Value, Error> {
        let limit = self.timeout();
        tokio::time::timeout(limit + MARGIN, self.send(method, params))
            .await
            .map_err(|_| late(method, limit))?
    }

    /// Set something of the tab and of all that runs in it, within the time of a step.
    async fn set(&self, method: &'static str, params: Value) -> Result<(), Error> {
        let limit = self.timeout();
        let set = (self.browser.chrome).set(&self.session, &self.tab, method, params);
        tokio::time::timeout(limit + MARGIN, set)
            .await
            .map_err(|_| late(method, limit))?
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
            let script =
                json!({ "expression": SCRIPT, "contextId": created["executionContextId"] });
            self.send("Runtime.evaluate", script).await?;
        }
        self.tab.wait(|state| state.driver_world.clone()).await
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
        let deadline = Instant::now() + limit;
        let attempt = async {
            loop {
                let world = self.world().await?;
                let left = deadline.saturating_duration_since(Instant::now());
                argument["timeout"] = json!(left.as_secs_f64() * 1000.0);
                let reply = self
                    .send(
                        "Runtime.evaluate",
                        json!({
                            "expression": format!("__direct.run({}, {argument})", Value::from(operation)),
                            "uniqueContextId": world,
                            "awaitPromise": true,
                            "returnByValue": true,
                        }),
                    )
                    .await;
                match reply {
                    Err(error) if is_replaced(&error) => {
                        if Instant::now() >= deadline {
                            return Err(late(&format!("{operation}, the page left"), limit));
                        }
                        self.forget(&world);
                    }
                    // The step did nothing yet.
                    Ok(reply) if reply["result"]["value"]["kind"] == "load" => {
                        let script = json!({ "expression": SELECTORS, "uniqueContextId": world });
                        match self.send("Runtime.evaluate", script).await {
                            Err(error) if !is_replaced(&error) => return Err(error),
                            _ => {}
                        }
                    }
                    reply => return reply,
                }
            }
        };
        let reply = tokio::time::timeout(answer, attempt)
            .await
            .map_err(|_| late(&format!("{operation}, the page didn't answer"), answer))??;
        if !reply["exceptionDetails"].is_null() {
            return Err(Error::Script(thrown(&reply["exceptionDetails"])));
        }
        let mut answer = reply["result"]["value"].clone();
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

    /// The event that a world is gone may come after the error that says so.
    fn forget(&self, world: &str) {
        let mut state = self.tab.state();
        if state.driver_world.as_deref() == Some(world) {
            state.driver_world = None;
        }
    }

    pub(super) async fn act(&self, operation: &str, argument: Value) -> Result<Value, Error> {
        self.run(operation, argument, self.timeout()).await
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
    pub(super) async fn input(&self, commands: Vec<(&'static str, Value)>) -> Result<(), Error> {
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
        tokio::time::timeout(self.timeout(), handled)
            .await
            .map_err(|_| late("the page didn't take the input", self.timeout()))?
    }

    /// Wait until the navigation that a step asked for shows its document, as Playwright's actions do.
    pub(super) async fn arrive(&self) -> Result<(), Error> {
        // The browser's process may say that it began a navigation after the page's process answered.
        // One it refuses, such as by a policy, never begins.
        let is_asked = self.tab.state().is_asked;
        if is_asked {
            let begun = self.tab.wait(|state| (!state.is_asked).then_some(()));
            match tokio::time::timeout(ASKED, begun).await {
                Ok(begun) => begun?,
                Err(_) => self.tab.state().is_asked = false,
            }
        }
        let arrived = self.tab.wait(|state| (!state.is_leaving()).then_some(()));
        tokio::time::timeout(self.timeout(), arrived)
            .await
            .map_err(|_| late("waiting for scheduled navigations", self.timeout()))?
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
                .wait(|state| ready.is_met(state).then_some(()))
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
                .wait(|state| Ready::Load.is_met(state).then_some(()))
                .await
        };
        let limit = self.navigation_timeout();
        tokio::time::timeout(or_forever(limit), arrived)
            .await
            .map_err(|_| late("going through the history", limit))?
    }

    /// Load the page again.
    pub async fn reload(&self) -> Result<(), Error> {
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
        let first = if is_followed { Ready::Commit } else { ready };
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
            self.tab
                .wait(|state| first.is_met(state).then_some(()))
                .await?;
            if is_followed && loader.is_some() {
                self.tab.quiet().await
            } else {
                Ok(())
            }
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
        let (down, up) = keyboard::hold(&self.held(), &click.modifiers)?;
        let held = (click.modifiers.iter()).fold(self.held().modifiers, |held, key| {
            held | keyboard::modifier(key)
        });
        let button = match click.button {
            Button::Left => "left",
            Button::Right => "right",
            Button::Middle => "middle",
        };
        let deadline = Instant::now() + self.timeout();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let aim = json!({
                "selector": selector,
                "steady": self.options.steady,
                "enabled": true,
                "force": click.force,
            });
            let aimed = self.run("aim", aim, left).await?;
            let mouse = |kind: &str, button: &str, count: u8| {
                (
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": kind,
                        "x": aimed["point"][0],
                        "y": aimed["point"][1],
                        "button": button,
                        "clickCount": count,
                        "modifiers": held,
                    }),
                )
            };
            let mut commands = key_commands(down.clone());
            commands.push(mouse("mouseMoved", "none", 0));
            for count in 1..=click.count {
                commands.push(mouse("mousePressed", button, count));
                commands.push(mouse("mouseReleased", button, count));
            }
            commands.extend(key_commands(up.clone()));
            self.input(commands).await?;
            let landed = self.act("landed", json!({})).await?;
            self.arrive().await?;
            match landed.as_str() {
                Some(obstacle) if obstacle != "done" => {
                    if Instant::now() >= deadline {
                        return Err(late(
                            &format!("click {selector}, {obstacle}"),
                            self.timeout(),
                        ));
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    /// Move the pointer over an element.
    pub async fn hover(&self, selector: &str) -> Result<(), Error> {
        let aim = json!({ "selector": selector, "steady": self.options.steady, "enabled": false });
        let aimed = self.act("aim", aim).await?;
        let point = &aimed["point"];
        self.input(vec![(
            "Input.dispatchMouseEvent",
            json!({
                "type": "mouseMoved", "x": point[0], "y": point[1], "button": "none",
                "modifiers": self.held().modifiers,
            }),
        )])
        .await?;
        self.settle().await
    }

    /// Scroll until the first element that matches now is in the window, once it is still.
    pub async fn scroll_into_view(&self, selector: &str) -> Result<(), Error> {
        self.act("scroll", json!({ "selector": selector }))
            .await
            .map(drop)
    }

    /// Wait until the first element that matches now is in a state.
    pub async fn wait_for_state(&self, selector: &str, state: State) -> Result<(), Error> {
        let state = format!("{state:?}").to_lowercase();
        self.act("state", json!({ "selector": selector, "state": state }))
            .await
            .map(drop)
    }

    /// Give an element the focus.
    pub async fn focus(&self, selector: &str) -> Result<(), Error> {
        self.act("focus", json!({ "selector": selector, "keep": true }))
            .await
            .map(drop)
    }

    /// Click the button or link whose accessible name contains `text`.
    pub async fn press(&self, text: &str) -> Result<(), Error> {
        self.click(&named(text)).await
    }

    /// Replace the content of a field.
    pub async fn fill(&self, selector: &str, value: &str) -> Result<(), Error> {
        let filled = self
            .act("fill", json!({ "selector": selector, "value": value }))
            .await?;
        if filled["typed"] != true {
            return Ok(());
        }
        if value.is_empty() {
            return self.press_keys("Delete").await;
        }
        self.input(vec![("Input.insertText", json!({ "text": value }))])
            .await
    }

    /// Type `text` where the caret of a field is, key by key: at the start if it wasn't focused.
    pub async fn type_text(&self, selector: &str, text: &str) -> Result<(), Error> {
        self.act("focus", json!({ "selector": selector })).await?;
        let events = keyboard::type_text(&self.held(), text);
        self.input(events).await?;
        self.settle().await
    }

    /// Focus an element and press a key, or keys together, such as `Enter` or `Control+A`.
    pub async fn press_key(&self, selector: &str, keys: &str) -> Result<(), Error> {
        let events = self.held().press(keys)?;
        self.act("focus", json!({ "selector": selector })).await?;
        self.input(key_commands(events)).await?;
        self.settle().await
    }

    /// Type `text` as [`Page::type_text`] does, with a pause after each letter.
    pub async fn type_slowly(
        &self,
        selector: &str,
        text: &str,
        pause: Duration,
    ) -> Result<(), Error> {
        self.act("focus", json!({ "selector": selector })).await?;
        for letter in text.chars() {
            let events = keyboard::type_text(&self.held(), letter.encode_utf8(&mut [0; 4]));
            self.input(events).await?;
            tokio::time::sleep(pause).await;
        }
        self.settle().await
    }

    async fn press_keys(&self, keys: &str) -> Result<(), Error> {
        let events = self.held().press(keys)?;
        self.input(key_commands(events)).await
    }

    /// Wait for the document of a navigation that keys or a choice asked for.
    pub(super) async fn settle(&self) -> Result<(), Error> {
        self.act("landed", json!({})).await?;
        self.arrive().await
    }

    /// Select options by value or label.
    pub async fn select(&self, selector: &str, choices: &[&str]) -> Result<Vec<String>, Error> {
        let selected = self
            .act(
                "select",
                json!({ "selector": selector, "choices": choices }),
            )
            .await?;
        self.settle().await?;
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
        let given = json!({ "files": given });
        let deadline = Instant::now() + self.timeout();
        loop {
            let left = || deadline.saturating_duration_since(Instant::now());
            let wanted = json!({ "selector": selector, "count": files.len() });
            self.run("takesFiles", wanted, left()).await?;
            // An input of our own, outside the page, takes them from Chrome. The page never sees it.
            match tokio::time::timeout(left() + MARGIN, self.load_files(&read)).await {
                Ok(Err(error)) if is_replaced(&error) => {}
                Ok(loaded) => loaded?,
                Err(_) => {
                    return Err(late(
                        &format!("upload to {selector}, the page didn't take the files"),
                        self.timeout(),
                    ));
                }
            }
            if self.run("giveFiles", given.clone(), left()).await? == true {
                return self.settle().await;
            }
            // The input was replaced meanwhile.
            if left().is_zero() {
                return Err(late(
                    &format!("upload to {selector}, element was detached from the DOM"),
                    self.timeout(),
                ));
            }
        }
    }

    async fn load_files(&self, paths: &[&Path]) -> Result<(), Error> {
        if paths.is_empty() {
            return Ok(());
        }
        let world = self.world().await?;
        let carrier = self
            .send(
                "Runtime.evaluate",
                json!({ "expression": "__direct.carrier()", "uniqueContextId": world }),
            )
            .await?;
        let id = json!({ "objectId": carrier["result"]["objectId"] });
        let files = json!({ "files": paths, "objectId": id["objectId"] });
        self.send("DOM.setFileInputFiles", files).await?;
        self.send("Runtime.releaseObject", id).await.map(drop)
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
        if self.is_checked(selector).await? == wanted {
            return Ok(());
        }
        self.click(selector).await?;
        if self.is_checked(selector).await? == wanted {
            return Ok(());
        }
        Err(Error::Element(
            "Clicking the checkbox did not change its state".into(),
        ))
    }

    // --- Reads ------------------------------------------------------------------------------------

    async fn read(&self, selector: &str, what: &str, name: &str) -> Result<Value, Error> {
        let argument = json!({ "selector": selector, "what": what, "name": name });
        Ok(self.act("read", argument).await?["value"].take())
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
        let rect = self.act("rect", json!({ "selector": selector })).await?;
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

    /// Run a script of the test in the page and await its value: an expression, or a function,
    /// which is called with `argument`. The value is the one playwright-rs gives.
    pub async fn evaluate(&self, script: &str, argument: Option<&Value>) -> Result<Value, Error> {
        let limit = self.timeout();
        let source = format!(
            "({})({}, {})",
            include_str!("evaluate.js"),
            Value::from(script),
            argument.unwrap_or(&Value::Null)
        );
        let evaluated = async {
            let world = self.tab.wait(|state| state.page_world.clone()).await?;
            self.send(
                "Runtime.evaluate",
                json!({
                    "expression": source,
                    "uniqueContextId": world,
                    "awaitPromise": true,
                    "returnByValue": true,
                    "userGesture": true,
                }),
            )
            .await
        };
        // Never run it again: a script may have acted before its document went away.
        let reply = tokio::time::timeout(limit, evaluated)
            .await
            .map_err(|_| late("evaluating a script", limit))?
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
        let [bounds, metrics] = size(&self.window, width, height, scale)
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
        if !full {
            return self.capture(json!({})).await;
        }
        let metrics = self.ask("Page.getLayoutMetrics", json!({})).await?;
        self.capture_clip(&metrics["cssContentSize"], json!({}))
            .await
    }

    /// A PNG of the window, or of the whole page, with one pixel for each of CSS, no caret and no
    /// animation under way. Documents in frames keep theirs.
    pub async fn still_screenshot(&self, full: bool) -> Result<Vec<u8>, Error> {
        let still = self.act("still", json!({ "stops": true })).await?;
        let shot = async {
            let area = if full {
                self.ask("Page.getLayoutMetrics", json!({})).await?["cssContentSize"].take()
            } else {
                still.clone()
            };
            self.capture(json!({
                "captureBeyondViewport": full,
                "clip": {
                    "x": area["x"], "y": area["y"], "width": area["width"], "height": area["height"],
                    "scale": still["scale"],
                },
            }))
            .await
        }
        .await;
        self.act("moving", json!({})).await?;
        shot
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
        self.act("still", json!({ "stops": false })).await?;
        let shot = match self.act("box", json!({ "selector": selector })).await {
            Ok(area) => self.capture_clip(&area, format).await,
            Err(error) => Err(error),
        };
        self.act("moving", json!({})).await?;
        shot
    }

    async fn capture_clip(&self, area: &Value, mut params: Value) -> Result<Vec<u8>, Error> {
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
        self.capture(params).await
    }

    pub(super) async fn capture(&self, params: Value) -> Result<Vec<u8>, Error> {
        let limit = self.timeout();
        let shot = tokio::time::timeout(limit, self.send("Page.captureScreenshot", params))
            .await
            .map_err(|_| late("taking a screenshot", limit))??;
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
        self.expect(
            "expectText",
            json!({ "selector": "css=body", "text": text, "not": true }),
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

/// The commands that give a window its size. As Playwright's do, they change the window itself, which is what
/// `outerWidth` says, and make the screen as large, always in landscape.
pub(super) fn size(
    window: &Value,
    width: u32,
    height: u32,
    scale: f64,
) -> [(&'static str, Value); 2] {
    [
        (
            "Browser.setWindowBounds",
            json!({ "windowId": window, "bounds": { "width": width, "height": height } }),
        ),
        (
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": width, "height": height, "deviceScaleFactor": scale, "mobile": false,
                "screenWidth": width, "screenHeight": height,
                "screenOrientation": { "angle": 0, "type": "landscapePrimary" },
            }),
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
fn named(text: &str) -> String {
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
