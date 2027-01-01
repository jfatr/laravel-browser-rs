//! What a test writes in the document of a page: all of it, or a style sheet.
use std::path::PathBuf;

use serde_json::{Value, json};

use super::files;
use super::page::{Place, Ready, is_replaced, late, or_forever};
use super::steps::REPLACED;
use super::{Error, Page};

/// A style sheet for [`Page::add_style_tag`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StyleTag {
    /// Its rules.
    Content(String),
    /// Its URL, which can be relative to the page's.
    Url(String),
    /// A file of the test with its rules.
    Path(PathBuf),
}

impl Page {
    /// Write `html` in the place of the current document, run its scripts and wait for its `load` event, for as
    /// long as a navigation. The page keeps its URL and its origin, and its scripts what they set in `window`.
    pub async fn set_content(&self, html: &str) -> Result<(), Error> {
        let limit = self.navigation_timeout();
        let written = tokio::time::timeout(or_forever(limit), self.write(html));
        written.await.unwrap_or_else(|_| {
            // What this document still loads would hold back the `load` event of the next one.
            drop(self.send("Page.stopLoading", json!({})));
            Err(late("setting the content of the page", limit))
        })
    }

    async fn write(&self, html: &str) -> Result<(), Error> {
        let world = self.world().await?;
        let writing = Writing::new(self);
        let place = Place {
            session: None,
            world,
        };
        // Never again in the next document: this one may have run its scripts.
        let written = self
            .ask_world(&place, "write", &json!({ "html": html }))
            .await;
        let written = written.map_err(|error| {
            if is_replaced(&error) {
                return Error::Script(REPLACED.into());
            }
            error
        })?;
        if let Some(message) = written["result"]["value"]["message"].as_str() {
            return Err(Error::Script(message.to_owned()));
        }
        if self.is_on_blood() {
            return self.written_on_blood(&place, &written).await;
        }
        // The events of the writing come before its answer.
        if !writing.has_begun() {
            return Err(untaken());
        }
        self.tab
            .wait(|state| Ready::Load.is_met(&state.lifecycle).then_some(()))
            .await
    }

    /// Blood Browser tells of no writing, so the document itself says whether it is another one and when it loaded.
    async fn written_on_blood(&self, place: &Place, written: &Value) -> Result<(), Error> {
        if written["result"]["value"]["ok"]["isNew"] != true {
            return Err(untaken());
        }
        // Whoever waits for the writing has the limit.
        let forever = json!({ "timeout": 1e12 });
        match self.run_in(place, "loaded", &forever).await {
            Err(error) if is_replaced(&error) => {
                let is_loaded = |state: &super::tab::State| Ready::Load.is_met(&state.lifecycle);
                self.tab.wait(|state| is_loaded(state).then_some(())).await
            }
            loaded => loaded.map(drop),
        }
    }

    /// Add a style sheet to the current document and wait until it is there. It fails when the page can't load
    /// it, or when its Content Security Policy refuses it.
    pub async fn add_style_tag(&self, style: &StyleTag) -> Result<(), Error> {
        let style = match style {
            StyleTag::Content(content) => json!({ "content": content, "url": null }),
            StyleTag::Url(url) => json!({ "content": null, "url": url }),
            StyleTag::Path(path) => {
                let content = files::open(path).and_then(std::io::read_to_string);
                let content = content.map_err(|error| {
                    Error::Element(format!("can't read the style {}: {error}", path.display()))
                })?;
                json!({ "content": content, "url": null })
            }
        };
        if [&style["content"], &style["url"]].contains(&&json!("")) {
            return Err(Error::Script("there is nothing in the style".into()));
        }
        let limit = self.timeout();
        let source = format!("({})({style})", include_str!("style.js"));
        let added = async {
            let world = self.tab.world(|state| &state.page_world).await?;
            self.in_page(&world, &source).await
        };
        tokio::time::timeout(limit, added)
            .await
            .map_err(|_| late("adding a style", limit))?
            .map(|_: Value| ())
    }
}

fn untaken() -> Error {
    Error::Navigation("the page took no content, because it is leaving or being written".into())
}

/// A document that a step writes. Meanwhile the events of its load begin again when the page opens it.
struct Writing<'a> {
    page: &'a Page,
    before: usize,
}

impl<'a> Writing<'a> {
    fn new(page: &'a Page) -> Self {
        let mut state = page.tab.state();
        state.writers += 1;
        let before = state.written;
        drop(state);
        Self { page, before }
    }

    fn has_begun(&self) -> bool {
        self.page.tab.state().written > self.before
    }
}

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        self.page.tab.state().writers -= 1;
    }
}
