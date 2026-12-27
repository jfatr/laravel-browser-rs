use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Value, json};

use super::chrome::Browser;
use super::context::ContextOptions;
use super::tab::{Tab, thrown};
use super::{Error, keyboard};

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

/// The tab of a [`Context`](super::Context). Selectors are the part of Playwright's syntax that
/// `page.js` reads: CSS, `text=`, `role=`, `xpath=`, `id=`, `data-testid=`, `nth=`, `visible=`,
/// joined by `>>`, and `:has-text()`, `:text()`, `:text-is()` and `:visible` at the end of CSS.
///
/// Every step waits for its element and fails with an [`Error`] when two match.
#[derive(Debug)]
pub struct Page {
    browser: Browser,
    session: String,
    tab: Arc<Tab>,
    options: ContextOptions,
}

/// Whether the document that ran a command was replaced before it answered.
fn is_replaced(error: &Error) -> bool {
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

fn late(what: &str, limit: Duration) -> Error {
    Error::Timeout(format!("{what}: {} ms exceeded", limit.as_millis()))
}

impl Page {
    pub(super) const fn new(
        browser: Browser,
        session: String,
        tab: Arc<Tab>,
        options: ContextOptions,
    ) -> Self {
        Self {
            browser,
            session,
            tab,
            options,
        }
    }

    pub(super) fn session(&self) -> &str {
        &self.session
    }

    pub(super) fn closed(&self) {
        self.tab.close("its context was dropped");
    }

    fn send(
        &self,
        method: &'static str,
        params: Value,
    ) -> impl Future<Output = Result<Value, Error>> + Send + use<> {
        self.browser
            .chrome
            .send(Some(&self.session), method, params)
    }

    /// Run an operation of `page.js`, again in the next document when a navigation replaces this one.
    /// No operation acts on the page before it answers, except `fill` and `select`, which would
    /// have acted on a document that's gone.
    async fn run(
        &self,
        operation: &str,
        mut argument: Value,
        limit: Duration,
    ) -> Result<Value, Error> {
        let deadline = Instant::now() + limit;
        let attempt = async {
            loop {
                let world = self.tab.wait(|state| state.driver_world.clone()).await?;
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
                        self.forget(&world);
                    }
                    reply => return reply,
                }
            }
        };
        let reply = tokio::time::timeout(limit + MARGIN, attempt)
            .await
            .map_err(|_| late(&format!("{operation}, the page didn't answer"), limit))??;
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

    async fn act(&self, operation: &str, argument: Value) -> Result<Value, Error> {
        self.run(operation, argument, self.options.timeout).await
    }

    async fn expect(&self, operation: &str, argument: Value) -> Result<(), Error> {
        self.run(operation, argument, self.options.assertion_timeout)
            .await
            .map(drop)
    }

    /// Send input and wait until the page handled all of it. A page that input takes away handled it.
    async fn input(&self, commands: Vec<(&'static str, Value)>) -> Result<(), Error> {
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
        tokio::time::timeout(self.options.timeout, handled)
            .await
            .map_err(|_| late("the page didn't take the input", self.options.timeout))?
    }

    /// Wait until the navigation that a step asked for shows its document, as Playwright's actions do.
    async fn arrive(&self) -> Result<(), Error> {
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
        tokio::time::timeout(self.options.timeout, arrived)
            .await
            .map_err(|_| late("waiting for scheduled navigations", self.options.timeout))?
    }

    // --- Navigation -------------------------------------------------------------------------------

    /// Load `url` and wait for its `load` event.
    pub async fn goto(&self, url: &str) -> Result<(), Error> {
        self.load(url, "Page.navigate", json!({ "url": url })).await
    }

    /// Load the page again.
    pub async fn reload(&self) -> Result<(), Error> {
        let url = self.url();
        self.load(&url, "Page.reload", json!({})).await
    }

    async fn load(&self, url: &str, method: &'static str, params: Value) -> Result<(), Error> {
        let before = self.tab.state().commits;
        let loaded = async {
            let reply = self.send(method, params).await?;
            if let Some(error) = reply["errorText"].as_str() {
                return Err(Error::Navigation(format!("{error} at {url}")));
            }
            // Going to another fragment of the same page loads nothing.
            if method == "Page.navigate" && reply["loaderId"].is_null() {
                return Ok(());
            }
            self.tab
                .wait(|state| {
                    (state.commits > before && state.lifecycle.contains("load")).then_some(())
                })
                .await
        };
        let limit = self.options.timeout;
        match tokio::time::timeout(limit, loaded).await {
            Ok(result) => result,
            Err(_) => {
                drop(self.send("Page.stopLoading", json!({})));
                Err(late(
                    &format!("navigating to {url}, waiting until \"load\""),
                    limit,
                ))
            }
        }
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
        let deadline = Instant::now() + self.options.timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let aim =
                json!({ "selector": selector, "steady": self.options.steady, "enabled": true });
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
                    }),
                )
            };
            self.input(vec![
                mouse("mouseMoved", "none", 0),
                mouse("mousePressed", "left", 1),
                mouse("mouseReleased", "left", 1),
            ])
            .await?;
            let landed = self.act("landed", json!({})).await?;
            self.arrive().await?;
            match landed.as_str() {
                Some(obstacle) if obstacle != "done" => {
                    if Instant::now() >= deadline {
                        return Err(late(
                            &format!("click {selector}, {obstacle}"),
                            self.options.timeout,
                        ));
                    }
                }
                _ => return Ok(()),
            }
        }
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
        self.input(keyboard::type_text(text)).await?;
        self.settle().await
    }

    /// Focus an element and press a key, or keys together, such as `Enter` or `Control+A`.
    pub async fn press_key(&self, selector: &str, keys: &str) -> Result<(), Error> {
        let events = keyboard::press(keys)?;
        self.act("focus", json!({ "selector": selector })).await?;
        self.input(key_commands(events)).await?;
        self.settle().await
    }

    async fn press_keys(&self, keys: &str) -> Result<(), Error> {
        self.input(key_commands(keyboard::press(keys)?)).await
    }

    /// Wait for the document of a navigation that keys or a choice asked for.
    async fn settle(&self) -> Result<(), Error> {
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
    /// which is called with `argument`.
    pub async fn evaluate(&self, script: &str, argument: Option<&Value>) -> Result<Value, Error> {
        let called = |argument: &Value| format!("({script})({argument})");
        let source = argument.map_or_else(|| script.to_owned(), called);
        let result = self.evaluate_source(&source).await?;
        if result["type"] == "function" {
            return Ok(self.evaluate_source(&called(&Value::Null)).await?["value"].take());
        }
        Ok(result["value"].clone())
    }

    async fn evaluate_source(&self, source: &str) -> Result<Value, Error> {
        let limit = self.options.timeout;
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
        let mut reply = tokio::time::timeout(limit, evaluated)
            .await
            .map_err(|_| late("evaluating a script", limit))?
            .map_err(|error| {
                if is_replaced(&error) {
                    return Error::Script(
                        "Execution context was destroyed, most likely because of a navigation"
                            .into(),
                    );
                }
                match error {
                    // Such as a value that refers to itself.
                    Error::Protocol { message, .. } => Error::Script(message),
                    error => error,
                }
            })?;
        if !reply["exceptionDetails"].is_null() {
            return Err(Error::Script(thrown(&reply["exceptionDetails"])));
        }
        Ok(reply["result"].take())
    }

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
        let metrics = self.send("Page.getLayoutMetrics", json!({})).await?;
        self.capture_clip(&metrics["cssContentSize"]).await
    }

    /// A PNG of one element.
    pub async fn screenshot_element(&self, selector: &str) -> Result<Vec<u8>, Error> {
        let area = self.act("box", json!({ "selector": selector })).await?;
        self.capture_clip(&area).await
    }

    async fn capture_clip(&self, area: &Value) -> Result<Vec<u8>, Error> {
        // Whole pixels, as Playwright cuts them.
        let edge = |at: &str| area[at].as_f64().unwrap_or_default();
        let (x, y) = (edge("x").floor(), edge("y").floor());
        let (right, bottom) = (
            (edge("x") + edge("width")).ceil(),
            (edge("y") + edge("height")).ceil(),
        );
        self.capture(json!({
            "captureBeyondViewport": true,
            "clip": { "x": x, "y": y, "width": right - x, "height": bottom - y, "scale": 1 },
        }))
        .await
    }

    async fn capture(&self, params: Value) -> Result<Vec<u8>, Error> {
        let limit = self.options.timeout;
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

fn key_commands(events: Vec<Value>) -> Vec<(&'static str, Value)> {
    events
        .into_iter()
        .map(|event| ("Input.dispatchKeyEvent", event))
        .collect()
}

/// The buttons and links whose accessible name contains `text`.
fn named(text: &str) -> String {
    format!("button-or-link={}", Value::from(text))
}

fn string(value: &Value) -> String {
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
