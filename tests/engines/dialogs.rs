//! Dialogs that a step answers, in the form of `differences`: `answer accept|#b` clicks `#b` and accepts the
//! dialog that comes, and gives what it says.
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use laravel_browser::direct;
use laravel_browser::playwright_rs::{self as pw, protocol::Page};

use super::differences::Case;

pub const CASES: &[Case] = &[
    (
        "dialog: accept an alert",
        "<button id=b onclick=\"alert('Hi'); log('after')\">A</button>",
        "answer accept|#b",
    ),
    (
        "dialog: accept a confirm",
        "<button id=b onclick=\"log(confirm('Sure?'))\">A</button>",
        "answer accept|#b",
    ),
    (
        "dialog: dismiss a confirm",
        "<button id=b onclick=\"log(confirm('Sure?'))\">A</button>",
        "answer dismiss|#b",
    ),
    (
        "dialog: write in a prompt",
        "<button id=b onclick=\"log(JSON.stringify(prompt('Name?', 'x')))\">A</button>",
        "answer text Ada \"L\" ñ|#b",
    ),
    (
        "dialog: write nothing in a prompt",
        "<button id=b onclick=\"log(JSON.stringify(prompt('Name?', 'x')))\">A</button>",
        "answer text |#b",
    ),
    (
        "dialog: accept a prompt as it is",
        "<button id=b onclick=\"log(JSON.stringify(prompt('Name?', 'x')))\">A</button>",
        "answer accept|#b",
    ),
    (
        "dialog: dismiss a prompt",
        "<button id=b onclick=\"log(JSON.stringify(prompt('Name?')))\">A</button>",
        "answer dismiss|#b",
    ),
    (
        "dialog: a message of several lines",
        "<button id=b onclick=\"alert('One\\nTwo  three <b>')\">A</button>",
        "answer accept|#b",
    ),
    (
        "dialog: one after the other",
        "<button id=b onclick=\"log(confirm('Sure?'))\">A</button>",
        "answer accept|#b\nanswer dismiss|#b\nanswer accept|#b",
    ),
    (
        "dialog: the second of a step is dismissed",
        "<button id=b onclick=\"log(confirm('One?')); log(confirm('Two?'))\">A</button>",
        "answer accept|#b\ndialogs",
    ),
    (
        "dialog: unanswered after an answered one",
        "<button id=b onclick=\"log(confirm('Sure?'))\">A</button>",
        "answer accept|#b\nclick #b\ndialogs",
    ),
    (
        "dialog: later",
        "<button id=b onclick=\"setTimeout(() => log(confirm('Sure?')), 200)\">A</button>",
        "answer accept|#b",
    ),
    (
        "dialog: none comes",
        "<button id=b onclick=\"log('no dialog')\">A</button>",
        "answer accept|#b",
    ),
    (
        "dialog: the step fails",
        "<button id=b disabled onclick=\"confirm('Sure?')\">A</button>",
        "answer accept|#b",
    ),
    (
        "dialog: in a frame",
        "<iframe srcdoc=\"<script>parent.document.getElementById('b').onclick = () => parent.document.getElementById('log').append(confirm('Sure?'))</script>\"></iframe><button id=b>A</button>",
        "answer accept|#b",
    ),
    (
        "dialog: while the page loads",
        "<button id=b onclick=\"location.href='/html?body=%3Cp id=log%3E%3C/p%3E%3Cscript%3Elog.textContent=confirm(1)%3C/script%3E'\">A</button>",
        "answer accept|#b",
    ),
    (
        "dialog: accepted, and the page leaves",
        "<button id=b onclick=\"if (confirm('Leave?')) location.href='/about'\">A</button>",
        "answer accept|#b\npath /about",
    ),
    (
        "dialog: leave a page that asks",
        "<input id=a><a id=b href=/about>B</a><script>addEventListener('beforeunload', event => event.preventDefault())</script>",
        "fill #a|x\nanswer accept|#b\npath /about",
    ),
    (
        "dialog: stay in a page that asks",
        "<input id=a><a id=b href=/about>B</a><script>addEventListener('beforeunload', event => event.preventDefault())</script>",
        "fill #a|x\nanswer dismiss|#b\npath /html\nread-value #a\nclick #a",
    ),
    (
        "dialog: write in a confirm",
        "<button id=b onclick=\"log(confirm('Sure?'))\">A</button>",
        "answer text Ada|#b",
    ),
];

pub const DIFFERENT: &[(&str, &str, &str)] = &[
    // Playwright drops the text and accepts, so the test goes on as if the page had taken it.
    (
        "dialog: write in a confirm",
        "confirm:Sure?: [click:b true]",
        "Element [click:b false]",
    ),
];

fn answer(how: &str) -> direct::Answer {
    match how {
        "accept" => direct::Answer::Accept,
        "dismiss" => direct::Answer::Dismiss,
        _ => direct::Answer::Text(how.strip_prefix("text ").unwrap().to_owned()),
    }
}

/// The answers that wait on Playwright's side, and what every dialog said. Its handlers stay, so there is one
/// for all the steps, which does with a dialog that no step expects what it does without a handler.
#[derive(Clone, Default)]
pub struct Heard(Arc<Mutex<Told>>);

#[derive(Default)]
struct Told {
    is_listening: bool,
    waiting: Vec<direct::Answer>,
    said: Vec<String>,
}

impl Heard {
    async fn listen(&self, page: &Page) -> pw::Result<()> {
        if std::mem::replace(&mut self.0.lock().unwrap().is_listening, true) {
            return Ok(());
        }
        let heard = self.clone();
        page.on_dialog(move |dialog| {
            let answer = {
                let told = &mut *heard.0.lock().unwrap();
                told.said.push(format!(
                    "{}:{}:{}",
                    dialog.type_(),
                    dialog.message(),
                    dialog.default_value()
                ));
                (!told.waiting.is_empty()).then(|| told.waiting.remove(0))
            };
            async move {
                match answer {
                    Some(direct::Answer::Accept) => dialog.accept(None).await,
                    Some(direct::Answer::Text(text)) => dialog.accept(Some(&text)).await,
                    None if dialog.type_() == "beforeunload" => dialog.accept(None).await,
                    _ => dialog.dismiss().await,
                }
            }
        })
        .await
    }

    pub fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().said.clone()
    }

    pub async fn click(&self, page: &Page, step: &str, limit: Duration) -> pw::Result<String> {
        self.listen(page).await?;
        let (how, selector) = step.split_once('|').unwrap();
        let before = {
            let told = &mut *self.0.lock().unwrap();
            told.waiting.push(answer(how));
            told.said.len()
        };
        page.locator(selector).click(None).await?;
        let deadline = Instant::now() + limit;
        loop {
            if let Some(said) = self.0.lock().unwrap().said.get(before) {
                return Ok(said.clone());
            }
            if Instant::now() >= deadline {
                return Err(pw::Error::Timeout("no dialog".into()));
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

pub fn shown(dialog: &direct::Dialog) -> String {
    format!(
        "{}:{}:{}",
        dialog.kind, dialog.message, dialog.default_value
    )
}

pub async fn direct(page: &direct::Page, step: &str) -> Result<String, direct::Error> {
    let (how, selector) = step.split_once('|').unwrap();
    let dialog = page
        .answer_dialog(answer(how), page.click(selector))
        .await?;
    Ok(shown(&dialog))
}
