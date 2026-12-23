use serde_json::Value;

use super::Direction;
use super::pattern::TextPattern;

/// What the app shows, read from the accessibility tree.
#[derive(Debug)]
pub(super) struct Screen {
    /// Parents come before what they contain.
    elements: Vec<Element>,
    /// The number that ties an element's reference to this reading of the screen.
    generation: Option<u64>,
    /// Why this isn't the app's whole screen, if it isn't.
    lacking: Option<Lacking>,
    /// Whether something here is of the app. On iOS the driver fails when the app is stopped.
    pub(super) has_app: bool,
}

/// The package of Android's own bars.
const ANDROID_SYSTEM: &str = "com.android.systemui";
/// What agent-device 0.21 warns of when a sheet of iOS, such as Safari's or Apple Pay's, is what
/// it read.
const SYSTEM_SHEET: &str = "presented over the app";

/// Why a reading isn't the app's whole screen.
#[derive(Debug)]
enum Lacking {
    /// The driver didn't read all of it: what's missing can be anywhere.
    Cut(String),
    /// An alert or a sheet of iOS is in front, and only that was read.
    Covered,
    /// Another program is in front, on Android.
    Behind(String),
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Element {
    position: usize,
    /// The position of the element that contains it.
    parent: Option<usize>,
    kind: String,
    reference: String,
    identifier: String,
    label: String,
    /// What a screen reader calls it, when that isn't its text.
    name: String,
    value: String,
    placeholder: String,
    pub(super) enabled: bool,
    uncovered: bool,
    pub(super) selected: bool,
    /// Whether some of it is inside the screen and it's of the app, not of its keyboard.
    shown: bool,
    pub(super) frame: Frame,
}

/// Where an element is, from the top left of the screen: in points on iOS, in pixels on Android.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// The distance to the left of the screen.
    pub x: f64,
    /// The distance to the top of the screen.
    pub y: f64,
    /// The width.
    pub width: f64,
    /// The height.
    pub height: f64,
}

/// How to get to an element, one step after another. The first ones look at the whole screen.
#[derive(Debug, Clone)]
pub(super) enum Step {
    /// What's inside the elements found so far and is like this.
    Find(By),
    /// Those of them that have this name.
    Named(TextPattern),
    /// Those of them that show this text, or contain something that does.
    WithText(TextPattern),
    /// Those of them that show this text among others, or contain something that does.
    Containing(TextPattern),
    Nth(usize),
    Last,
}

#[derive(Debug, Clone)]
pub(super) enum By {
    TestId(TextPattern),
    Text(TextPattern),
    Label(TextPattern),
    Placeholder(TextPattern),
    Value(TextPattern),
    Role(String),
    /// The text of `text=…`: part of it is enough, in any case.
    SomeText(String),
    /// The text of a button or link, or else of anything.
    Button(String),
}

impl By {
    /// `#login-button` for a `testID`, or `text=Log in`.
    pub(super) fn parse(selector: &str) -> Result<Self, String> {
        if let Some(id) = selector.strip_prefix('#')
            && !id.is_empty()
        {
            return Ok(Self::TestId(id.into()));
        }
        if let Some(text) = selector.strip_prefix("text=")
            && !text.is_empty()
        {
            return Ok(Self::SomeText(text.to_owned()));
        }
        Err("in an app, name an element by its testID (`#login-button`) or by its text (`text=Log in`)".to_owned())
    }
}

impl Screen {
    /// Reads the `data` of an `agent-device snapshot --json`, of an app with this `package` on
    /// Android.
    pub(super) fn read(data: &Value, package: Option<&str>) -> Result<Self, String> {
        let nodes = data["nodes"]
            .as_array()
            .ok_or("agent-device answered without the screen's elements")?;
        // Android tells whether each element is visible; on iOS the first one is the screen.
        let whole = nodes.first().map(Frame::read);
        let mut elements: Vec<Element> = Vec::with_capacity(nodes.len());
        for (position, node) in nodes.iter().enumerate() {
            let parent = node["parentIndex"].as_u64().and_then(|parent| {
                nodes[..position]
                    .iter()
                    .rposition(|node| node["index"].as_u64() == Some(parent))
            });
            let mut element = Element::read(node, position, parent, whole);
            // agent-device leaves out a text that repeats the one around it, as the only card of a
            // list has that of the whole list, and also a long testID.
            let outer = |field: fn(&Element) -> &String| {
                ancestors(&elements, parent)
                    .map(field)
                    .find(|text| !text.is_empty())
                    .cloned()
                    .unwrap_or_default()
            };
            if node["inheritsLabel"] == true {
                element.label = outer(|element| &element.label);
            }
            if node["inheritsIdentifier"] == true {
                element.identifier = outer(|element| &element.identifier);
            }
            elements.push(element);
        }
        Ok(Self {
            elements,
            generation: data["refsGeneration"].as_u64(),
            lacking: lacking(data, nodes, package),
            has_app: package
                .is_none_or(|package| nodes.iter().any(|node| node["bundleId"] == package)),
        })
    }

