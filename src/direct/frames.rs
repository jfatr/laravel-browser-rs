//! Steps inside of the frames of a page, those of another site too, which have a process and a session of their own.
//!
//! A step goes into the frames that its selector names each time it looks: a frame can be replaced, hidden or sent
//! elsewhere while the step waits. The pointer is of the whole page, so a point inside of a frame goes out through
//! each document around it, which also looks whether the frame gets what lands there.
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::page::{Click, Deadline, Place, Rect, State, is_replaced, late, named, string};
use super::steps::Presence;
use super::tab::{Home, SCRIPT, WORLD};
use super::{Error, Page};

/// How Playwright writes in a selector that what follows is inside of the frame.
const ENTER: &str = "internal:control=enter-frame";

/// How long a step waits inside of a frame before it goes there again.
const LOOK: Duration = Duration::from_millis(250);

/// How long it waits for a frame that isn't there, or that is hidden.
const ABSENT: Duration = Duration::from_millis(30);

/// The document of a frame, and the frames on the way to it.
#[derive(Debug)]
pub(super) struct Inside {
    place: Place,
    /// Whether every frame on the way can be seen.
    is_seen: bool,
    /// Each document on the way, from the page's, with the number that it gave to the frame.
    around: Vec<(Place, u64)>,
}

impl Inside {
    /// How long to look, in a step with so much time left. The document of a hidden frame can't tell when it shows.
    fn look(&self, left: Duration) -> Duration {
        left.min(if self.is_seen { LOOK } else { ABSENT })
    }
}

/// What a selector says: the selectors of the frames to go through, and what comes inside of the last one.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Path {
    pub(super) frames: Vec<String>,
    pub(super) inside: String,
}

impl Path {
    /// The frames alone.
    pub(super) fn frames(selector: &str) -> Result<Vec<String>, Error> {
        Ok(Self::of(selector)?.map_or_else(Vec::new, |path| path.frames))
    }

    /// None for a selector that stays in the page.
    pub(super) fn of(selector: &str) -> Result<Option<Self>, Error> {
        if !selector.contains(ENTER) {
            return Ok(None);
        }
        let mut frames = Vec::new();
        let mut parts = Vec::new();
        for part in split(selector) {
            if part != ENTER {
                parts.push(part);
            } else if parts.is_empty() {
                let why = format!("there is no frame to enter before `{ENTER}`: {selector}");
                return Err(Error::Selector(why));
            } else {
                frames.push(parts.join(" >> "));
                parts.clear();
            }
        }
        // One inside of quotes is for `selectors.js`, which refuses it.
        Ok((!frames.is_empty()).then(|| Self {
            frames,
            inside: parts.join(" >> "),
        }))
    }
}

/// A selector for an operation without an element, in the document of the element that `selector` names.
pub(super) fn within(selector: &str) -> Result<String, Error> {
    let frames = Path::frames(selector)?;
    let enter = |frame: &String| format!("{frame} >> {ENTER} >> ");
    Ok(frames.iter().map(enter).collect())
}

/// The parts of a selector between each `>>`, as `split` of `selectors.js` tells them.
fn split(selector: &str) -> Vec<&str> {
    let bytes = selector.as_bytes();
    let (mut parts, mut start, mut at) = (Vec::new(), 0, 0);
    let mut quote = None;
    while at < bytes.len() {
        let letter = bytes[at];
        if letter == b'\\' {
            at += 1;
        } else if quote == Some(letter) {
            quote = None;
        } else if quote.is_some() {
        } else if b"\"'`".contains(&letter) {
            // An apostrophe inside the text of `text=` is a letter.
            let text = selector[start..at].trim_start().strip_prefix("text");
            let text = text.and_then(|rest| rest.trim_start().strip_prefix('='));
            if text.is_none_or(str::is_empty) {
                quote = Some(letter);
            }
        } else if letter == b'>' && bytes.get(at + 1) == Some(&b'>') {
            parts.push(selector[start..at].trim());
            at += 1;
            start = at + 1;
        }
        at += 1;
    }
    parts.push(selector[start..].trim());
    parts
}

