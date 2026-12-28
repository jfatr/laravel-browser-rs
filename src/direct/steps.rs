//! What a page of Pest Browser needs besides the steps of `page.rs`: keys that stay down, drags, scripts
//! whose values keep their types, and waits for the first match.
use std::time::Instant;

use serde_json::{Value, json};

use super::Error;
use super::context::metrics;
use super::page::{Page, is_replaced, key_commands, late, string};
use super::tab::thrown;

/// What [`Page::wait_for`] waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// It is in the document.
    Attached,
    /// It isn't in the document.
    Detached,
    /// It is there and can be seen.
    Visible,
    /// It isn't there, or can't be seen.
    Hidden,
}

impl Page {
    // --- Keys and pointer ---------------------------------------------------------------------------

    /// Hold a key down, for every later step until [`release_key`](Self::release_key).
    pub async fn hold_key(&self, key: &str) -> Result<(), Error> {
        let event = self.held().down(key)?;
        self.input(key_commands(vec![event])).await
    }

    /// Release a key.
    pub async fn release_key(&self, key: &str) -> Result<(), Error> {
        let event = self.held().up(key)?;
        self.input(key_commands(vec![event])).await
    }

    /// Whether [`hold_key`](Self::hold_key) holds a key that changes clicks.
    pub fn holds_modifiers(&self) -> bool {
        self.held().modifiers != 0
    }

    /// Drag an element to another one: with the events of the pointer, and with those of a native drag and
    /// drop when the page begins one.
    pub async fn drag(&self, from: &str, to: &str) -> Result<(), Error> {
        let deadline = Instant::now() + self.timeout();
        let from = self.point_of(from, deadline).await?;
        self.input(vec![
            self.mouse("mouseMoved", &from, "none", 0),
            self.mouse("mousePressed", &from, "left", 1),
        ])
        .await?;
        let to = self.point_of(to, deadline).await?;
        self.tab.state().dragged = None;
        self.act("watchDrag", json!({})).await?;
        self.send("Input.setInterceptDrags", json!({ "enabled": true }))
            .await?;
        let moved = self
            .input(vec![self.mouse("mouseMoved", &to, "left", 1)])
            .await;
        let is_native = match moved {
            Ok(()) => self
                .act("dragged", json!({}))
                .await
                .map(|begun| begun == true),
            Err(error) => Err(error),
        };
        let data = match is_native {
            Ok(true) => {
                let left = deadline.saturating_duration_since(Instant::now());
                let data = self.tab.wait(|state| state.dragged.clone());
                tokio::time::timeout(left, data)
                    .await
                    .map_err(|_| late("waiting for the drag to begin", self.timeout()))?
                    .map(Some)
            }
            Ok(false) => Ok(None),
            Err(error) => Err(error),
        };
        self.send("Input.setInterceptDrags", json!({ "enabled": false }))
            .await?;
        let Some(data) = data? else {
            return self
                .input(vec![self.mouse("mouseReleased", &to, "left", 1)])
                .await;
        };
        let modifiers = self.held().modifiers;
        let event = |kind: &str| {
            let event = json!({ "type": kind, "x": to[0], "y": to[1], "data": data, "modifiers": modifiers });
            ("Input.dispatchDragEvent", event)
        };
        self.input(vec![event("dragEnter")]).await?;
        self.input(vec![event("drop")]).await
    }

    async fn point_of(&self, selector: &str, deadline: Instant) -> Result<Value, Error> {
        let aim = json!({
            "selector": selector, "steady": self.options.steady, "enabled": false, "unguarded": true,
        });
        let left = deadline.saturating_duration_since(Instant::now());
        Ok(self.run("aim", aim, left).await?["point"].take())
    }

