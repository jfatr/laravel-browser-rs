//! The dialogs that a page opens: `alert`, `confirm`, `prompt` and the one before it is left. One that no step
//! expects is dismissed at once, or accepted when it asks whether to leave the page, as with Playwright.
use serde_json::{Value, json};

use super::page::late;
use super::tab::Tab;
use super::{Error, Page};

/// A dialog that a page opened.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Dialog {
    /// Its type: `alert`, `confirm`, `prompt` or `beforeunload`.
    pub kind: String,
    /// What it says. Chrome gives none for a `beforeunload`.
    pub message: String,
    /// The text that a `prompt` begins with.
    pub default_value: String,
}

/// How [`Page::answer_dialog`] answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Its main button. A `prompt` gives an empty text then, as with Playwright, and not the one it began with.
    Accept,
    /// Cancel it. A `beforeunload` stays on the page.
    Dismiss,
    /// Write a text in a `prompt` and accept it. Any other dialog is dismissed, and the step fails.
    Text(String),
}

/// The dialogs of a tab, and the answers that wait for one.
#[derive(Debug, Default)]
pub(super) struct Dialogs {
    /// How many answers were given to wait, which numbers them.
    last: u64,
    /// The ones still waiting, in the order of the dialogs that they are for.
    waiting: Vec<(u64, Answer)>,
    opened: Vec<Opened>,
}

#[derive(Debug)]
struct Opened {
    dialog: Dialog,
    /// The number of the answer it got, if a step gave it.
    answer: Option<u64>,
    /// Whether it was accepted, once it closed.
    closed: Option<bool>,
}

impl Dialogs {
    fn expect(&mut self, answer: Answer) -> u64 {
        self.last += 1;
        self.waiting.push((self.last, answer));
        self.last
    }

    /// Keep the dialog that opened, and give what tells Chrome to close it.
    pub(super) fn open(&mut self, params: &Value) -> Value {
        let text = |name: &str| params[name].as_str().unwrap_or_default().to_owned();
        let dialog = Dialog {
            kind: text("type"),
            message: text("message"),
            default_value: text("defaultPrompt"),
        };
        let answer = (!self.waiting.is_empty()).then(|| self.waiting.remove(0));
        let command = match &answer {
            Some((_, Answer::Accept)) => json!({ "accept": true }),
            Some((_, Answer::Text(text))) if dialog.kind == "prompt" => {
                json!({ "accept": true, "promptText": text })
            }
            Some(_) => json!({ "accept": false }),
            None => json!({ "accept": dialog.kind == "beforeunload" }),
        };
        self.opened.push(Opened {
            dialog,
            answer: answer.map(|(number, _)| number),
            closed: None,
        });
        command
    }

    /// One closed. A tab has one open at a time.
    pub(super) fn close(&mut self, params: &Value) {
        if let Some(last) = self.opened.last_mut() {
            last.closed = Some(params["result"] == true);
        }
    }

    /// The dialog that got an answer, and whether it was accepted, once it closed.
    fn answered(&self, number: u64) -> Option<(Dialog, bool)> {
        let is_it = |one: &&Opened| one.answer == Some(number);
        let one = self.opened.iter().find(is_it)?;
        Some((one.dialog.clone(), one.closed?))
    }
}

/// An answer that waits. A step that ends without its dialog takes it away, or the next dialog would get it.
struct Waiting<'a> {
    tab: &'a Tab,
    number: u64,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut state = self.tab.state();
        (state.dialogs.waiting).retain(|(number, _)| *number != self.number);
    }
}

impl Page {
    /// Run `step`, such as a click, answer the first dialog that the page opens from then on, and give it, to
    /// read its message. It fails when none opens. Later ones are dismissed, but a `step` can be another
    /// `answer_dialog`, which answers the second one:
    ///
    /// ```no_run
    /// # async fn example(page: &laravel_browser::direct::Page) -> Result<(), laravel_browser::direct::Error> {
    /// use laravel_browser::direct::Answer;
    ///
    /// let dialog = page.answer_dialog(Answer::Accept, page.click("#delete")).await?;
    /// assert_eq!(dialog.message, "Delete the report?");
    /// # Ok(())
    /// # }
    /// ```
    pub async fn answer_dialog<T>(
        &self,
        answer: Answer,
        step: impl Future<Output = Result<T, Error>>,
    ) -> Result<Dialog, Error> {
        let is_accepted = answer != Answer::Dismiss;
        let is_text = matches!(answer, Answer::Text(_));
        let number = self.tab.state().dialogs.expect(answer);
        let waiting = Waiting {
            tab: &self.tab,
            number,
        };
        step.await?;
        let limit = self.timeout();
        let answered = (self.tab).wait(|state| state.dialogs.answered(waiting.number));
        let (dialog, was_accepted) = tokio::time::timeout(limit, answered)
            .await
            .map_err(|_| late("waiting for a dialog", limit))??;
        if is_text && dialog.kind != "prompt" {
            return Err(Error::Element(format!(
                "no text can be written in the {} {:?}: only a prompt takes one",
                dialog.kind, dialog.message
            )));
        }
        if was_accepted != is_accepted {
            return Err(Error::Element(format!(
                "the {} {:?} closed before it got its answer",
                dialog.kind, dialog.message
            )));
        }
        Ok(dialog)
    }

    /// The dialogs that the page opened since the context did, whoever answered them.
    pub fn dialogs(&self) -> Vec<Dialog> {
        let state = self.tab.state();
        let opened = state.dialogs.opened.iter();
        opened.map(|one| one.dialog.clone()).collect()
    }
}