    /// Whether this is the app's whole screen, so that what isn't here isn't there. Without it,
    /// an app that closed or is behind something else would seem to have lost its content.
    pub(super) fn whole(&self) -> Result<(), String> {
        match &self.lacking {
            Some(Lacking::Cut(reason) | Lacking::Behind(reason)) => Err(reason.clone()),
            Some(Lacking::Covered) => Err("the app is behind a window of the system".to_owned()),
            None => Ok(()),
        }
    }

    /// Whether a window of iOS is in front of the app: then nothing of the app can be used, but
    /// what the window shows is here. On Android it's another program, as the launcher is.
    pub(super) const fn is_covered(&self) -> bool {
        matches!(self.lacking, Some(Lacking::Covered))
    }

    /// What was `picked` among several, unless the one to pick can be in what wasn't read.
    fn certain<'a>(&self, picked: Vec<&'a Element>) -> Result<Vec<&'a Element>, String> {
        match &self.lacking {
            Some(Lacking::Cut(reason)) if !picked.is_empty() => Err(format!(
                "what matches may not be the one: {reason}, or name it by its testID"
            )),
            _ => Ok(picked),
        }
    }

    /// Whether so little of `element` is in sight that it can't be used, because the edge that
    /// `direction` brings content from cuts it. agent-device ends what is cut exactly there. A thin
    /// element that is whole and touches that edge looks the same.
    pub(super) fn is_cut(&self, element: &Element, direction: Direction) -> bool {
        let edge = |frame: Frame| match direction {
            Direction::Up => frame.y,
            Direction::Down => frame.y + frame.height,
            Direction::Left => frame.x,
            Direction::Right => frame.x + frame.width,
        };
        let vertical = matches!(direction, Direction::Up | Direction::Down);
        let length = if vertical {
            element.frame.height
        } else {
            element.frame.width
        };
        length < 8.0
            && ancestors(&self.elements, element.parent)
                .map(|around| (around, edge(around.frame)))
                .any(|(around, end)| {
                    around.clips(vertical) && (end - edge(element.frame)).abs() <= 1.0
                })
    }

    /// The elements `steps` lead to, in the order of the screen. It fails when they pick one among
    /// several and part of the screen wasn't read.
    pub(super) fn find_all(&self, steps: &[Step]) -> Result<Vec<&Element>, String> {
        let mut found: Option<Vec<&Element>> = None;
        for step in steps {
            let before = found.take();
            found = Some(match step {
                Step::Find(by) => {
                    let within = self.elements.iter().filter(|element| {
                        element.shown
                            && before.as_ref().is_none_or(|outers| {
                                outers.iter().any(|outer| self.contains(outer, element))
                            })
                    });
                    self.matching(&within.collect::<Vec<_>>(), by)?
                }
                Step::Named(name) => {
                    let mut found = before.unwrap_or_default();
                    found.retain(|element| name.is(element.name()));
                    found
                }
                Step::WithText(text) => {
                    let mut found = before.unwrap_or_default();
                    found.retain(|element| self.has_text(element, |shown| text.is(shown)));
                    found
                }
                Step::Containing(text) => {
                    let mut found = before.unwrap_or_default();
                    found.retain(|element| {
                        self.has_text(element, |shown| text.is_in_any_case(shown))
                    });
                    found
                }
                Step::Nth(position) => {
                    let one = before.and_then(|found| found.get(*position).copied());
                    self.certain(one.into_iter().collect())?
                }
                Step::Last => {
                    let one = before.and_then(|found| found.last().copied());
                    self.certain(one.into_iter().collect())?
                }
            });
        }
        Ok(found.unwrap_or_default())
    }

    /// The only element `steps` lead to.
    pub(super) fn find(&self, steps: &[Step]) -> Result<&Element, String> {
        match *self.find_all(steps)? {
            [] => Err("nothing on the screen matches".to_owned()),
            [element] => Ok(element),
            ref several => Err(format!("{} elements match", several.len())),
        }
    }

    fn matching<'a>(&self, elements: &[&'a Element], by: &By) -> Result<Vec<&'a Element>, String> {
        let those = |matches: &dyn Fn(&Element) -> bool| -> Vec<&'a Element> {
            elements
                .iter()
                .filter(|element| matches(element))
                .copied()
                .collect()
        };
        // Those with only this text win over those that show it among others.
        let showing = |elements: &[&'a Element], text: &str| {
            let (found, exact) = showing(elements, text);
            let found = self.innermost(&found, |_, _| true);
            if exact {
                Ok(found)
            } else {
                self.certain(found)
            }
        };
        Ok(match by {
            By::TestId(id) => {
                let found =
                    those(&|element| !element.identifier.is_empty() && id.is(&element.identifier));
                // A native field can repeat the testID of the view it's in.
                self.innermost(&found, |outer, inner| outer.identifier == inner.identifier)
            }
            By::Text(text) => {
                let found = those(&|element| !element.label.is_empty() && text.is(&element.label));
                self.innermost(&found, |_, _| true)
            }
            By::Label(text) => {
                let found = those(&|element| !element.name().is_empty() && text.is(element.name()));
                self.innermost(&found, |_, _| true)
            }
            By::Placeholder(text) => {
                those(&|element| !element.placeholder.is_empty() && text.is(&element.placeholder))
            }
            By::Value(text) => {
                those(&|element| !element.value.is_empty() && text.is(&element.value))
            }
            By::Role(role) => those(&|element| element.kind == *role || element.role() == role),
            By::SomeText(text) => showing(elements, text)?,
            By::Button(text) => {
                let buttons = those(&|element| matches!(element.kind.as_str(), "button" | "link"));
                let named = showing(&buttons, text)?;
                // In React Native, something that takes a press has no role unless it's given one.
                if named.is_empty() {
                    self.certain(showing(elements, text)?)?
                } else {
                    named
                }
            }
        })
    }

    /// `found` without the elements that contain another of them that's the `same`: a container
    /// repeats the text of what's inside.
    fn innermost<'a>(
        &self,
        found: &[&'a Element],
        same: impl Fn(&Element, &Element) -> bool,
    ) -> Vec<&'a Element> {
        found
            .iter()
            .filter(|outer| {
                !found
                    .iter()
                    .any(|inner| self.contains(outer, inner) && same(outer, inner))
            })
            .copied()
            .collect()
    }

    fn contains(&self, outer: &Element, inner: &Element) -> bool {
        std::iter::successors(inner.parent, |&parent| self.elements[parent].parent)
            .any(|parent| parent == outer.position)
    }

    fn has_text(&self, element: &Element, matches: impl Fn(&str) -> bool) -> bool {
        self.elements
            .iter()
            .filter(|inner| {
                inner.shown && (inner.position == element.position || self.contains(element, inner))
            })
            .any(|inner| inner.shown_texts().any(&matches))
    }

    /// Whether `element`, or something inside it, shows `text` among others.
    pub(super) fn shows_in(&self, element: &Element, text: &TextPattern) -> bool {
        self.has_text(element, |shown| text.is_in(shown))
    }

    pub(super) fn shows(&self, text: &TextPattern) -> bool {
        self.elements
            .iter()
            .any(|element| element.shown && element.shown_texts().any(|shown| text.is_in(shown)))
    }

    /// How `agent-device` names the element, valid only while the screen stays as it was read.
    pub(super) fn reference(&self, element: &Element) -> String {
        self.generation.map_or_else(
            || format!("@{}", element.reference),
            |generation| format!("@{}~s{generation}", element.reference),
        )
    }

    /// The texts on the screen, to tell what a failed test was looking at.
    pub(super) fn describe(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        for element in self.elements.iter().filter(|element| element.shown) {
            let id = match element.identifier.as_str() {
                "" => String::new(),
                id => format!(" #{id}"),
            };
            let line = format!("  {}{id} {:?}", element.kind, element.text());
            if (!element.text().is_empty() || !id.is_empty()) && !lines.contains(&line) {
                lines.push(line);
            }
        }
        lines.join("\n")
    }
}

