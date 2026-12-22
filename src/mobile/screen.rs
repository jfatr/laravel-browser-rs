use serde_json::Value;

/// What the app shows, read from the accessibility tree.
#[derive(Debug)]
pub(super) struct Screen {
    elements: Vec<Element>,
    /// The number that ties an element's reference to this reading of the screen.
    generation: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Element {
    index: u64,
    parent: Option<u64>,
    kind: String,
    reference: String,
    identifier: String,
    label: String,
    value: String,
    ready: bool,
    /// Left, top, width and height.
    frame: [f64; 4],
}

/// Which element an action is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Target {
    /// The element with this `testID`.
    Id(String),
    /// The element that shows this text.
    Text(String),
    /// The button or link with this text.
    Button(String),
}

impl Target {
    /// `#login-button` for a `testID`, or `text=Log in`.
    pub(super) fn parse(selector: &str) -> Result<Self, String> {
        if let Some(id) = selector.strip_prefix('#')
            && !id.is_empty()
        {
            return Ok(Self::Id(id.to_owned()));
        }
        if let Some(text) = selector.strip_prefix("text=")
            && !text.is_empty()
        {
            return Ok(Self::Text(text.to_owned()));
        }
        Err("in an app, name an element by its testID (`#login-button`) or by its text (`text=Log in`)".to_owned())
    }
}

impl Screen {
    /// Reads the `data` of an `agent-device snapshot --json`.
    pub(super) fn read(data: &Value) -> Result<Self, String> {
        let nodes = data["nodes"]
            .as_array()
            .ok_or("agent-device answered without the screen's elements")?;
        let whole = nodes.first().map(frame);
        let elements = nodes
            .iter()
            .map(Element::read)
            // The keyboard's keys aren't text of the app.
            .filter(|element| element.kind != "key")
            .filter(|element| whole.is_none_or(|whole| overlap(element.frame, whole)))
            .collect();
        Ok(Self {
            elements,
            generation: data["refsGeneration"].as_u64(),
        })
    }

    /// The only element `target` names.
    pub(super) fn find(&self, target: &Target) -> Result<&Element, String> {
        let found: Vec<&Element> = match target {
            Target::Id(id) => self
                .elements
                .iter()
                .filter(|element| element.identifier == *id)
                .collect(),
            Target::Text(text) => showing(self.elements.iter(), text),
            Target::Button(text) => {
                let buttons = self
                    .elements
                    .iter()
                    .filter(|element| matches!(element.kind.as_str(), "button" | "link"));
                let named = showing(buttons, text);
                // In React Native, something that takes a press has no role unless it's given one.
                if named.is_empty() {
                    showing(self.elements.iter(), text)
                } else {
                    named
                }
            }
        };
        match *self.innermost(&found) {
            [] => Err("nothing on the screen matches".to_owned()),
            [element] => Ok(element),
            ref several => Err(format!("{} elements match", several.len())),
        }
    }