/// What a step gives when its frame isn't there, if that says enough, as with Playwright. The frame may have gone since
/// the step `has_begun` in it.
fn when_absent(operation: &str, argument: &Value, has_begun: bool) -> Option<Value> {
    match operation {
        "count" => Some(json!(0)),
        "texts" | "contents" => Some(json!([])),
        "visible" | "seen" | "focused" => Some(json!(false)),
        "rect" => Some(Value::Null),
        // Its element went with the frame.
        "state" if has_begun && argument["state"] == "hidden" => Some(json!({})),
        "expectVisible" if argument["visible"] == false => Some(json!({})),
        "expectCount" if argument["count"] == 0 => Some(json!({})),
        "await"
            if ["hidden", "detached"]
                .iter()
                .any(|state| argument["state"] == *state) =>
        {
            Some(json!({}))
        }
        _ => None,
    }
}

/// Whether the document that a command was for is gone, or the frame with it.
pub(super) fn is_gone(error: &Error) -> bool {
    is_replaced(error)
        || matches!(error, Error::Protocol { message, .. } if [
            "Session with given id not found",
            "No frame for given id found",
            "Frame with the given id was not found",
            "No node with given id found",
            "Could not find node with given id",
            "Could not find object with given id",
        ]
        .iter()
        .any(|known| message.contains(known)))
}

impl Page {
    /// Go into frames, one inside of the other. None when one isn't there now.
    pub(super) async fn enter(&self, frames: &[String]) -> Result<Option<Inside>, Error> {
        match self.go_into(frames).await {
            Err(error) if is_gone(&error) => Ok(None),
            entered => entered,
        }
    }

    async fn go_into(&self, frames: &[String]) -> Result<Option<Inside>, Error> {
        let mut inside = Inside {
            place: Place {
                session: None,
                world: self.world().await?,
            },
            is_seen: true,
            around: Vec::new(),
        };
        for selector in frames {
            let asked = json!({ "selector": selector, "isFrameSeen": inside.is_seen });
            let element = self.run_in(&inside.place, "enter", &asked).await?;
            let Some(number) = element["number"].as_u64() else {
                return Ok(None);
            };
            let Some(frame) = self.frame_of(&inside.place, number).await? else {
                return Ok(None);
            };
            let Some(place) = self.place_of(&frame).await? else {
                return Ok(None);
            };
            inside.is_seen = element["isSeen"] == true;
            let around = std::mem::replace(&mut inside.place, place);
            inside.around.push((around, number));
        }
        Ok(Some(inside))
    }

    /// Chrome's name of the frame that an element shows.
    async fn frame_of(&self, place: &Place, number: u64) -> Result<Option<String>, Error> {
        let element = json!({
            "expression": format!("__direct.frameOf({number})"), "uniqueContextId": place.world,
        });
        let element = self.send_to(&place.session, "Runtime.evaluate", element);
        let object = json!({ "objectId": element.await?["result"]["objectId"] });
        if object["objectId"].is_null() {
            return Ok(None);
        }
        let node = self.send_to(&place.session, "DOM.describeNode", object.clone());
        drop(self.send_to(&place.session, "Runtime.releaseObject", object));
        Ok(node.await?["node"]["frameId"].as_str().map(str::to_owned))
    }

    /// This driver's world in the document of a frame. A frame of another process, and an empty one, gets it when a
    /// step goes there.
    async fn place_of(&self, frame: &str) -> Result<Option<Place>, Error> {
        let session: Home = {
            let state = self.tab.state();
            if let Some(world) = state.world_in(frame, false) {
                return Ok(Some(world));
            }
            match state.frames.get(frame) {
                Some(known) => known.home.clone(),
                None => return Ok(None),
            }
        };
        let created = json!({ "frameId": frame, "worldName": WORLD });
        let created = self.send_to(&session, "Page.createIsolatedWorld", created);
        let script =
            json!({ "expression": SCRIPT, "contextId": created.await?["executionContextId"] });
        self.send_to(&session, "Runtime.evaluate", script).await?;
        Ok(self.tab.state().world_in(frame, false))
    }