/// Why these nodes aren't the app's whole screen, if they aren't.
fn lacking(data: &Value, nodes: &[Value], package: Option<&str>) -> Option<Lacking> {
    let quality = &data["snapshotQuality"];
    let cut = data["truncated"] == true || quality["state"] == "sparse";
    if nodes.is_empty() || cut {
        let what = if nodes.is_empty() {
            "agent-device read an empty screen"
        } else {
            "agent-device couldn't read the whole screen"
        };
        let why = quality["reason"].as_str();
        let why = why.map(|why| format!(" ({why})")).unwrap_or_default();
        return Some(Lacking::Cut(format!(
            "{what}{why}; if it always does here, check it on a screen with fewer elements, or assert what this one should show instead"
        )));
    }
    // Android tells the program each element is of.
    if let Some(package) = package {
        let mut programs = nodes.iter().filter_map(|node| node["bundleId"].as_str());
        if programs.clone().any(|program| program == package) {
            return None;
        }
        let front = programs.find(|program| *program != ANDROID_SYSTEM);
        return Some(Lacking::Behind(format!(
            "the app isn't in front: {} is",
            front.unwrap_or("something else")
        )));
    }
    // On iOS a stopped app is an error of agent-device's, and what covers the app is read alone.
    let alert = nodes
        .iter()
        .any(|node| node["parentIndex"].is_null() && node["kind"] == "alert");
    let sheet = data["warnings"].as_array().is_some_and(|warnings| {
        let mut warnings = warnings.iter().filter_map(Value::as_str);
        warnings.any(|warning| warning.contains(SYSTEM_SHEET))
    });
    (alert || sheet).then_some(Lacking::Covered)
}

