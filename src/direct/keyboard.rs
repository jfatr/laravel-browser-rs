use serde_json::{Value, json};

use super::Error;

/// The keys with a name: name, `code`, Windows key code and the text they type.
const NAMED: &[(&str, &str, u32, &str)] = &[
    ("Enter", "Enter", 13, "\r"),
    ("Tab", "Tab", 9, ""),
    ("Backspace", "Backspace", 8, ""),
    ("Delete", "Delete", 46, ""),
    ("Escape", "Escape", 27, ""),
    ("Space", "Space", 32, " "),
    ("ArrowLeft", "ArrowLeft", 37, ""),
    ("ArrowUp", "ArrowUp", 38, ""),
    ("ArrowRight", "ArrowRight", 39, ""),
    ("ArrowDown", "ArrowDown", 40, ""),
    ("Home", "Home", 36, ""),
    ("End", "End", 35, ""),
    ("PageUp", "PageUp", 33, ""),
    ("PageDown", "PageDown", 34, ""),
    ("Shift", "ShiftLeft", 16, ""),
    ("Control", "ControlLeft", 17, ""),
    ("Alt", "AltLeft", 18, ""),
    ("Meta", "MetaLeft", 91, ""),
];

/// The keys of a US keyboard that aren't letters or digits: with and without Shift.
const SIGNS: &[(char, char, &str, u32)] = &[
    ('-', '_', "Minus", 189),
    ('=', '+', "Equal", 187),
    ('[', '{', "BracketLeft", 219),
    (']', '}', "BracketRight", 221),
    ('\\', '|', "Backslash", 220),
    (';', ':', "Semicolon", 186),
    ('\'', '"', "Quote", 222),
    ('`', '~', "Backquote", 192),
    (',', '<', "Comma", 188),
    ('.', '>', "Period", 190),
    ('/', '?', "Slash", 191),
];

struct Key {
    name: String,
    code: String,
    number: u32,
    text: String,
}

fn key(name: &str) -> Option<Key> {
    if let Some((name, code, number, text)) = NAMED.iter().find(|(known, ..)| *known == name) {
        let name = if *name == "Space" { " " } else { name };
        return Some(Key {
            name: name.into(),
            code: (*code).into(),
            number: *number,
            text: (*text).into(),
        });
    }
    let mut letters = name.chars();
    let (Some(letter), None) = (letters.next(), letters.next()) else {
        return None;
    };
    let (code, number) = match letter {
        ' ' => ("Space".to_owned(), 32),
        'a'..='z' | 'A'..='Z' => {
            let upper = letter.to_ascii_uppercase();
            (format!("Key{upper}"), u32::from(upper))
        }
        '0'..='9' => (format!("Digit{letter}"), u32::from(letter)),
        _ => {
            if let Some(at) = ")!@#$%^&*(".find(letter) {
                (format!("Digit{at}"), 48 + u32::try_from(at).ok()?)
            } else {
                let (.., code, number) = SIGNS
                    .iter()
                    .find(|(plain, shifted, ..)| [*plain, *shifted].contains(&letter))?;
                ((*code).to_owned(), *number)
            }
        }
    };
    Some(Key {
        name: name.into(),
        code,
        number,
        text: name.into(),
    })
}

pub(super) const fn modifier(name: &str) -> u8 {
    match name.as_bytes() {
        b"Alt" => 1,
        b"Control" => 2,
        b"Meta" => 4,
        b"Shift" => 8,
        _ => 0,
    }
}

fn event(kind: &str, key: &Key, modifiers: u8) -> Value {
    let mut event = json!({
        "type": kind,
        "key": key.name,
        "code": key.code,
        "windowsVirtualKeyCode": key.number,
        "modifiers": modifiers,
    });
    // A letter pressed with Control or Meta is a shortcut and types nothing.
    if kind == "keyDown" {
        if key.text.is_empty() || modifiers & !8 != 0 {
            event["type"] = "rawKeyDown".into();
        } else {
            event["text"] = key.text.as_str().into();
        }
        // Chrome's shortcuts for editing are commands of the browser, which a page's keys don't reach.
        if modifiers == 2 && key.code == "KeyA" {
            event["commands"] = json!(["selectAll"]);
        }
    }
    event
}

/// The names of keys written together, as Playwright reads them: a `+` where a name would begin is the key
/// itself, and what ends in a `+` between names ends in an empty one, which is no key.
fn names(keys: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut start = 0;
    for (at, _) in keys.match_indices('+') {
        if at > start {
            names.push(&keys[start..at]);
            start = at + 1;
        }
    }
    names.push(&keys[start..]);
    names
}

/// The events of pressing keys together, such as `Enter` or `Control+A`.
pub(super) fn press(keys: &str) -> Result<Vec<Value>, Error> {
    let keys = names(keys)
        .into_iter()
        .map(|name| key(name).ok_or_else(|| Error::Element(format!("Unknown key: \"{name}\""))))
        .collect::<Result<Vec<_>, _>>()?;
    let mut held = 0;
    let mut events = Vec::with_capacity(keys.len() * 2);
    for key in &keys {
        held |= modifier(&key.name);
        events.push(event("keyDown", key, held));
    }
    for key in keys.iter().rev() {
        held &= !modifier(&key.name);
        events.push(event("keyUp", key, held));
    }
    Ok(events)
}

/// The events of holding keys down, and those of releasing them.
pub(super) fn hold(keys: &[&str]) -> Result<(Vec<Value>, Vec<Value>), Error> {
    if keys.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let mut down = press(&keys.join("+"))?;
    let up = down.split_off(keys.len());
    Ok((down, up))
}

/// The commands of typing `text` letter by letter. What no key types is inserted.
pub(super) fn type_text(text: &str) -> Vec<(&'static str, Value)> {
    text.chars()
        .flat_map(|letter| {
            let name = if letter == '\n' {
                "Enter".to_owned()
            } else {
                letter.to_string()
            };
            key(&name).map_or_else(
                || vec![("Input.insertText", json!({ "text": letter }))],
                |key| {
                    ["keyDown", "keyUp"]
                        .map(|kind| ("Input.dispatchKeyEvent", event(kind, &key, 0)))
                        .to_vec()
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_pressed_together_are_released_in_reverse() {
        let events = press("Control+Shift+A").unwrap();
        let seen: Vec<_> = events
            .iter()
            .map(|event| (event["key"].as_str().unwrap(), event["modifiers"].as_u64()))
            .collect();
        assert_eq!(
            seen,
            [
                ("Control", Some(2)),
                ("Shift", Some(10)),
                ("A", Some(10)),
                ("A", Some(10)),
                ("Shift", Some(2)),
                ("Control", Some(0)),
            ]
        );
        assert!(events.iter().all(|event| event["text"].is_null()));
    }

    #[test]
    fn a_plus_is_a_key_too() {
        assert_eq!(press("+").unwrap()[0]["code"], "Equal");
        assert_eq!(press("Control++").unwrap()[1]["key"], "+");
        for nothing in ["Nothing", "Control+", "++", ""] {
            assert!(press(nothing).is_err(), "{nothing}");
        }
    }

    #[test]
    fn letters_without_a_key_are_inserted() {
        let commands = type_text("a\u{e9}\n");
        let methods: Vec<_> = commands.iter().map(|(method, _)| *method).collect();
        let key = "Input.dispatchKeyEvent";
        assert_eq!(methods, [key, key, "Input.insertText", key, key]);
        assert_eq!(commands[3].1["text"], "\r");
    }
}
