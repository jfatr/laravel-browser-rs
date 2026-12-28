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

/// What macOS edits with each combination, by the keys' `code`. Its Chrome does it only when told, while on
/// other systems it knows its own shortcuts. This is Playwright's table, `macEditingCommands.ts` (Apache-2.0,
/// Copyright (c) Microsoft Corporation), which a test below compares with the one of its driver.
const MAC_COMMANDS: &[(&str, &[&str])] = &[
    ("Backspace", &["deleteBackward"]),
    ("Enter", &["insertNewline"]),
    ("NumpadEnter", &["insertNewline"]),
    ("Escape", &["cancelOperation"]),
    ("ArrowUp", &["moveUp"]),
    ("ArrowDown", &["moveDown"]),
    ("ArrowLeft", &["moveLeft"]),
    ("ArrowRight", &["moveRight"]),
    ("F5", &["complete"]),
    ("Delete", &["deleteForward"]),
    ("Home", &["scrollToBeginningOfDocument"]),
    ("End", &["scrollToEndOfDocument"]),
    ("PageUp", &["scrollPageUp"]),
    ("PageDown", &["scrollPageDown"]),
    ("Shift+Backspace", &["deleteBackward"]),
    ("Shift+Enter", &["insertNewline"]),
    ("Shift+NumpadEnter", &["insertNewline"]),
    ("Shift+Escape", &["cancelOperation"]),
    ("Shift+ArrowUp", &["moveUpAndModifySelection"]),
    ("Shift+ArrowDown", &["moveDownAndModifySelection"]),
    ("Shift+ArrowLeft", &["moveLeftAndModifySelection"]),
    ("Shift+ArrowRight", &["moveRightAndModifySelection"]),
    ("Shift+F5", &["complete"]),
    ("Shift+Delete", &["deleteForward"]),
    (
        "Shift+Home",
        &["moveToBeginningOfDocumentAndModifySelection"],
    ),
    ("Shift+End", &["moveToEndOfDocumentAndModifySelection"]),
    ("Shift+PageUp", &["pageUpAndModifySelection"]),
    ("Shift+PageDown", &["pageDownAndModifySelection"]),
    ("Shift+Numpad5", &["delete"]),
    ("Control+Tab", &["selectNextKeyView"]),
    ("Control+Enter", &["insertLineBreak"]),
    ("Control+NumpadEnter", &["insertLineBreak"]),
    ("Control+Quote", &["insertSingleQuoteIgnoringSubstitution"]),
    ("Control+KeyA", &["moveToBeginningOfParagraph"]),
    ("Control+KeyB", &["moveBackward"]),
    ("Control+KeyD", &["deleteForward"]),
    ("Control+KeyE", &["moveToEndOfParagraph"]),
    ("Control+KeyF", &["moveForward"]),
    ("Control+KeyH", &["deleteBackward"]),
    ("Control+KeyK", &["deleteToEndOfParagraph"]),
    ("Control+KeyL", &["centerSelectionInVisibleArea"]),
    ("Control+KeyN", &["moveDown"]),
    (
        "Control+KeyO",
        &["insertNewlineIgnoringFieldEditor", "moveBackward"],
    ),
    ("Control+KeyP", &["moveUp"]),
    ("Control+KeyT", &["transpose"]),
    ("Control+KeyV", &["pageDown"]),
    ("Control+KeyY", &["yank"]),
    (
        "Control+Backspace",
        &["deleteBackwardByDecomposingPreviousCharacter"],
    ),
    ("Control+ArrowUp", &["scrollPageUp"]),
    ("Control+ArrowDown", &["scrollPageDown"]),
    ("Control+ArrowLeft", &["moveToLeftEndOfLine"]),
    ("Control+ArrowRight", &["moveToRightEndOfLine"]),
    ("Shift+Control+Enter", &["insertLineBreak"]),
    ("Shift+Control+NumpadEnter", &["insertLineBreak"]),
    ("Shift+Control+Tab", &["selectPreviousKeyView"]),
    (
        "Shift+Control+Quote",
        &["insertDoubleQuoteIgnoringSubstitution"],
    ),
    (
        "Shift+Control+KeyA",
        &["moveToBeginningOfParagraphAndModifySelection"],
    ),
    ("Shift+Control+KeyB", &["moveBackwardAndModifySelection"]),
    (
        "Shift+Control+KeyE",
        &["moveToEndOfParagraphAndModifySelection"],
    ),
    ("Shift+Control+KeyF", &["moveForwardAndModifySelection"]),
    ("Shift+Control+KeyN", &["moveDownAndModifySelection"]),
    ("Shift+Control+KeyP", &["moveUpAndModifySelection"]),
    ("Shift+Control+KeyV", &["pageDownAndModifySelection"]),
    (
        "Shift+Control+Backspace",
        &["deleteBackwardByDecomposingPreviousCharacter"],
    ),
    ("Shift+Control+ArrowUp", &["scrollPageUp"]),
    ("Shift+Control+ArrowDown", &["scrollPageDown"]),
    (
        "Shift+Control+ArrowLeft",
        &["moveToLeftEndOfLineAndModifySelection"],
    ),
    (
        "Shift+Control+ArrowRight",
        &["moveToRightEndOfLineAndModifySelection"],
    ),
    ("Alt+Backspace", &["deleteWordBackward"]),
    ("Alt+Enter", &["insertNewlineIgnoringFieldEditor"]),
    ("Alt+NumpadEnter", &["insertNewlineIgnoringFieldEditor"]),
    ("Alt+Escape", &["complete"]),
    (
        "Alt+ArrowUp",
        &["moveBackward", "moveToBeginningOfParagraph"],
    ),
    ("Alt+ArrowDown", &["moveForward", "moveToEndOfParagraph"]),
    ("Alt+ArrowLeft", &["moveWordLeft"]),
    ("Alt+ArrowRight", &["moveWordRight"]),
    ("Alt+Delete", &["deleteWordForward"]),
    ("Alt+PageUp", &["pageUp"]),
    ("Alt+PageDown", &["pageDown"]),
    ("Shift+Alt+Backspace", &["deleteWordBackward"]),
    ("Shift+Alt+Enter", &["insertNewlineIgnoringFieldEditor"]),
    (
        "Shift+Alt+NumpadEnter",
        &["insertNewlineIgnoringFieldEditor"],
    ),
    ("Shift+Alt+Escape", &["complete"]),
    (
        "Shift+Alt+ArrowUp",
        &["moveParagraphBackwardAndModifySelection"],
    ),
    (
        "Shift+Alt+ArrowDown",
        &["moveParagraphForwardAndModifySelection"],
    ),
    ("Shift+Alt+ArrowLeft", &["moveWordLeftAndModifySelection"]),
    ("Shift+Alt+ArrowRight", &["moveWordRightAndModifySelection"]),
    ("Shift+Alt+Delete", &["deleteWordForward"]),
    ("Shift+Alt+PageUp", &["pageUp"]),
    ("Shift+Alt+PageDown", &["pageDown"]),
    ("Control+Alt+KeyB", &["moveWordBackward"]),
    ("Control+Alt+KeyF", &["moveWordForward"]),
    ("Control+Alt+Backspace", &["deleteWordBackward"]),
    (
        "Shift+Control+Alt+KeyB",
        &["moveWordBackwardAndModifySelection"],
    ),
    (
        "Shift+Control+Alt+KeyF",
        &["moveWordForwardAndModifySelection"],
    ),
    ("Shift+Control+Alt+Backspace", &["deleteWordBackward"]),
    ("Meta+NumpadSubtract", &["cancel"]),
    ("Meta+Backspace", &["deleteToBeginningOfLine"]),
    ("Meta+ArrowUp", &["moveToBeginningOfDocument"]),
    ("Meta+ArrowDown", &["moveToEndOfDocument"]),
    ("Meta+ArrowLeft", &["moveToLeftEndOfLine"]),
    ("Meta+ArrowRight", &["moveToRightEndOfLine"]),
    ("Shift+Meta+NumpadSubtract", &["cancel"]),
    ("Shift+Meta+Backspace", &["deleteToBeginningOfLine"]),
    (
        "Shift+Meta+ArrowUp",
        &["moveToBeginningOfDocumentAndModifySelection"],
    ),
    (
        "Shift+Meta+ArrowDown",
        &["moveToEndOfDocumentAndModifySelection"],
    ),
    (
        "Shift+Meta+ArrowLeft",
        &["moveToLeftEndOfLineAndModifySelection"],
    ),
    (
        "Shift+Meta+ArrowRight",
        &["moveToRightEndOfLineAndModifySelection"],
    ),
    ("Meta+KeyA", &["selectAll"]),
    ("Meta+KeyC", &["copy"]),
    ("Meta+KeyX", &["cut"]),
    ("Meta+KeyV", &["paste"]),
    ("Meta+KeyZ", &["undo"]),
    ("Shift+Meta+KeyZ", &["redo"]),
];