impl Element {
    fn read(node: &Value, position: usize, parent: Option<usize>, whole: Option<Frame>) -> Self {
        let text = |name: &str| node[name].as_str().unwrap_or_default().to_owned();
        let frame = Frame::read(node);
        let kind = match node["kind"].as_str().unwrap_or_default() {
            "scroll-area" => "scroll-view".to_owned(),
            kind => kind.to_owned(),
        };
        let placeholder = text("placeholder");
        let (mut label, mut value) = (text("label"), text("value"));
        // Android gives a field's content as its text too, and that of a text as its value.
        if label == value {
            if is_field(&kind) {
                label.clear();
            } else {
                value.clear();
            }
        }
        // The placeholder of an empty field comes as its content.
        if value == placeholder {
            value.clear();
        }
        let visible = node["visibleToUser"]
            .as_bool()
            .unwrap_or_else(|| whole.is_none_or(|whole| frame.overlaps(whole)));
        // The keyboard's keys and Android's status bar aren't of the app.
        let of_the_app = kind != "key" && node["bundleId"] != ANDROID_SYSTEM;
        Self {
            position,
            parent,
            shown: visible && of_the_app,
            kind,
            reference: text("ref"),
            identifier: text("identifier"),
            label,
            name: text("contentDescription"),
            value,
            placeholder,
            enabled: node["enabled"] != false,
            uncovered: node["hittable"] != false,
            selected: node["selected"] == true,
            frame,
        }
    }

    fn name(&self) -> &str {
        if self.name.is_empty() {
            &self.label
        } else {
            &self.name
        }
    }

    fn role(&self) -> &str {
        if is_field(&self.kind) {
            "textbox"
        } else {
            &self.kind
        }
    }

    /// Whether it's enabled and nothing covers it.
    pub(super) const fn is_ready(&self) -> bool {
        self.enabled && self.uncovered
    }

    /// What it shows: a field's content, or its text.
    pub(super) fn text(&self) -> &str {
        if is_field(&self.kind) || self.label.is_empty() {
            &self.value
        } else {
            &self.label
        }
    }

    /// The texts it shows, without those it doesn't have. An empty field shows its empty content.
    fn shown_texts(&self) -> impl Iterator<Item = &str> {
        let label = Some(self.label.as_str()).filter(|label| !label.is_empty());
        let value =
            Some(self.value.as_str()).filter(|value| !value.is_empty() || is_field(&self.kind));
        label.into_iter().chain(value)
    }

    /// Whether what is inside is cut at its edges when it moves: it's a list or the whole screen.
    fn clips(&self, vertical: bool) -> bool {
        let lists = ["scroll", "list", "recycler", "collection", "table", "grid"];
        self.parent.is_none()
            || lists.iter().any(|list| self.kind.contains(list))
                && !(vertical && self.kind.contains("horizontal"))
    }