    /// An event of the pointer. `buttons` are the ones that are down, one for the main one.
    fn mouse(&self, kind: &str, at: &Value, button: &str, buttons: u8) -> (&'static str, Value) {
        let mut event = json!({
            "type": kind, "x": at[0], "y": at[1], "button": button, "buttons": buttons,
            "modifiers": self.held().modifiers,
        });
        if kind != "mouseMoved" {
            event["clickCount"] = json!(1);
        }
        if kind == "mouseReleased" {
            event["buttons"] = json!(0);
        }
        ("Input.dispatchMouseEvent", event)
    }

    // --- Reads and waits ----------------------------------------------------------------------------

    /// Wait until the first element that matches is `there`. With `strict`, two matches are an error.
    pub async fn wait_for(
        &self,
        selector: &str,
        there: Presence,
        strict: bool,
    ) -> Result<(), Error> {
        let state = format!("{there:?}").to_lowercase();
        self.act(
            "await",
            json!({ "selector": selector, "state": state, "strict": strict }),
        )
        .await
        .map(drop)
    }

    /// Whether one of the first hundred elements that match now is visible.
    pub async fn is_any_visible(&self, selector: &str) -> Result<bool, Error> {
        Ok(self.act("seen", json!({ "selector": selector })).await? == true)
    }

    /// Whether a field is enabled and not read-only.
    pub async fn is_editable(&self, selector: &str) -> Result<bool, Error> {
        let read = json!({ "selector": selector, "what": "editable" });
        Ok(self.act("read", read).await?["value"] == true)
    }

    /// The texts of every element that matches now and of all they contain, hidden or not.
    pub async fn text_contents(&self, selector: &str) -> Result<Vec<String>, Error> {
        let texts = self
            .act("contents", json!({ "selector": selector }))
            .await?;
        Ok(texts.as_array().into_iter().flatten().map(string).collect())
    }

    /// The document's title, whatever the page's scripts did to `document`.
    pub async fn title(&self) -> Result<String, Error> {
        Ok(string(&self.act("title", json!({})).await?))
    }

    /// The markup of the whole document.
    pub async fn content(&self) -> Result<String, Error> {
        Ok(string(&self.act("source", json!({})).await?))
    }

    /// Wait until the page has a URL that `is_it` takes, and its `load` event.
    pub async fn wait_for_url(
        &self,
        is_it: impl Fn(&str) -> bool + Send + Sync,
    ) -> Result<(), Error> {
        let limit = self.timeout();
        let arrived = self
            .tab
            .wait(|state| (state.lifecycle.contains("load") && is_it(&state.url)).then_some(()));
        tokio::time::timeout(limit, arrived)
            .await
            .map_err(|_| late("waiting for a URL", limit))?
    }

    // --- Scripts --------------------------------------------------------------------------------------

    /// Whether `source` can be read as an expression, a function included. Nothing of it runs.
    pub async fn is_expression(&self, source: &str) -> Result<bool, Error> {
        let compiled = json!({ "expression": format!("({source}\n)"), "sourceURL": "", "persistScript": false });
        let compiled = self.send("Runtime.compileScript", compiled).await?;
        Ok(compiled["exceptionDetails"].is_null())
    }

    /// Run a script in the page as [`evaluate`](Self::evaluate) does, and give its value as Playwright writes
    /// it, where a date, `undefined` and a number that JSON lacks aren't taken for something else: `wire.js`
    /// says how.
    pub async fn evaluate_typed(&self, script: &str) -> Result<Value, Error> {
        let limit = self.timeout();
        let source = format!("({})({})", include_str!("wire.js"), Value::from(script));
        let evaluated = async {
            let world = self.tab.wait(|state| state.page_world.clone()).await?;
            self.in_page(&world, &source).await
        };
        tokio::time::timeout(limit, evaluated)
            .await
            .map_err(|_| late("evaluating a script", limit))?
    }

