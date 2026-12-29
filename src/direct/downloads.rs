//! The files that a page gives to whoever looks at it.
use std::os::unix::fs::DirBuilderExt as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

use super::page::late;
use super::{Error, Page};

/// A file that a page gave.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Download {
    /// The name that the page or its server suggests. It is what they say, not a path to trust.
    pub name: String,
    /// What is in it.
    pub content: Vec<u8>,
}

/// What the browser said of a download so far.
#[derive(Debug)]
pub(super) struct Progress {
    id: String,
    name: String,
    /// Whether it is whole, once it ended.
    is_whole: Option<bool>,
}

/// The downloads of a tab and of the ones that it opens, such as with a link to `_blank`.
#[derive(Debug, Default)]
pub(super) struct Downloads {
    /// The context of the tab, once a step waited for a download. Without it nothing is kept.
    context: Option<String>,
    /// The other tabs of the context since then.
    tabs: Vec<String>,
    begun: Vec<Progress>,
}

impl Downloads {
    /// Keep what an event of the browser says, and whether it was about this tab.
    pub(super) fn follow(
        &mut self,
        event: &str,
        params: &Value,
        is_frame: impl Fn(&str) -> bool,
    ) -> bool {
        let Some(context) = &self.context else {
            return false;
        };
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        match event {
            "Target.targetCreated" => {
                let target = &params["targetInfo"];
                if target["browserContextId"].as_str() == Some(context) {
                    self.tabs.push(text(&target["targetId"]));
                }
                false
            }
            "Browser.downloadWillBegin" => {
                let frame = text(&params["frameId"]);
                let is_own = is_frame(&frame) || self.tabs.contains(&frame);
                if is_own {
                    self.begun.push(Progress {
                        id: text(&params["guid"]),
                        name: text(&params["suggestedFilename"]),
                        is_whole: None,
                    });
                }
                is_own
            }
            "Browser.downloadProgress" => {
                let id = text(&params["guid"]);
                let is_whole = match params["state"].as_str() {
                    Some("completed") => true,
                    Some("canceled") => false,
                    _ => return false,
                };
                let one = self.begun.iter_mut().find(|one| one.id == id);
                one.map(|one| one.is_whole = Some(is_whole)).is_some()
            }
            _ => false,
        }
    }
}

/// Where the browser writes while a step waits for a download. After it, the browser refuses them again, and
/// the folder goes with what it has.
struct Folder<'a> {
    page: &'a Page,
    path: PathBuf,
}

impl<'a> Folder<'a> {
    fn new(page: &'a Page) -> Result<Self, Error> {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let number = LAST.fetch_add(1, Ordering::Relaxed);
        let name = format!("laravel-direct-files-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        // One that is there already is somebody else's, or of a process that was killed.
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|error| failed(&format!("no folder {}: {error}", path.display())))?;
        Ok(Self { page, path })
    }

    fn behavior(&self, behavior: &str) -> Value {
        json!({
            "browserContextId": self.page.context(), "behavior": behavior,
            // For every context at once: whoever is done leaves it to the others.
            "downloadPath": self.path, "eventsEnabled": true,
        })
    }
}

impl Drop for Folder<'_> {
    fn drop(&mut self) {
        // Nobody has to wait for the answer: what comes next reaches the browser after this.
        let refuse = self.behavior("default");
        drop((self.page.chrome()).send(None, "Browser.setDownloadBehavior", refuse));
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn failed(why: &str) -> Error {
    Error::Element(format!("download failed: {why}"))
}

impl Page {
    /// Run `step`, such as a click, and give the first file that the page downloads from then on, whole.
    pub async fn download(
        &self,
        step: impl Future<Output = Result<(), Error>>,
    ) -> Result<Download, Error> {
        // Another one meanwhile would take the file of this one.
        let _one_at_a_time = self.downloading().lock().await;
        let folder = Folder::new(self)?;
        let before = {
            let downloads = &mut self.tab.state().downloads;
            downloads.context = Some(self.context().to_owned());
            downloads.begun.len()
        };
        let chrome = self.chrome();
        let found = chrome.ask("Target.setDiscoverTargets", json!({ "discover": true }));
        let allowed = chrome.ask(
            "Browser.setDownloadBehavior",
            folder.behavior("allowAndName"),
        );
        self.tab.answered(found.await)?;
        self.tab.answered(allowed.await)?;
        step.await?;
        let limit = self.timeout();
        let ended = self.tab.wait(|state| {
            let one = state.downloads.begun.get(before)?;
            Some((one.id.clone(), one.name.clone(), one.is_whole?))
        });
        let (id, name, is_whole) = tokio::time::timeout(limit, ended)
            .await
            .map_err(|_| late("waiting for a download", limit))??;
        if !is_whole {
            return Err(failed(&format!("the browser canceled {name:?}")));
        }
        // The browser names it by its number.
        let content = std::fs::read(folder.path.join(&id))
            .map_err(|error| failed(&format!("couldn't read {name:?}: {error}")))?;
        Ok(Download { name, content })
    }
}