    /// Whether it's the same element in the same place, so it isn't moving.
    pub(super) fn stayed(&self, before: &Self) -> bool {
        self.identifier == before.identifier
            && self.label == before.label
            && self.frame == before.frame
    }
}

/// From the element at `parent` out to the whole screen.
fn ancestors(elements: &[Element], parent: Option<usize>) -> impl Iterator<Item = &Element> {
    std::iter::successors(parent.map(|parent| &elements[parent]), |element| {
        element.parent.map(|parent| &elements[parent])
    })
}

fn is_field(kind: &str) -> bool {
    matches!(
        kind,
        "text-field" | "secure-text-field" | "search-field" | "text-view"
    )
}

impl Frame {
    fn read(node: &Value) -> Self {
        let side = |name: &str| node["rect"][name].as_f64().unwrap_or_default();
        Self {
            x: side("x"),
            y: side("y"),
            width: side("width"),
            height: side("height"),
        }
    }

    fn overlaps(self, other: Self) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }
}

/// The elements with `text`; when some have only that text, those, and that they do.
fn showing<'a>(elements: &[&'a Element], text: &str) -> (Vec<&'a Element>, bool) {
    let text = text.to_lowercase();
    let found: Vec<_> = elements
        .iter()
        .filter(|element| element.label.to_lowercase().contains(&text))
        .copied()
        .collect();
    let exact: Vec<_> = found
        .iter()
        .filter(|element| element.label.to_lowercase() == text)
        .copied()
        .collect();
    if exact.is_empty() {
        (found, false)
    } else {
        (exact, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(index: u64, parent: Option<u64>, kind: &str, id: &str, label: &str, y: f64) -> Value {
        json!({
            "index": index, "parentIndex": parent, "kind": kind, "ref": format!("e{}", index + 1),
            "identifier": id, "label": label, "enabled": true, "hittable": true,
            "rect": {"x": 0.0, "y": y, "width": 100.0, "height": 20.0},
        })
    }

    fn screen(nodes: &[Value]) -> Screen {
        let mut all = vec![json!({
            "index": 0, "kind": "application", "ref": "e1", "label": "App",
            "rect": {"x": 0.0, "y": 0.0, "width": 400.0, "height": 800.0},
        })];
        all.extend_from_slice(nodes);
        Screen::read(&json!({"nodes": all, "refsGeneration": 7}), None).unwrap()
    }

    fn found(screen: &Screen, by: By) -> Result<String, String> {
        screen
            .find(&[Step::Find(by)])
            .map(|element| screen.reference(element))
    }

    fn labels<'a>(screen: &'a Screen, steps: &[Step]) -> Vec<&'a str> {
        let found = screen.find_all(steps).unwrap().into_iter();
        found.map(|element| element.label.as_str()).collect()
    }

    #[test]
    fn elements_are_named_by_test_id_or_text() {
        assert!(matches!(By::parse("#save"), Ok(By::TestId(id)) if id.is("save")));
        assert!(matches!(By::parse("text=Save"), Ok(By::SomeText(text)) if text == "Save"));
        for selector in ["button.save", "#", "text=", ""] {
            assert!(By::parse(selector).is_err(), "{selector}");
        }
    }

    #[test]
    fn a_container_that_repeats_its_text_isnt_another_match() {
        let screen = screen(&[
            node(1, Some(0), "other", "", "Save invoice", 0.0),
            node(2, Some(1), "other", "", "", 0.0),
            node(3, Some(2), "text", "", "Save invoice", 0.0),
        ]);
        let button = By::Button("save".into());
        assert_eq!(found(&screen, button).as_deref(), Ok("@e4~s7"));
    }

    #[test]
    fn the_only_card_of_a_list_has_the_text_of_the_list() {
        let mut card = node(3, Some(2), "other", "card", "", 0.0);
        card["inheritsLabel"] = true.into();
        let screen = screen(&[
            node(1, Some(0), "other", "", "Tea, 1.20 €, Due tomorrow", 0.0),
            node(2, Some(1), "scroll-view", "", "", 0.0),
            card,
        ]);
        let text = "Tea, 1.20 €, Due tomorrow";
        let steps = [
            Step::Find(By::TestId("card".into())),
            Step::WithText(text.into()),
        ];
        assert_eq!(labels(&screen, &steps), [text]);
        // A press goes to the card and not to the middle of the list.
        assert_eq!(
            found(&screen, By::Text(text.into())).as_deref(),
            Ok("@e4~s7")
        );
    }

    #[test]
    fn a_field_has_the_long_test_id_of_the_view_it_is_in() {
        let mut field = node(2, Some(1), "text-field", "", "", 0.0);
        field["inheritsIdentifier"] = true.into();
        field["value"] = "Tea".into();
        field["enabled"] = false.into();
        let id = "create-invoice-description";
        let screen = screen(&[node(1, Some(0), "other", id, "", 0.0), field]);
        let found = screen.find(&[Step::Find(By::TestId(id.into()))]).unwrap();
        assert_eq!((found.text(), found.enabled), ("Tea", false));
    }

    #[test]
    fn an_element_is_cut_by_the_edge_its_content_comes_in_by() {
        let thin = |parent, id, y, width, height| {
            let mut node = node(9, Some(parent), "other", id, "", y);
            node["rect"]["width"] = json!(width);
            node["rect"]["height"] = json!(height);
            node
        };
        let mut list = node(1, Some(0), "scroll-view", "", "", 100.0);
        list["rect"]["height"] = json!(500.0);
        let screen = screen(&[
            list,
            node(2, Some(1), "other", "card", "", 200.0),
            thin(1, "bottom", 597.0, 90.0, 3.0),
            thin(1, "top", 100.0, 90.0, 3.0),
            thin(1, "middle", 300.0, 90.0, 3.0),
            thin(2, "in-card", 217.0, 90.0, 3.0),
            thin(1, "tall", 400.0, 3.0, 200.0),
            thin(0, "screen", 797.0, 90.0, 3.0),
        ]);
        for (id, down, up) in [
            ("bottom", true, false),
            ("top", false, true),
            ("middle", false, false),
            ("in-card", false, false),
            ("tall", false, false),
            ("screen", true, false),
        ] {
            let element = screen.find(&[Step::Find(By::TestId(id.into()))]).unwrap();
            assert_eq!(screen.is_cut(element, Direction::Down), down, "{id}");
            assert_eq!(screen.is_cut(element, Direction::Up), up, "{id}");
        }
    }

    #[test]
    fn a_button_wins_over_a_text_and_the_exact_text_over_a_longer_one() {
        let screen = screen(&[
            node(1, Some(0), "text", "", "Save", 0.0),
            node(2, Some(0), "button", "", "Save as draft", 40.0),
            node(3, Some(0), "button", "", "Save", 80.0),
        ]);
        let button = By::Button("Save".into());
        assert_eq!(found(&screen, button).as_deref(), Ok("@e4~s7"));
    }

    #[test]
    fn several_matches_and_none_are_errors() {
        let screen = screen(&[
            node(1, Some(0), "button", "row", "Delete", 0.0),
            node(2, Some(0), "button", "row", "Delete", 40.0),
        ]);
        for by in [By::Button("Delete".into()), By::TestId("row".into())] {
            assert_eq!(found(&screen, by), Err("2 elements match".to_owned()));
        }
        assert!(found(&screen, By::Text("Edit".into())).is_err());
    }

    #[test]
    fn text_off_the_screen_and_keyboard_keys_arent_seen() {
        let screen = screen(&[
            node(1, Some(0), "text", "", "Above", -40.0),
            node(2, Some(0), "key", "", "intro", 0.0),
            node(3, Some(0), "text", "", "Inside", 0.0),
        ]);
        assert!(screen.shows(&"Inside".into()));
        assert!(!screen.shows(&"Above".into()));
        assert!(!screen.shows(&"intro".into()));
    }

    #[test]
    fn steps_narrow_what_was_found() {
        let screen = screen(&[
            node(1, Some(0), "scroll-view", "list", "", 0.0),
            node(2, Some(1), "other", "row-1", "Coffee, Paid", 0.0),
            node(3, Some(2), "text", "row-1-name", "Coffee", 0.0),
            node(4, Some(1), "other", "row-2", "Tea, Due", 40.0),
            node(5, Some(4), "text", "row-2-name", "Tea", 40.0),
            node(6, Some(0), "text", "", "Tea", 80.0),
        ]);
        let list = Step::Find(By::Role("scroll-view".into()));
        let rows = || {
            let id = regex::Regex::new(r"^row-\d$").unwrap();
            Step::Find(By::TestId(id.into()))
        };
        assert_eq!(labels(&screen, &[rows()]), ["Coffee, Paid", "Tea, Due"]);
        assert_eq!(
            labels(&screen, &[rows(), Step::WithText("Tea".into())]),
            ["Tea, Due"]
        );
        assert_eq!(
            labels(&screen, &[rows(), Step::Named("Tea, Due".into())]),
            ["Tea, Due"]
        );
        assert_eq!(
            labels(&screen, &[rows(), Step::Containing("tea, d".into())]),
            ["Tea, Due"]
        );
        assert_eq!(labels(&screen, &[rows(), Step::Nth(0)]), ["Coffee, Paid"]);
        assert_eq!(labels(&screen, &[rows(), Step::Last]), ["Tea, Due"]);
        assert!(labels(&screen, &[rows(), Step::Nth(2)]).is_empty());
        let tea = Step::Find(By::Text("Tea".into()));
        assert_eq!(labels(&screen, std::slice::from_ref(&tea)).len(), 2);
        assert_eq!(labels(&screen, &[list, tea]).len(), 1);
    }

    #[test]
    fn one_is_picked_among_several_only_when_none_was_left_out() {
        let read = |root: &str, cut: &Value| {
            let mut data = json!({"nodes": [
                node(0, None, root, "", "", 0.0),
                node(1, Some(0), "button", "row", "Save as draft", 0.0),
                node(2, Some(0), "button", "row", "Send", 20.0),
                node(3, Some(0), "text", "title", "Invoice", 40.0),
            ]});
            data["nodes"][0]["rect"]["height"] = 800.0.into();
            for (name, value) in cut.as_object().unwrap() {
                data[name] = value.clone();
            }
            Screen::read(&data, None).unwrap()
        };
        let rows = || Step::Find(By::TestId("row".into()));
        let picks = [
            (vec![rows(), Step::Last], "Send"),
            (vec![rows(), Step::Nth(0)], "Save as draft"),
            (vec![Step::Find(By::Button("Save".into()))], "Save as draft"),
            (
                vec![Step::Find(By::SomeText("save".into()))],
                "Save as draft",
            ),
            (vec![Step::Find(By::Button("Invoice".into()))], "Invoice"),
        ];
        let certain = [
            (vec![rows(), Step::Nth(9)], None),
            (vec![rows(), Step::WithText("Send".into())], Some("Send")),
            (vec![Step::Find(By::Button("Send".into()))], Some("Send")),
            (vec![Step::Find(By::SomeText("send".into()))], Some("Send")),
            (vec![Step::Find(By::Button("Edit".into()))], None),
        ];
        // An alert of iOS is read alone, but whole.
        for root in ["application", "alert"] {
            let screen = read(root, &json!({}));
            for (steps, label) in &picks {
                assert_eq!(labels(&screen, steps), [*label], "{root}: {steps:?}");
            }
        }
        for cut in [
            json!({"truncated": true}),
            json!({"snapshotQuality": {"state": "sparse"}}),
        ] {
            let screen = read("application", &cut);
            for (steps, _) in &picks {
                let error = screen.find_all(steps).unwrap_err();
                assert!(error.contains("the whole screen"), "{steps:?}: {error}");
            }
            for (steps, label) in &certain {
                assert_eq!(labels(&screen, steps), Vec::from_iter(*label), "{steps:?}");
            }
        }
    }

    #[test]
    fn a_text_that_isnt_there_isnt_an_empty_one() {
        let mut filled = node(1, Some(0), "text-field", "field", "Rome", 0.0);
        filled["value"] = "Rome".into();
        let mut empty = node(2, Some(0), "text-field", "field", "Name", 20.0);
        empty["placeholder"] = "Name".into();
        empty["value"] = "Name".into();
        let text = node(3, Some(0), "text", "field", "Paid", 40.0);
        let screen = screen(&[filled, empty, text]);
        let nothing = regex::Regex::new("^$").unwrap();
        for step in [
            Step::WithText("".into()),
            Step::WithText(nothing.clone().into()),
            Step::Containing(nothing.into()),
        ] {
            let steps = [Step::Find(By::TestId("field".into())), step];
            let found = screen.find_all(&steps).unwrap();
            let positions: Vec<_> = found.iter().map(|element| element.position).collect();
            assert_eq!(positions, [2], "{steps:?}");
        }
    }

    #[test]
    fn an_android_screen_reads_as_one_of_ios() {
        let android = |mut node: Value, value: &str, visible: bool| {
            node["value"] = value.into();
            node["visibleToUser"] = visible.into();
            node
        };
        // The clock comes first, so it isn't the whole screen.
        let mut clock = android(node(0, None, "text", "", "9:41", 0.0), "9:41", true);
        clock["bundleId"] = "com.android.systemui".into();
        let mut empty = android(
            node(1, None, "text-field", "name", "Name", 40.0),
            "Name",
            true,
        );
        empty["placeholder"] = "Name".into();
        empty["contentDescription"] = "Your name".into();
        let filled = android(
            node(2, None, "text-field", "city", "Rome", 80.0),
            "Rome",
            true,
        );
        let below = android(node(3, None, "text", "", "Below", 900.0), "Below", false);
        let list = android(node(4, None, "scroll-area", "", "", 90.0), "", true);
        let nodes = [clock, empty, filled, below, list];
        let screen = Screen::read(&json!({"nodes": nodes}), Some("com.shop")).unwrap();

        assert!(!screen.shows(&"9:41".into()) && !screen.shows(&"Below".into()));
        let read = |by: By| {
            let found = screen.find(&[Step::Find(by)]);
            found.map(|element| element.text().to_owned())
        };
        assert_eq!(read(By::Label("Your name".into())).as_deref(), Ok(""));
        assert_eq!(read(By::Value("Rome".into())).as_deref(), Ok("Rome"));
        assert!(read(By::Text("Rome".into())).is_err());
        assert!(read(By::Role("scroll-view".into())).is_ok());
    }

    #[test]
    fn an_empty_field_doesnt_have_its_placeholder_as_content() {
        let field = |value: &str| {
            let mut field = node(1, Some(0), "text-field", "name", "Name", 0.0);
            field["placeholder"] = "Your name".into();
            field["value"] = value.into();
            screen(&[field])
        };
        let name = [Step::Find(By::Role("textbox".into()))];
        assert_eq!(field("Your name").find(&name).unwrap().text(), "");
        assert_eq!(field("Ana").find(&name).unwrap().text(), "Ana");
    }

    #[test]
    fn only_the_apps_whole_screen_proves_that_something_isnt_there() {
        let whole = |data: Value, package: Option<&str>| {
            Screen::read(&data, package).is_ok_and(|screen| screen.whole().is_ok())
        };
        let root = |kind: &str| json!([node(0, None, kind, "", "", 0.0)]);
        // The root of an app made with SwiftUI is of kind `other` in a fast reading.
        for kind in ["application", "other"] {
            assert!(whole(
                json!({"nodes": root(kind), "warnings": ["slow"]}),
                None
            ));
        }
        let sheet = "This snapshot shows Safari presented over the app, not app content.";
        for data in [
            json!({"nodes": []}),
            json!({"nodes": root("alert")}),
            json!({"nodes": root("other"), "truncated": true}),
            json!({"nodes": root("other"), "snapshotQuality": {"state": "sparse"}}),
            json!({"nodes": root("other"), "warnings": [sheet]}),
        ] {
            assert!(!whole(data.clone(), None), "{data}");
        }
        let covered = |data: Value| Screen::read(&data, None).unwrap().is_covered();
        assert!(covered(json!({"nodes": root("alert")})));
        assert!(covered(
            json!({"nodes": root("other"), "warnings": [sheet]})
        ));
        assert!(!covered(json!({"nodes": []})));
        assert!(!covered(json!({"nodes": root("application")})));

        let android = |programs: &[&str]| {
            let nodes = programs.iter().map(|program| {
                let mut node = node(0, None, "text", "", "", 0.0);
                node["bundleId"] = (*program).into();
                node
            });
            json!({"nodes": nodes.collect::<Vec<_>>()})
        };
        let shop = Some("com.shop");
        assert!(whole(android(&[ANDROID_SYSTEM, "com.shop"]), shop));
        assert!(!whole(android(&[ANDROID_SYSTEM]), shop));
        let cut = json!({"nodes": root("other"), "truncated": true,
            "snapshotQuality": {"reason": "too deep"}});
        let cut = Screen::read(&cut, None).unwrap().whole().unwrap_err();
        assert!(cut.contains("(too deep)") && cut.contains("fewer elements"));
        let launcher = Screen::read(&android(&[ANDROID_SYSTEM, "com.launcher"]), shop).unwrap();
        assert!(launcher.whole().unwrap_err().contains("com.launcher"));
        assert!(!launcher.has_app);
    }
}