    async fn in_page(&self, world: &str, source: &str) -> Result<Value, Error> {
        let evaluated = json!({
            "expression": source, "uniqueContextId": world, "awaitPromise": true, "returnByValue": true,
            "userGesture": true,
        });
        let mut reply = self
            .send("Runtime.evaluate", evaluated)
            .await
            .map_err(|error| {
                if is_replaced(&error) {
                    return Error::Script(REPLACED.into());
                }
                error
            })?;
        if !reply["exceptionDetails"].is_null() {
            return Err(Error::Script(thrown(&reply["exceptionDetails"])));
        }
        Ok(reply["result"]["value"].take())
    }

    /// Wait until `script` gives something true, asked in each frame of the page's drawing, and then for the
    /// promise it may be. One that throws ends the wait, and a new document begins it again.
    pub async fn wait_for_function(&self, script: &str) -> Result<(), Error> {
        let limit = self.timeout();
        let source = format!(
            "(async (source) => {{ for (;;) {{ let value = globalThis.eval(source); if (typeof value === 'function') value = value(null); \
             if (value) {{ await value; return true; }} await new Promise((resolve) => requestAnimationFrame(resolve)); }} }})({})",
            Value::from(script)
        );
        let held = async {
            loop {
                let world = self.tab.wait(|state| state.page_world.clone()).await?;
                match self.in_page(&world, &source).await {
                    Err(Error::Script(message)) if message == REPLACED => {
                        let mut state = self.tab.state();
                        if state.page_world.as_deref() == Some(&world) {
                            state.page_world = None;
                        }
                    }
                    done => return done.map(drop),
                }
            }
        };
        tokio::time::timeout(limit, held)
            .await
            .map_err(|_| late("waiting for a function", limit))?
    }

    /// Run a script in the page and in each frame inside of it. One in another process is an error, because
    /// this engine can't reach it.
    pub async fn evaluate_everywhere(&self, script: &str) -> Result<(), Error> {
        let worlds: Vec<String> = {
            let state = self.tab.state();
            if state.has_far_frames || state.worlds.len() != state.frames.len() {
                return Err(Error::Selector(
                    "a frame that this engine can't reach".into(),
                ));
            }
            (state.worlds.values())
                .map(|(_, world)| world.clone())
                .collect()
        };
        for world in worlds {
            let evaluated = json!({
                "expression": script, "uniqueContextId": world,
            });
            let reply = self.send("Runtime.evaluate", evaluated).await?;
            if !reply["exceptionDetails"].is_null() {
                return Err(Error::Script(thrown(&reply["exceptionDetails"])));
            }
        }
        Ok(())
    }

    /// Whether the page has a frame of another process, which this engine doesn't follow.
    pub fn has_far_frames(&self) -> bool {
        self.tab.state().has_far_frames
    }

    /// Give each document a function `name` that takes a text and tells it to [`heard`](Self::heard).
    pub async fn listen(&self, name: &str) -> Result<(), Error> {
        self.send("Runtime.addBinding", json!({ "name": name }))
            .await
            .map(drop)
    }

    /// What the documents of the page, and not of its frames, told a function of [`listen`](Self::listen).
    pub fn heard(&self, name: &str) -> Vec<String> {
        let state = self.tab.state();
        let told = state.heard.iter().filter(|(known, _)| known == name);
        told.map(|(_, text)| text.clone()).collect()
    }

    // --- The window -----------------------------------------------------------------------------------

    /// The size of the window, on the device that the context has.
    pub async fn set_viewport(&self, width: u32, height: u32) -> Result<(), Error> {
        let device = self.options.device.clone().unwrap_or_default();
        self.send(
            "Emulation.setDeviceMetricsOverride",
            metrics((width, height), &device),
        )
        .await
        .map(drop)
    }

    /// A JPEG of one element, with no caret. `quality` goes up to 100.
    pub async fn jpeg_element(&self, selector: &str, quality: u8) -> Result<Vec<u8>, Error> {
        self.element_picture(selector, json!({ "format": "jpeg", "quality": quality }))
            .await
    }
}

const REPLACED: &str = "Execution context was destroyed, most likely because of a navigation";