    /// Go into frames once they are there, in a step that has until `deadline`.
    async fn enter_by(&self, frames: &[String], deadline: Deadline) -> Result<Inside, Error> {
        loop {
            if let Some(inside) = self.enter(frames).await? {
                return Ok(inside);
            }
            self.wait_for_frame(frames, deadline).await?;
        }
    }

    async fn wait_for_frame(&self, frames: &[String], deadline: Deadline) -> Result<(), Error> {
        if deadline.left().is_zero() {
            return Err(deadline.late(&absent(frames)));
        }
        tokio::time::sleep(ABSENT.min(deadline.left())).await;
        Ok(())
    }

    /// Tell a document that a step is over, without waiting.
    fn leave(&self, place: &Place, step: u64) {
        let leave = json!({
            "expression": format!("__direct.run(\"leave\", {{ step: {step} }})"),
            "uniqueContextId": place.world, "returnByValue": true,
        });
        drop(self.send_to(&place.session, "Runtime.evaluate", leave));
    }

    /// [`run_until`](Self::run_until) inside of frames.
    pub(super) async fn run_inside(
        &self,
        frames: &[String],
        operation: &str,
        mut argument: Value,
        limit: Duration,
        answer: Duration,
    ) -> Result<Value, Error> {
        let deadline = Instant::now() + limit;
        // These hold on to the element that they found first.
        let step = ["state", "scroll"]
            .contains(&operation)
            .then(|| self.next_step());
        if let Some(step) = step {
            argument["step"] = json!(step);
        }
        let mut holding: Option<Holding<'_>> = None;
        let mut has_begun = false;
        let attempt = async {
            loop {
                // The last look begins when the time is over, as in `page.js`: the frame may have changed since.
                let left = deadline.saturating_duration_since(Instant::now());
                let mut look = left;
                let failed = match self.enter(frames).await? {
                    Some(inside) => {
                        look = inside.look(left);
                        let is_there = (holding.as_ref())
                            .is_some_and(|one| one.place.world == inside.place.world);
                        if let (Some(step), false) = (step, is_there) {
                            let place = inside.place.clone();
                            holding = Some(Holding {
                                page: self,
                                place,
                                step,
                            });
                        }
                        argument["timeout"] = json!(look.as_secs_f64() * 1000.0);
                        argument["isFrameSeen"] = json!(inside.is_seen);
                        match self.run_in(&inside.place, operation, &argument).await {
                            Err(error) if is_gone(&error) => {
                                has_begun = true;
                                None
                            }
                            Err(error @ (Error::Timeout(_) | Error::Assertion(_))) => {
                                has_begun = true;
                                Some(error)
                            }
                            done => return done,
                        }
                    }
                    None => match when_absent(operation, &argument, has_begun) {
                        Some(done) => return Ok(done),
                        None => None,
                    },
                };
                if left.is_zero() {
                    return Err(match failed {
                        Some(error) => with_limit(error, look, limit),
                        None if operation.starts_with("expect") => Error::Assertion(format!(
                            "{}: {} ms exceeded",
                            absent(frames),
                            limit.as_millis()
                        )),
                        None => late(&absent(frames), limit),
                    });
                }
                if failed.is_none() {
                    tokio::time::sleep(ABSENT.min(left)).await;
                }
            }
        };
        tokio::time::timeout(answer, attempt)
            .await
            .map_err(|_| late(&format!("{operation}, the frame didn't answer"), answer))?
    }

