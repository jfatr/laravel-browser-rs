//! What a page of Pest Browser needs besides the steps of `page.rs`: keys that stay down, drags, scripts
//! whose values keep their types, and waits for the first match.
use serde_json::{Value, json};

use super::Error;
use super::chrome::Chrome;
use super::frames::{Path, within};
use super::page::{Deadline, Page, is_replaced, key_commands, late, string};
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
        self.check_keys(key)?;
        let event = self.held().down(key)?;
        self.input(key_commands(vec![event]), self.deadline()).await
    }

    /// Release a key.
    pub async fn release_key(&self, key: &str) -> Result<(), Error> {
        let event = self.held().up(key)?;
        self.input(key_commands(vec![event]), self.deadline()).await
    }

    /// Whether [`hold_key`](Self::hold_key) holds a key that changes clicks.
    pub fn holds_modifiers(&self) -> bool {
        self.held().modifiers != 0
    }

    /// Drag an element to another one: with the events of the pointer, and with those of a native drag and
    /// drop when the page begins one.
    pub async fn drag(&self, from: &str, to: &str) -> Result<(), Error> {
        let deadline = self.deadline();
        let aim = json!({ "enabled": false, "events": "mouse" });
        self.point_at("drag", from, aim, deadline, |from, number| {
            // The button stays down after a press that something else got, as Playwright's does.
            let (button, buttons) = if number == 0 {
                ("none", 0)
            } else {
                ("left", 1)
            };
            vec![
                self.mouse("mouseMoved", from, button, buttons),
                self.mouse("mousePressed", from, "left", 1),
            ]
        })
        .await?;
        let to = self.point_of(to, deadline).await?;
        self.tab.state().dragged = None;
        // The document that has the pointer sees it move, and a drag begin.
        let own = json!({ "selector": within(from)? });
        self.act_by("watchDrag", own.clone(), deadline).await?;
        let intercept = json!({ "enabled": true });
        self.ask_by("Input.setInterceptDrags", intercept, deadline)
            .await?;
        let moved = self
            .input(vec![self.mouse("mouseMoved", &to, "left", 1)], deadline)
            .await;
        let is_native = match moved {
            Ok(()) => self
                .act_by("dragged", own, deadline)
                .await
                .map(|begun| begun == true),
            Err(error) => Err(error),
        };
        let data = match is_native {
            Ok(true) => {
                let data = self.tab.wait(|state| state.dragged.clone());
                tokio::time::timeout(deadline.left(), data)
                    .await
                    .map_err(|_| deadline.late("waiting for the drag to begin"))?
                    .map(Some)
            }
            Ok(false) => Ok(None),
            Err(error) => Err(error),
        };
        // Whatever came of the drag, and with some time of its own.
        let intercept = json!({ "enabled": false });
        self.ask_by("Input.setInterceptDrags", intercept, deadline.with_margin())
            .await?;
        let Some(data) = data? else {
            return self
                .input(vec![self.mouse("mouseReleased", &to, "left", 1)], deadline)
                .await;
        };
        let modifiers = self.held().modifiers;
        let event = |kind: &str| {
            let event = json!({ "type": kind, "x": to[0], "y": to[1], "data": data, "modifiers": modifiers });
            ("Input.dispatchDragEvent", event)
        };
        self.input(vec![event("dragEnter")], deadline).await?;
        self.input(vec![event("drop")], deadline).await
    }

    async fn point_of(&self, selector: &str, deadline: Deadline) -> Result<Value, Error> {
        if let Some(path) = Path::of(selector)? {
            let aim = json!({ "enabled": false });
            return self
                .point_inside("drag to", &path, aim, deadline, |_, _| Vec::new())
                .await;
        }
        let aim = json!({
            "selector": selector, "steady": self.options.steady, "enabled": false,
        });
        Ok(self.act_by("aim", aim, deadline).await?["point"].take())
    }

    /// An event of the pointer. `buttons` are the ones that are down, one for the main one.
    pub(super) fn mouse(
        &self,
        kind: &str,
        at: &Value,
        button: &str,
        buttons: u8,
    ) -> (&'static str, Value) {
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
        self.act_by(
            "await",
            json!({ "selector": selector, "state": state, "strict": strict }),
            self.deadline(),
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
        Ok(self.act_by("read", read, self.deadline()).await?["value"] == true)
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
        Ok(match self.act("source", json!({})).await? {
            Value::String(source) => source,
            _ => String::new(),
        })
    }

    /// Wait until the page has a URL that `is_it` takes, and its `load` event.
    pub async fn wait_for_url(
        &self,
        is_it: impl Fn(&str) -> bool + Send + Sync,
    ) -> Result<(), Error> {
        let limit = self.timeout();
        let arrived = async {
            let mut seen = None;
            loop {
                // Asked once for each navigation, without the lock: it may ask the page for more.
                let (count, url) = self.tab.wait(|state| state.loaded(seen)).await?;
                if is_it(&url) {
                    return Ok(());
                }
                seen = Some(count);
            }
        };
        tokio::time::timeout(limit, arrived)
            .await
            .map_err(|_| late("waiting for a URL", limit))?
    }

    // --- Scripts --------------------------------------------------------------------------------------

    /// Whether `source` can be read as an expression, a function included. Nothing of it runs.
    pub async fn is_expression(&self, source: &str) -> Result<bool, Error> {
        if self.is_on_blood() {
            // It compiles nothing for the command below, and says that all is well.
            let source = Value::from(format!("({source}\n)"));
            return Ok(self.act("compiles", json!({ "source": source })).await? == true);
        }
        let compiled = json!({ "expression": format!("({source}\n)"), "sourceURL": "", "persistScript": false });
        let compiled = self.ask("Runtime.compileScript", compiled).await?;
        Ok(compiled["exceptionDetails"].is_null())
    }

    /// Run a script in the page as [`evaluate`](Self::evaluate) does, and give its value as Playwright writes
    /// it, where a date, `undefined` and a number that JSON lacks aren't taken for something else: `wire.js`
    /// says how.
    pub async fn evaluate_typed(&self, script: &str) -> Result<Value, Error> {
        let limit = self.timeout();
        let source = format!("({})({})", include_str!("wire.js"), Value::from(script));
        let evaluated = async {
            let world = self.tab.world(|state| &state.page_world).await?;
            self.in_page(&world, &source).await
        };
        tokio::time::timeout(limit, evaluated)
            .await
            .map_err(|_| late("evaluating a script", limit))?
    }

    pub(super) async fn in_page(&self, world: &str, source: &str) -> Result<Value, Error> {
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
    /// promise it may be. One that gives a function is run once, and the function asked each time. One that
    /// throws ends the wait, and a new document begins it again.
    pub async fn wait_for_function(&self, script: &str) -> Result<(), Error> {
        let limit = self.timeout();
        let deadline = Deadline::after(limit);
        let held = async {
            loop {
                let world = self.tab.world(|state| &state.page_world).await?;
                match self.look(&world, script, deadline).await {
                    Err(error) if is_replaced(&error) => {
                        let mut state = self.tab.state();
                        if state.page_world.as_deref() == Some(&world) {
                            state.page_world = None;
                        }
                    }
                    done => return done,
                }
            }
        };
        tokio::time::timeout(limit, held)
            .await
            .map_err(|_| late("waiting for a function", limit))?
    }

    /// Look in one document until `script` gives something true.
    async fn look(&self, world: &str, script: &str, deadline: Deadline) -> Result<(), Error> {
        let source = format!(
            "({})({}, {})",
            include_str!("look.js"),
            Value::from(script),
            deadline.left().as_secs_f64() * 1000.0
        );
        let began = json!({
            "expression": source, "uniqueContextId": world, "userGesture": true,
        });
        let began = self.make("Runtime.evaluate", began, stop_looking).await?;
        if !began["exceptionDetails"].is_null() {
            return Err(Error::Script(thrown(&began["exceptionDetails"])));
        }
        // From here on dropping it stops the looks.
        let looks = Looks { page: self, began };
        let done = json!({
            "objectId": looks.began["result"]["objectId"],
            "functionDeclaration": "function () { return this.done; }",
            "awaitPromise": true, "returnByValue": true, "userGesture": true,
        });
        let done = self.send("Runtime.callFunctionOn", done).await?;
        if !done["exceptionDetails"].is_null() {
            return Err(Error::Script(thrown(&done["exceptionDetails"])));
        }
        Ok(())
    }

    /// Run a script in the page and in each frame inside of it, in all of them before it waits for the promises
    /// it gives. A frame in another process is an error, because this engine can't reach it.
    pub async fn evaluate_everywhere(&self, script: &str) -> Result<(), Error> {
        self.tab.check()?;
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
        let limit = self.timeout();
        // Without its value, which may be one that can't be written.
        let sent: Vec<_> = (worlds.into_iter())
            .map(|world| json!({ "expression": script, "uniqueContextId": world, "awaitPromise": true, "userGesture": true }))
            .map(|evaluated| self.send("Runtime.evaluate", evaluated))
            .collect();
        let evaluated = async {
            for reply in sent {
                let reply = reply.await?;
                if !reply["exceptionDetails"].is_null() {
                    return Err(Error::Script(thrown(&reply["exceptionDetails"])));
                }
            }
            Ok(())
        };
        tokio::time::timeout(limit, evaluated)
            .await
            .map_err(|_| late("evaluating a script in every frame", limit))?
    }

    /// Whether the page has a frame of another process, which
    /// [`evaluate_everywhere`](Self::evaluate_everywhere) can't reach.
    pub fn has_far_frames(&self) -> bool {
        self.tab.state().has_far_frames
    }

    /// Give each document a function `name` that takes a text and tells it to [`heard`](Self::heard).
    pub async fn listen(&self, name: &str) -> Result<(), Error> {
        self.ask("Runtime.addBinding", json!({ "name": name }))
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
        let scale = self
            .options
            .device
            .as_ref()
            .map_or(1.0, |device| device.scale);
        self.resize(width, height, scale).await
    }

    /// A JPEG of one element, with no caret. `quality` goes up to 100.
    pub async fn jpeg_element(&self, selector: &str, quality: u8) -> Result<Vec<u8>, Error> {
        self.element_picture(selector, json!({ "format": "jpeg", "quality": quality }))
            .await
    }
}

/// What `look.js` gave: a page that goes on looking until this goes.
struct Looks<'a> {
    page: &'a Page,
    began: Value,
}

impl Drop for Looks<'_> {
    fn drop(&mut self) {
        self.page.end(&self.began, stop_looking);
    }
}

fn stop_looking(chrome: &Chrome, session: Option<&str>, began: &Value) {
    let object = &began["result"]["objectId"];
    let stop = json!({ "objectId": object, "functionDeclaration": "function () { this.stop(); }" });
    drop(chrome.send(session, "Runtime.callFunctionOn", stop));
    let object = json!({ "objectId": object });
    drop(chrome.send(session, "Runtime.releaseObject", object));
}

pub(super) const REPLACED: &str =
    "Execution context was destroyed, most likely because of a navigation";
