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

/// The keys that have no letter: name and `code`, and Windows key code.
const OTHERS: &[(&str, u32)] = &[
    ("F1", 112),
    ("F2", 113),
    ("F3", 114),
    ("F4", 115),
    ("F5", 116),
    ("F6", 117),
    ("F7", 118),
    ("F8", 119),
    ("F9", 120),
    ("F10", 121),
    ("F11", 122),
    ("F12", 123),
    ("CapsLock", 20),
    ("AltGraph", 225),
    ("ContextMenu", 93),
    ("PrintScreen", 44),
    ("ScrollLock", 145),
    ("Pause", 19),
    ("Insert", 45),
    ("NumLock", 144),
    ("AudioVolumeMute", 173),
    ("AudioVolumeDown", 174),
    ("AudioVolumeUp", 175),
    ("MediaTrackNext", 176),
    ("MediaTrackPrevious", 177),
    ("MediaPlayPause", 179),
];

/// The keys on one side of the keyboard: `code`, name, Windows key code, the text they type and the side.
const SIDES: &[(&str, &str, u32, &str, u8)] = &[
    ("ShiftLeft", "Shift", 16, "", 1),
    ("ShiftRight", "Shift", 16, "", 2),
    ("ControlLeft", "Control", 17, "", 1),
    ("ControlRight", "Control", 17, "", 2),
    ("AltLeft", "Alt", 18, "", 1),
    ("AltRight", "Alt", 18, "", 2),
    ("MetaLeft", "Meta", 91, "", 1),
    ("MetaRight", "Meta", 92, "", 2),
    ("NumpadDivide", "/", 111, "/", 3),
    ("NumpadMultiply", "*", 106, "*", 3),
    ("NumpadSubtract", "-", 109, "-", 3),
    ("NumpadAdd", "+", 107, "+", 3),
    ("NumpadEnter", "Enter", 13, "\r", 3),
];

/// The keys of the number pad that Shift changes: `code`, name, Windows key code, and both with Shift.
const PAD: &[(&str, &str, u32, &str, u32)] = &[
    ("Numpad0", "Insert", 45, "0", 96),
    ("Numpad1", "End", 35, "1", 97),
    ("Numpad2", "ArrowDown", 40, "2", 98),
    ("Numpad3", "PageDown", 34, "3", 99),
    ("Numpad4", "ArrowLeft", 37, "4", 100),
    ("Numpad5", "Clear", 12, "5", 101),
    ("Numpad6", "ArrowRight", 39, "6", 102),
    ("Numpad7", "Home", 36, "7", 103),
    ("Numpad8", "ArrowUp", 38, "8", 104),
    ("Numpad9", "PageUp", 33, "9", 105),
    ("NumpadDecimal", "Delete", 46, ".", 110),
];

struct Key {
    name: String,
    code: String,
    number: u32,
    text: String,
    location: u8,
}

impl Key {
    fn new(name: &str, code: &str, number: u32, text: &str, location: u8) -> Self {
        Self {
            name: name.into(),
            code: code.into(),
            number,
            text: text.into(),
            location,
        }
    }
}