    /// `found` without the elements that contain another of them: a container repeats the text
    /// of what's inside.
    fn innermost<'a>(&self, found: &[&'a Element]) -> Vec<&'a Element> {
        found
            .iter()
            .filter(|outer| !found.iter().any(|inner| self.contains(outer, inner)))
            .copied()
            .collect()
    }

    fn contains(&self, outer: &Element, inner: &Element) -> bool {
        let mut parent = inner.parent;
        while let Some(index) = parent {
            if index == outer.index {
                return true;
            }
            parent = self
                .elements
                .iter()
                .find(|element| element.index == index)
                .and_then(|element| element.parent);
        }
        false
    }

    pub(super) fn shows(&self, text: &str) -> bool {
        self.elements
            .iter()
            .any(|element| element.label.contains(text) || element.value.contains(text))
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
        for element in &self.elements {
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

impl Element {
    fn read(node: &Value) -> Self {
        let text = |name: &str| node[name].as_str().unwrap_or_default().to_owned();
        Self {
            index: node["index"].as_u64().unwrap_or(u64::MAX),
            parent: node["parentIndex"].as_u64(),
            kind: text("kind"),
            reference: text("ref"),
            identifier: text("identifier"),
            label: text("label"),
            value: text("value"),
            ready: node["enabled"] != false && node["hittable"] != false,
            frame: frame(node),
        }
    }

    /// Whether it's enabled and nothing covers it.
    pub(super) const fn is_ready(&self) -> bool {
        self.ready
    }

    /// What it shows: a field's content, or its text.
    pub(super) fn text(&self) -> &str {
        if self.value.is_empty() {
            &self.label
        } else {
            &self.value
        }
    }

    /// Whether it's the same element in the same place, so it isn't moving.
    pub(super) fn stayed(&self, before: &Self) -> bool {
        self.identifier == before.identifier
            && self.label == before.label
            && self.frame == before.frame
    }
}

/// The elements with `text`; when some have only that text, those.
fn showing<'a>(elements: impl Iterator<Item = &'a Element>, text: &str) -> Vec<&'a Element> {
    let text = text.to_lowercase();
    let found: Vec<_> = elements
        .filter(|element| element.label.to_lowercase().contains(&text))
        .collect();
    let exact: Vec<_> = found
        .iter()
        .filter(|element| element.label.to_lowercase() == text)
        .copied()
        .collect();
    if exact.is_empty() { found } else { exact }
}

fn frame(node: &Value) -> [f64; 4] {
    ["x", "y", "width", "height"].map(|side| node["rect"][side].as_f64().unwrap_or_default())
}

fn overlap(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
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
        Screen::read(&json!({"nodes": all, "refsGeneration": 7})).unwrap()
    }

    fn found(screen: &Screen, target: &Target) -> Result<String, String> {
        screen.find(target).map(|element| screen.reference(element))
    }

    #[test]
    fn elements_are_named_by_test_id_or_text() {
        assert_eq!(Target::parse("#save"), Ok(Target::Id("save".into())));
        assert_eq!(Target::parse("text=Save"), Ok(Target::Text("Save".into())));
        for selector in ["button.save", "#", "text=", ""] {
            assert!(Target::parse(selector).is_err(), "{selector}");
        }
    }

    #[test]
    fn a_container_that_repeats_its_text_isnt_another_match() {
        let screen = screen(&[
            node(1, Some(0), "other", "", "Save invoice", 0.0),
            node(2, Some(1), "other", "", "", 0.0),
            node(3, Some(2), "text", "", "Save invoice", 0.0),
        ]);
        let button = Target::Button("save".into());
        assert_eq!(found(&screen, &button).as_deref(), Ok("@e4~s7"));
    }

    #[test]
    fn a_button_wins_over_a_text_and_the_exact_text_over_a_longer_one() {
        let screen = screen(&[
            node(1, Some(0), "text", "", "Save", 0.0),
            node(2, Some(0), "button", "", "Save as draft", 40.0),
            node(3, Some(0), "button", "", "Save", 80.0),
        ]);
        let button = Target::Button("Save".into());
        assert_eq!(found(&screen, &button).as_deref(), Ok("@e4~s7"));
    }

    #[test]
    fn several_matches_and_none_are_errors() {
        let screen = screen(&[
            node(1, Some(0), "button", "row", "Delete", 0.0),
            node(2, Some(0), "button", "row", "Delete", 40.0),
        ]);
        for target in [Target::Button("Delete".into()), Target::Id("row".into())] {
            assert_eq!(found(&screen, &target), Err("2 elements match".to_owned()));
        }
        assert!(found(&screen, &Target::Text("Edit".into())).is_err());
    }

    #[test]
    fn text_off_the_screen_and_keyboard_keys_arent_seen() {
        let screen = screen(&[
            node(1, Some(0), "text", "", "Above", -40.0),
            node(2, Some(0), "key", "", "intro", 0.0),
            node(3, Some(0), "text", "", "Inside", 0.0),
        ]);
        assert!(screen.shows("Inside"));
        assert!(!screen.shows("Above"));
        assert!(!screen.shows("intro"));
    }
}