    /// [`point_at`](Self::point_at) inside of frames. The input is sent only when each document around the element
    /// says that the frame gets it, and it counts only when the element's own document heard of it.
    pub(super) async fn point_inside(
        &self,
        step: &str,
        path: &Path,
        mut aim: Value,
        deadline: Deadline,
        commands: impl Fn(&Value, usize) -> Vec<(&'static str, Value)> + Send + Sync,
    ) -> Result<Value, Error> {
        let events = if aim["force"] == true {
            Value::Null
        } else {
            aim["events"].take()
        };
        aim["events"] = events.clone();
        aim["selector"] = json!(path.inside);
        aim["steady"] = json!(self.options.steady);
        // Any part of it may meet a frame that doesn't answer.
        let attempt = self.point_until(step, path, aim, events, deadline, commands);
        tokio::time::timeout(deadline.with_margin().left(), attempt)
            .await
            .map_err(|_| deadline.late(&format!("{step}, the frame didn't answer")))?
    }

    async fn point_until(
        &self,
        step: &str,
        path: &Path,
        mut aim: Value,
        events: Value,
        deadline: Deadline,
        commands: impl Fn(&Value, usize) -> Vec<(&'static str, Value)> + Send + Sync,
    ) -> Result<Value, Error> {
        let is_checked = aim["force"] != true;
        let mut sent = 0;
        loop {
            let inside = self.enter_by(&path.frames, deadline).await?;
            let mut guard = Guards::new(self, inside);
            aim["step"] = json!(guard.step);
            aim["isFrameSeen"] = json!(guard.inside.is_seen);
            let look = guard.inside.look(deadline.left());
            aim["timeout"] = json!(look.as_secs_f64() * 1000.0);
            let reason = match self.run_in(&guard.inside.place, "aim", &aim).await {
                Err(error) if is_gone(&error) => "the frame left".to_owned(),
                Err(error @ Error::Timeout(_)) if deadline.left().is_zero() => {
                    return Err(with_limit(error, look, deadline.limit()));
                }
                Err(Error::Timeout(_)) => continue,
                Err(error) => return Err(error),
                Ok(mut aimed) => match self
                    .outside(&guard, aimed["point"].take(), &events, is_checked)
                    .await?
                {
                    Err(reason) => reason,
                    Ok(point) => {
                        self.input(commands(&point, sent), deadline).await?;
                        sent += 1;
                        let landed = guard.landed().await?;
                        if step != "drag" {
                            self.arrive(deadline).await?;
                        }
                        match landed {
                            Some(obstacle) => obstacle,
                            None => return Ok(point),
                        }
                    }
                },
            };
            drop(guard);
            if deadline.left().is_zero() {
                return Err(deadline.late(&format!("{step} {}, {reason}", path.inside)));
            }
        }
    }

    /// Where a point of a frame is in the window, or why the frame doesn't get what lands there. A step that is
    /// forced doesn't ask.
    async fn outside(
        &self,
        guard: &Guards<'_>,
        mut point: Value,
        events: &Value,
        is_checked: bool,
    ) -> Result<Result<Value, String>, Error> {
        for (place, number) in guard.inside.around.iter().rev() {
            let asked = json!({
                "number": number, "point": point, "steady": self.options.steady && is_checked,
                "isChecked": is_checked, "events": events, "step": guard.step,
            });
            let mut there = match self.run_in(place, "outside", &asked).await {
                Err(error) if is_gone(&error) => return Ok(Err("the frame left".into())),
                there => there?,
            };
            if let Some(reason) = there["reason"].as_str() {
                return Ok(Err(reason.to_owned()));
            }
            point = there["point"].take();
        }
        Ok(Ok(point))
    }

    /// The box of an element of a frame, in the window.
    pub(super) async fn box_outside(&self, path: &Path) -> Result<Value, Error> {
        loop {
            match self.box_now(path).await {
                Err(error) if is_gone(&error) => tokio::time::sleep(ABSENT).await,
                found => return found,
            }
        }
    }

    async fn box_now(&self, path: &Path) -> Result<Value, Error> {
        let Some(inside) = self.enter(&path.frames).await? else {
            return Ok(Value::Null);
        };
        let asked = json!({ "selector": path.inside, "isFrameSeen": inside.is_seen });
        let mut found = self.run_in(&inside.place, "rect", &asked).await?;
        for (place, number) in inside.around.iter().rev() {
            if found.is_null() {
                break;
            }
            let asked = json!({ "number": number, "box": found });
            found = self.run_in(place, "outside", &asked).await?["box"].take();
        }
        Ok(found)
    }

    /// The world to act in for a step whose selector named `frames`, without waiting for them.
    pub(super) async fn place_in(&self, frames: &[String]) -> Result<Option<Place>, Error> {
        if frames.is_empty() {
            let world = self.world().await?;
            let session = None;
            return Ok(Some(Place { session, world }));
        }
        Ok(self.enter(frames).await?.map(|inside| inside.place))
    }

    /// The page's own world in a frame, once the frame is there.
    async fn page_world_in(&self, frames: &[String], deadline: Deadline) -> Result<Place, Error> {
        loop {
            let place = match self.enter(frames).await? {
                Some(inside) => {
                    let state = self.tab.state();
                    let frame = state.frame_of(&inside.place.world);
                    frame.and_then(|frame| state.world_in(&frame, true))
                }
                None => None,
            };
            if let Some(place) = place {
                return Ok(place);
            }
            self.wait_for_frame(frames, deadline).await?;
        }
    }

    /// The inside of the frame that `selector` matches, for steps, reads and assertions there. Nothing is asked of the
    /// page yet: each step goes into the frame that is there by then, and waits for it as for its element.
    ///
    /// ```no_run
    /// # async fn example(page: &laravel_browser::direct::Page) -> Result<(), laravel_browser::direct::Error> {
    /// let card = page.frame("iframe[name=card]");
    /// card.fill("#number", "4242").await?;
    /// card.press("Pay").await?;
    /// card.assert_see("Paid").await?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn frame(&self, selector: &str) -> Frame<'_> {
        Frame {
            page: self,
            within: format!("{selector} >> {ENTER}"),
        }
    }
}

fn absent(frames: &[String]) -> String {
    format!("waiting for the frame {}", frames.join(" in "))
}

/// A page says how long it waited itself, which was one look of many.
fn with_limit(error: Error, look: Duration, limit: Duration) -> Error {
    let own = format!(": {:.0} ms exceeded", look.as_secs_f64() * 1000.0);
    let whole = format!(": {} ms exceeded", limit.as_millis());
    let told = |message: String| message.replacen(&own, &whole, 1);
    match error {
        Error::Timeout(message) => Error::Timeout(told(message)),
        Error::Assertion(message) => Error::Assertion(told(message)),
        error => error,
    }
}

/// The element that a wait found first, in the document that holds on to it until the wait is over.
struct Holding<'a> {
    page: &'a Page,
    place: Place,
    step: u64,
}