/// The key that a name, a letter or a `code` such as `KeyA` stands for. Shift changes only the last kind, as
/// in Playwright.
fn key(name: &str, shift: bool) -> Option<Key> {
    let name = if name == "ControlOrMeta" {
        if cfg!(target_os = "macos") {
            "Meta"
        } else {
            "Control"
        }
    } else {
        name
    };
    if let Some((name, code, number, text)) = NAMED.iter().find(|(known, ..)| *known == name) {
        let name = if *name == "Space" { " " } else { name };
        return Some(Key::new(
            name,
            code,
            *number,
            text,
            u8::from(modifier(name) != 0),
        ));
    }
    if let Some((name, number)) = OTHERS.iter().find(|(known, _)| *known == name) {
        return Some(Key::new(name, name, *number, "", 0));
    }
    if let Some((code, name, number, text, side)) = SIDES.iter().find(|(known, ..)| *known == name)
    {
        return Some(Key::new(name, code, *number, text, *side));
    }
    if let Some((code, plain, number, shifted, other)) =
        PAD.iter().find(|(known, ..)| *known == name)
    {
        return Some(if shift {
            Key::new(shifted, code, *other, shifted, 3)
        } else {
            Key::new(plain, code, *number, "", 3)
        });
    }
    if let Some(letter) = letter_of(name, shift) {
        return key(&letter.to_string(), shift);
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
    Some(Key::new(name, &code, number, name, 0))
}

/// The letter that the key of a `code` types.
fn letter_of(code: &str, shift: bool) -> Option<char> {
    let one = |rest: &str| rest.parse::<char>().ok();
    if let Some(letter) = code.strip_prefix("Key").and_then(one) {
        let letter = Some(letter).filter(char::is_ascii_uppercase)?;
        return Some(if shift {
            letter
        } else {
            letter.to_ascii_lowercase()
        });
    }
    if let Some(digit) = code.strip_prefix("Digit").and_then(one) {
        let at = usize::try_from(digit.to_digit(10)?).ok()?;
        return if shift {
            ")!@#$%^&*(".chars().nth(at)
        } else {
            Some(digit)
        };
    }
    let (plain, shifted, ..) = SIGNS.iter().find(|(.., known, _)| *known == code)?;
    Some(if shift { *shifted } else { *plain })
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

/// The keys that are down now.
#[derive(Debug, Clone, Default)]
pub(super) struct Held {
    pub(super) modifiers: u8,
    codes: Vec<String>,
}

impl Held {
    pub(super) const fn new() -> Self {
        Self {
            modifiers: 0,
            codes: Vec::new(),
        }
    }

    fn find(&self, name: &str) -> Result<Key, Error> {
        key(name, self.modifiers & 8 != 0)
            .ok_or_else(|| Error::Element(format!("Unknown key: \"{name}\"")))
    }

    /// The event of a key that goes down.
    pub(super) fn down(&mut self, name: &str) -> Result<Value, Error> {
        let key = self.find(name)?;
        let repeats = self.codes.contains(&key.code);
        if !repeats {
            self.codes.push(key.code.clone());
        }
        self.modifiers |= modifier(&key.name);
        let mut event = event("keyDown", &key, self.modifiers);
        if repeats {
            event["autoRepeat"] = true.into();
        }
        Ok(event)
    }

    /// The event of a key that goes up.
    pub(super) fn up(&mut self, name: &str) -> Result<Value, Error> {
        let key = self.find(name)?;
        self.codes.retain(|code| *code != key.code);
        self.modifiers &= !modifier(&key.name);
        Ok(event("keyUp", &key, self.modifiers))
    }

    /// The events of pressing keys together, such as `Enter` or `Control+A`.
    pub(super) fn press(&mut self, keys: &str) -> Result<Vec<Value>, Error> {
        let mut names = vec![String::new()];
        for letter in keys.chars() {
            match names.last_mut() {
                Some(name) if letter != '+' || name.is_empty() => name.push(letter),
                _ => names.push(String::new()),
            }
        }
        // Nothing is held when one of them is unknown.
        let mut after = self.clone();
        let mut events = (names.iter())
            .map(|name| after.down(name))
            .collect::<Result<Vec<_>, _>>()?;
        for name in names.iter().rev() {
            events.push(after.up(name)?);
        }
        *self = after;
        Ok(events)
    }
}

fn event(kind: &str, key: &Key, modifiers: u8) -> Value {
    let mut event = json!({
        "type": kind,
        "key": key.name,
        "code": key.code,
        "windowsVirtualKeyCode": key.number,
        "modifiers": modifiers,
        "location": key.location,
        "isKeypad": key.location == 3,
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

/// The events of holding keys down, and those of releasing them, besides the ones that are down already.
pub(super) fn hold(held: &Held, keys: &[&str]) -> Result<(Vec<Value>, Vec<Value>), Error> {
    if keys.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let mut down = held.clone().press(&keys.join("+"))?;
    let up = down.split_off(keys.len());
    Ok((down, up))
}

/// The commands of typing `text` letter by letter. What no key types is inserted.
pub(super) fn type_text(held: &Held, text: &str) -> Vec<(&'static str, Value)> {
    text.chars()
        .flat_map(|letter| {
            let name = if ['\n', '\r'].contains(&letter) {
                "Enter".to_owned()
            } else {
                letter.to_string()
            };
            held.clone().press(&name).map_or_else(
                |_| vec![("Input.insertText", json!({ "text": letter }))],
                |events| {
                    (events.into_iter())
                        .map(|event| ("Input.dispatchKeyEvent", event))
                        .collect()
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
        let press = |keys| Held::default().press(keys);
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
        let press = |keys| Held::default().press(keys);
        assert_eq!(press("+").unwrap()[0]["code"], "Equal");
        assert_eq!(press("Control++").unwrap()[1]["key"], "+");
        for nothing in ["Nothing", "Control+", "++", "", "a+"] {
            assert!(press(nothing).is_err(), "{nothing}");
        }
    }

    #[test]
    fn a_key_that_is_held_changes_the_next_ones() {
        let mut held = Held::default();
        assert_eq!(held.down("Shift").unwrap()["location"], 1);
        assert_eq!(held.down("Shift").unwrap()["autoRepeat"], true);
        // As in Playwright, only the key of a code has another letter with Shift.
        let typed = |held: &mut Held, key| held.press(key).unwrap()[0]["text"].clone();
        assert_eq!(typed(&mut held, "KeyA"), "A");
        assert_eq!(typed(&mut held, "Digit1"), "!");
        assert_eq!(typed(&mut held, "Numpad1"), "1");
        assert_eq!(typed(&mut held, "a"), "a");
        held.up("Shift").unwrap();
        assert_eq!(typed(&mut held, "KeyA"), "a");
        assert_eq!(typed(&mut held, "Minus"), "-");
        assert_eq!(held.modifiers, 0);
    }

    #[test]
    fn letters_without_a_key_are_inserted() {
        let commands = type_text(&Held::default(), "a\u{e9}\n");
        let methods: Vec<_> = commands.iter().map(|(method, _)| *method).collect();
        let key = "Input.dispatchKeyEvent";
        assert_eq!(methods, [key, key, "Input.insertText", key, key]);
        assert_eq!(commands[3].1["text"], "\r");
    }
}