/// The commands of a key on macOS. Those that insert something are left to the key's own text, as Playwright
/// leaves them.
fn mac_commands(code: &str, modifiers: u8) -> Vec<&'static str> {
    let mut shortcut = String::new();
    for name in ["Shift", "Control", "Alt", "Meta"] {
        if modifiers & modifier(name) != 0 {
            shortcut += name;
            shortcut.push('+');
        }
    }
    shortcut += code;
    let known = MAC_COMMANDS.iter().find(|(keys, _)| *keys == shortcut);
    known
        .into_iter()
        .flat_map(|(_, commands)| commands.iter().copied())
        .filter(|command| !command.starts_with("insert"))
        .collect()
}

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
    event_on(cfg!(target_os = "macos"), kind, key, modifiers)
}

fn event_on(is_mac: bool, kind: &str, key: &Key, modifiers: u8) -> Value {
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
        let commands = if is_mac {
            mac_commands(&key.code, modifiers)
        } else {
            Vec::new()
        };
        if !commands.is_empty() {
            event["commands"] = json!(commands);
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

    /// The type and the commands of the last key of a combination, as it goes down.
    fn on_mac(keys: &str) -> (String, Value) {
        let names: Vec<_> = keys.split('+').collect();
        let (last, held) = names.split_last().unwrap();
        let held = held.iter().fold(0, |held, name| held | modifier(name));
        let mut event = event_on(true, "keyDown", &key(last).unwrap(), held);
        (
            event["type"].as_str().unwrap().into(),
            event["commands"].take(),
        )
    }

    #[test]
    fn macos_is_told_what_to_edit() {
        for (keys, kind, commands) in [
            ("a", "keyDown", json!(null)),
            // It goes to the beginning, and selects nothing.
            (
                "Control+a",
                "rawKeyDown",
                json!(["moveToBeginningOfParagraph"]),
            ),
            ("Meta+a", "rawKeyDown", json!(["selectAll"])),
            ("Meta+A", "rawKeyDown", json!(["selectAll"])),
            ("Shift+Meta+z", "rawKeyDown", json!(["redo"])),
            ("Meta+Shift+z", "rawKeyDown", json!(["redo"])),
            ("Backspace", "rawKeyDown", json!(["deleteBackward"])),
            ("Delete", "rawKeyDown", json!(["deleteForward"])),
            (
                "Alt+ArrowUp",
                "rawKeyDown",
                json!(["moveBackward", "moveToBeginningOfParagraph"]),
            ),
            // What would insert is left out, and the rest stays.
            ("Enter", "keyDown", json!(null)),
            ("Control+Enter", "rawKeyDown", json!(null)),
            ("Control+o", "rawKeyDown", json!(["moveBackward"])),
            ("Control+Alt+Meta+a", "rawKeyDown", json!(null)),
        ] {
            assert_eq!(on_mac(keys), (kind.to_owned(), commands), "{keys}");
        }
        let up = event_on(true, "keyUp", &key("a").unwrap(), 4);
        assert!(up["commands"].is_null());
    }

    #[test]
    fn other_systems_know_their_own_shortcuts() {
        for keys in ["a", "Backspace", "ArrowLeft"] {
            for held in 0..16 {
                let event = event_on(false, "keyDown", &key(keys).unwrap(), held);
                assert!(event["commands"].is_null(), "{keys} with {held}");
            }
        }
    }

    /// The table in the sources of the Playwright that this crate runs, row by row.
    #[test]
    fn the_table_of_macos_is_that_of_playwright() {
        let (_, cli) = playwright_rs::server::driver::get_driver_executable().unwrap();
        let bundle = cli.with_file_name("lib").join("coreBundle.js");
        let bundle = std::fs::read_to_string(bundle).unwrap();
        let (_, table) = bundle.split_once("macEditingCommands = {").unwrap();
        let (table, _) = table.split_once("};").unwrap();
        let theirs: Vec<(String, Vec<String>)> = table
            .lines()
            .filter_map(|line| line.trim().trim_end_matches(',').split_once(": "))
            .map(|(keys, commands)| {
                let commands = match serde_json::from_str(commands).unwrap() {
                    Value::Array(commands) => commands,
                    command => vec![command],
                };
                let name = |command: &Value| command.as_str().unwrap().replace(':', "");
                (keys.replace('"', ""), commands.iter().map(name).collect())
            })
            .collect();
        let ours: Vec<(String, Vec<String>)> = MAC_COMMANDS
            .iter()
            .map(|(keys, commands)| {
                let commands = commands.iter().map(|&command| command.to_owned());
                ((*keys).to_owned(), commands.collect())
            })
            .collect();
        assert_eq!(ours, theirs);
    }
}