impl Drop for Holding<'_> {
    fn drop(&mut self) {
        self.page.leave(&self.place, self.step);
    }
}

/// What a step of the pointer leaves in the document of its element and in those around it, until it knows where its
/// input landed: see `Guard` in `page.rs`.
struct Guards<'a> {
    page: &'a Page,
    step: u64,
    inside: Inside,
    has_landed: bool,
}

impl<'a> Guards<'a> {
    fn new(page: &'a Page, inside: Inside) -> Self {
        Self {
            page,
            step: page.next_step(),
            inside,
            has_landed: false,
        }
    }

    fn places(&self) -> impl Iterator<Item = &Place> {
        let around = self.inside.around.iter().map(|(place, _)| place);
        around.chain([&self.inside.place])
    }

    /// What got the input instead of the element. A document that is gone handled it, and when the element's own
    /// heard of it, what came to the others after that is of no concern: it may have taken its frame away.
    async fn landed(&mut self) -> Result<Option<String>, Error> {
        let last = self.inside.around.len();
        let mut heard = Vec::new();
        for (at, place) in self.places().enumerate() {
            let own = json!({ "step": self.step, "isInside": at == last });
            heard.push(match self.page.run_in(place, "landed", &own).await {
                Err(error) if is_gone(&error) => "done".to_owned(),
                landed => string(&landed?),
            });
        }
        self.has_landed = true;
        let own = heard.pop().filter(|own| own != "done");
        // Whoever got it instead says more than the element that didn't.
        Ok(own.map(|own| heard.into_iter().find(|one| one != "done").unwrap_or(own)))
    }
}

impl Drop for Guards<'_> {
    fn drop(&mut self) {
        if self.has_landed {
            return;
        }
        for place in self.places() {
            self.page.leave(place, self.step);
        }
    }
}

/// The inside of a frame, from [`Page::frame`]. Its steps are those of [`Page`] with the same names, and find their
/// elements in the frame's document.
///
/// Selectors with Playwright's `internal:control=enter-frame` do the same in the steps of [`Page`].
///
/// As with Playwright, nothing inside of a hidden frame is visible, a frame that isn't there has no elements to count,
/// and a step waits for the navigations of the page and not for those of the frame. Two frames that match are an error.
#[derive(Debug, Clone)]
pub struct Frame<'a> {
    page: &'a Page,
    /// What comes before each selector.
    within: String,
}

/// The steps of a page on an element, which are the same inside of a frame.
macro_rules! steps {
    ($($(#[$doc:meta])* $name:ident($($argument:ident: $type:ty),*) -> $result:ty;)*) => {
        $(
            $(#[$doc])*
            pub async fn $name(&self, selector: &str, $($argument: $type),*) -> Result<$result, Error> {
                self.page.$name(&self.within(selector), $($argument),*).await
            }
        )*
    };
}

impl<'a> Frame<'a> {
    fn within(&self, selector: &str) -> String {
        format!("{} >> {selector}", self.within)
    }

    /// The inside of a frame of this one.
    pub fn frame(&self, selector: &str) -> Self {
        Self {
            page: self.page,
            within: format!("{} >> {ENTER}", self.within(selector)),
        }
    }

    /// The page that the frame is in.
    pub const fn page(&self) -> &'a Page {
        self.page
    }

    steps! {
        /// [`Page::click`]
        click() -> ();
        /// [`Page::click_with`]
        click_with(click: &Click) -> ();
        /// [`Page::hover`]
        hover() -> ();
        /// [`Page::scroll_into_view`]
        scroll_into_view() -> ();
        /// [`Page::wait_for_state`]
        wait_for_state(state: State) -> ();
        /// [`Page::wait_for`]
        wait_for(there: Presence, strict: bool) -> ();
        /// [`Page::focus`]
        focus() -> ();
        /// [`Page::fill`]
        fill(value: &str) -> ();
        /// [`Page::type_text`]
        type_text(text: &str) -> ();
        /// [`Page::type_slowly`]
        type_slowly(text: &str, pause: Duration) -> ();
        /// [`Page::press_key`]
        press_key(keys: &str) -> ();
        /// [`Page::select`]
        select(choices: &[&str]) -> Vec<String>;
        /// [`Page::set_input_files`]
        set_input_files(paths: &[impl AsRef<std::path::Path> + Sync]) -> ();
        /// [`Page::check`]
        check() -> ();
        /// [`Page::uncheck`]
        uncheck() -> ();
        /// [`Page::text`]
        text() -> String;
        /// [`Page::text_content`]
        text_content() -> String;
        /// [`Page::inner_html`]
        inner_html() -> String;
        /// [`Page::value`]
        value() -> String;
        /// [`Page::attribute`]
        attribute(name: &str) -> Option<String>;
        /// [`Page::is_checked`]
        is_checked() -> bool;
        /// [`Page::is_indeterminate`]
        is_indeterminate() -> bool;
        /// [`Page::is_visible`]
        is_visible() -> bool;
        /// [`Page::is_any_visible`]
        is_any_visible() -> bool;
        /// [`Page::is_enabled`]
        is_enabled() -> bool;
        /// [`Page::is_editable`]
        is_editable() -> bool;
        /// [`Page::is_focused`]
        is_focused() -> bool;
        /// [`Page::bounding_box`], in the window of the page.
        bounding_box() -> Option<Rect>;
        /// [`Page::count`]
        count() -> usize;
        /// [`Page::texts`]
        texts() -> Vec<String>;
        /// [`Page::text_contents`]
        text_contents() -> Vec<String>;
        /// [`Page::assert_text`]
        assert_text(text: &str) -> ();
        /// [`Page::assert_visibility`]
        assert_visibility(visible: bool) -> ();
        /// [`Page::assert_enabled`]
        assert_enabled(enabled: bool) -> ();
        /// [`Page::assert_checked`]
        assert_checked(checked: bool) -> ();
        /// [`Page::assert_value`]
        assert_value(value: &str) -> ();
        /// [`Page::assert_count`]
        assert_count(count: usize) -> ();
    }

    /// [`Page::drag`], from one element of the frame to another.
    pub async fn drag(&self, from: &str, to: &str) -> Result<(), Error> {
        self.page.drag(&self.within(from), &self.within(to)).await
    }

    /// [`Page::press`]
    pub async fn press(&self, text: &str) -> Result<(), Error> {
        self.click(&named(text)).await
    }

    /// [`Page::assert_see`]
    pub async fn assert_see(&self, text: &str) -> Result<(), Error> {
        self.assert_text("css=body", text).await
    }

    /// [`Page::assert_dont_see`]. It fails when the frame isn't there, because nobody can tell what it shows.
    pub async fn assert_dont_see(&self, text: &str) -> Result<(), Error> {
        let body = self.within("css=body");
        self.page.assert_no_text(&body, text).await
    }

    /// [`Page::field`], whose selector is for the steps of this frame.
    pub async fn field(&self, name: &str) -> Result<String, Error> {
        self.ask("field", json!({ "name": name })).await
    }

    /// The title of the frame's document.
    pub async fn title(&self) -> Result<String, Error> {
        self.ask("title", json!({})).await
    }

    /// The markup of the frame's document.
    pub async fn content(&self) -> Result<String, Error> {
        self.ask("source", json!({})).await
    }

    /// The URL of the frame's document.
    pub async fn url(&self) -> Result<String, Error> {
        self.ask("url", json!({})).await
    }

    async fn ask(&self, operation: &str, mut argument: Value) -> Result<String, Error> {
        argument["selector"] = json!(self.within(""));
        Ok(string(&self.page.act(operation, argument).await?))
    }

    /// [`Page::evaluate`], in the frame's document.
    pub async fn evaluate(&self, script: &str, argument: Option<&Value>) -> Result<Value, Error> {
        let frames = Path::frames(&self.within(""))?;
        let deadline = self.page.deadline();
        let place = self.page.page_world_in(&frames, deadline);
        let place = tokio::time::timeout(deadline.with_margin().left(), place)
            .await
            .map_err(|_| deadline.late("evaluating a script, the frame didn't answer"))??;
        self.page
            .evaluate_in(&place, script, argument, deadline)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::Path;

    #[test]
    fn a_selector_says_which_frames_to_enter() {
        let enter = "internal:control=enter-frame";
        let of = |selector: &str| Path::of(&selector.replace("ENTER", enter)).unwrap();
        for (selector, frames, inside) in [
            ("iframe >> ENTER >> #b", &["iframe"][..], "#b"),
            (
                "#a >> nth=1>>ENTER>>i >> ENTER >> p >> nth=0",
                &["#a >> nth=1", "i"],
                "p >> nth=0",
            ),
            ("iframe >> ENTER >> ", &["iframe"], ""),
            ("text=it's >> ENTER >> b", &["text=it's"], "b"),
            (
                "[title='>> ENTER >>'] >> ENTER >> b",
                &["[title='>> ENTER >>']"],
                "b",
            ),
            (
                r#"[title="\" >> ñ"] >> ENTER >> b"#,
                &[r#"[title="\" >> ñ"]"#],
                "b",
            ),
        ] {
            let path = of(selector).unwrap();
            let frames: Vec<_> = (frames.iter())
                .map(|frame| frame.replace("ENTER", enter))
                .collect();
            assert_eq!(path.frames, frames, "{selector}");
            assert_eq!(path.inside, inside, "{selector}");
        }
        assert_eq!(of("#a >> b"), None);
        assert_eq!(of(r#"p >> internal:has="i >> ENTER >> b""#), None);
        assert!(Path::of(&format!("{enter} >> b")).is_err());
    }
}
