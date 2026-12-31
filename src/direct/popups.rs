//! The tabs that a page opens, with a link to `_blank` or `window.open`.
//!
//! Chrome holds a new tab, before it asks for anything, only when the whole browser is told to, and the session that
//! holds it ends when the browser is told to stop. So that lasts while a step waits for a tab and while somebody has
//! one of those. Meanwhile the tabs that nobody waits for, of other contexts too, go on at once. Chrome can also be told
//! to leave new tabs out without stopping, but then the page that opens one freezes (Chrome 159).
use std::pin::pin;
use std::sync::{Arc, PoisonError};
use std::task::Poll;

use serde_json::{Value, json};

use super::chrome::{Chrome, limited};
use super::context::{DROPPED, set_up_commands};
use super::page::late;
use super::tab::Tab;
use super::{Error, Page};

/// The steps that wait for a tab, and the tabs that opened for them.
#[derive(Debug, Default)]
pub(super) struct Popups {
    /// How many steps waited, which numbers them.
    last: u64,
    /// The ones still waiting, in the order of the tabs that they are for.
    waiting: Vec<u64>,
    /// The sizes that the page asked for with each tab, which come before the tab.
    sizes: Vec<Option<(u32, u32)>>,
    held: Vec<Held>,
}

/// A tab that waits until somebody lets it go on.
#[derive(Debug, Clone)]
struct Held {
    /// The number of the step that it is for.
    step: u64,
    target: String,
    /// The session that holds it.
    session: String,
    size: Option<(u32, u32)>,
}

impl Popups {
    /// The page asks for a tab.
    pub(super) fn ask(&mut self, params: &Value) {
        if self.waiting.is_empty() {
            return;
        }
        let side = |name: &str| {
            let features = params["windowFeatures"].as_array().into_iter().flatten();
            let mut sides = features.filter_map(|one| one.as_str()?.strip_prefix(name));
            sides.next()?.parse().ok()
        };
        self.sizes.push(side("width=").zip(side("height=")));
    }

    /// Keep a tab for the first step that waits, if one does.
    fn hold(&mut self, target: &str, session: &str) -> bool {
        if self.waiting.is_empty() {
            return false;
        }
        let size = (!self.sizes.is_empty()).then(|| self.sizes.remove(0));
        self.held.push(Held {
            step: self.waiting.remove(0),
            target: target.to_owned(),
            session: session.to_owned(),
            size: size.flatten(),
        });
        true
    }
}

impl Chrome {
    /// A tab that Chrome holds opened: it is for the step that waits in the page that opened it, or goes on.
    pub(super) fn tab_opened(&self, params: &Value) {
        if params["waitingForDebugger"] != true {
            return;
        }
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let session = text(&params["sessionId"]);
        let target = &params["targetInfo"];
        let opener = text(&target["openerId"]);
        let is_kept = self.tabs().iter().any(|tab| {
            let is_opener = tab.state().frames.contains_key(&opener);
            is_opener && tab.hold(&text(&target["targetId"]), &session)
        });
        if !is_kept {
            self.let_go(&session);
        }
    }

    fn let_go(&self, session: &str) {
        drop(self.send(Some(session), "Runtime.runIfWaitingForDebugger", json!({})));
    }

    /// Tell Chrome to hold the new tabs, or to stop that when the last one who wants it is gone.
    fn hold_tabs(&self, is_held: bool) -> impl Future<Output = Result<Value, Error>> + use<> {
        let mut holders = (self.holders.lock()).unwrap_or_else(PoisonError::into_inner);
        *holders = if is_held { *holders + 1 } else { *holders - 1 };
        // Sent under the lock, so that Chrome hears the last one last. Each step asks again, to know that it is so.
        let sent = (is_held || *holders == 0).then(|| {
            let hold = json!({
                "autoAttach": is_held, "waitForDebuggerOnStart": is_held, "flatten": true,
                "filter": [{ "type": "page" }],
            });
            self.send(None, "Target.setAutoAttach", hold)
        });
        async move {
            match sent {
                Some(sent) => sent.await,
                None => Ok(Value::Null),
            }
        }
    }
}

/// Somebody who wants Chrome to hold the new tabs: a step that waits for one, or the [`Page`] of one.
#[derive(Debug)]
pub(super) struct Holder(Arc<Chrome>);

impl Holder {
    /// The holder, and what tells when Chrome does it.
    fn new(chrome: &Arc<Chrome>) -> (Self, impl Future<Output = Result<Value, Error>> + use<>) {
        let held = chrome.hold_tabs(true);
        (Self(Arc::clone(chrome)), held)
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        drop(self.0.hold_tabs(false));
    }
}

/// A step that waits for a tab. When it ends without one, whatever it held goes on.
struct Waiting<'a> {
    page: &'a Page,
    step: u64,
    /// Goes after the tabs that wait are let go: they are held no more then.
    _holder: Holder,
}

impl<'a> Waiting<'a> {
    fn new(page: &'a Page, holder: Holder) -> Self {
        let popups = &mut page.tab.state().popups;
        popups.last += 1;
        popups.waiting.push(popups.last);
        Self {
            page,
            step: popups.last,
            _holder: holder,
        }
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let held: Vec<_> = {
            let popups = &mut self.page.tab.state().popups;
            popups.waiting.retain(|step| *step != self.step);
            if popups.waiting.is_empty() {
                popups.sizes.clear();
            }
            let is_own = |held: &mut Held| held.step == self.step;
            popups.held.extract_if(.., is_own).collect()
        };
        for held in held {
            self.page.chrome().let_go(&held.session);
        }
    }
}

impl Page {
    /// Run `step`, such as a click, and give the first tab that the page opens from then on, once it shows its document,
    /// which may still be loading: [`wait_until`](Self::wait_until) waits for that. The tab has the options of the context and what was set in this page by then, such as
    /// its headers and its scripts, before it asks for anything. It has a console, dialogs and tabs of its own.
    ///
    /// It stays open until [`close`](Self::close), or until its context goes. The tabs that the page opens during other
    /// steps are nobody's, and none of that is set in them. While somebody has the [`Page`] of such a tab, Chrome holds each
    /// new tab of the browser for a moment, those of other contexts too.
    ///
    /// ```no_run
    /// # async fn example(page: &laravel_browser::direct::Page) -> Result<(), laravel_browser::direct::Error> {
    /// let invoice = page.popup(page.click("text=Print")).await?;
    /// invoice.assert_see("Invoice 1").await?;
    /// invoice.close().await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn popup<T>(
        &self,
        step: impl Future<Output = Result<T, Error>>,
    ) -> Result<Self, Error> {
        self.tab.check()?;
        let (holder, held) = Holder::new(&self.browser().chrome);
        let waiting = Waiting::new(self, holder);
        self.tab.answered(limited("waiting for tabs", held).await)?;
        // Both at once: the page may wait for its tab, and the tab goes on only once it is ready.
        let mut opened = pin!(self.opened(waiting.step));
        let mut step = pin!(step);
        let mut early = None;
        std::future::poll_fn(|context| {
            if early.is_none()
                && let Poll::Ready(opened) = opened.as_mut().poll(context)
            {
                early = Some(opened);
            }
            step.as_mut().poll(context)
        })
        .await?;
        if let Some(opened) = early {
            return opened;
        }
        let limit = self.timeout();
        tokio::time::timeout(limit, opened)
            .await
            .map_err(|_| late("waiting for the page to open a tab", limit))?
    }

    async fn opened(&self, step: u64) -> Result<Self, Error> {
        let is_own = |held: &&Held| held.step == step;
        let held = self
            .tab
            .wait(|state| state.popups.held.iter().find(is_own).cloned())
            .await?;
        let browser = self.browser().clone();
        let chrome = Arc::clone(&browser.chrome);
        // Before the one of the step goes.
        let (holder, _) = Holder::new(&chrome);
        let session = held.session;
        let tab = Arc::new(Tab::new(&held.target));
        let settings = {
            let mut own = self.tab.state();
            let mut state = tab.state();
            state.credentials.clone_from(&own.credentials);
            state.settings.clone_from(&own.settings);
            own.opened.push((session.clone(), Arc::clone(&tab)));
            own.settings.clone()
        };
        chrome.add_tab(&session, Arc::clone(&tab));
        let mut options = self.options.clone();
        if let Some(size) = held.size {
            options.viewport = size;
        }
        let window = json!({ "targetId": held.target });
        let window = chrome.ask("Browser.getWindowForTarget", window).await?;
        let window = window["windowId"].clone();
        let commands = set_up_commands(&window, &options);
        // Chrome takes the fonts once.
        let settings = (settings.into_iter())
            .filter(|one| one.method != "Page.setFontFamilies")
            .map(|one| (one.method, one.params));
        let sent: Vec<_> = (commands.into_iter().chain(settings))
            .chain([("Runtime.runIfWaitingForDebugger", json!({}))])
            .map(|(method, params)| chrome.send(Some(&session), method, params))
            .collect();
        // The tab may answer none of them before the last one.
        for done in sent {
            tab.answered(done.await)?;
        }
        tab.wait(|state| state.has_document().then_some(())).await?;
        Ok(self.beside(browser, session, window, tab, options, holder))
    }

    /// Close the tab without asking the page, and wait until it is gone. Every later step in it is an
    /// [`Error::Closed`]. The context stays, with its cookies and its other tabs.
    pub async fn close(&self) -> Result<(), Error> {
        self.tab.check()?;
        let target = json!({ "targetId": self.tab.target() });
        let closed = self.chrome().ask("Target.closeTarget", target).await;
        // One that closed itself meanwhile is gone too.
        if closed.is_err() && self.is_closed() {
            return Ok(());
        }
        closed?;
        let gone = self.tab.wait(|_| None::<()>);
        match limited("closing a tab", gone).await {
            Err(Error::Closed(_)) => Ok(()),
            gone => gone,
        }
    }

    /// Whether the tab is gone, such as when its page closed it.
    pub fn is_closed(&self) -> bool {
        self.tab.check().is_err()
    }

    /// Close this side of the tab and of all that it opened, whose context goes.
    pub(super) fn closed(&self) {
        self.chrome().remove_tab(self.session());
        self.tab.close(DROPPED);
        for (session, tab) in self.tab.descendants() {
            self.chrome().remove_tab(&session);
            tab.close(DROPPED);
        }
    }
}

impl Tab {
    fn hold(&self, target: &str, session: &str) -> bool {
        let is_kept = self.state().popups.hold(target, session);
        if is_kept {
            self.notify();
        }
        is_kept
    }

    /// The name of its target, which its main frame has too.
    fn target(&self) -> String {
        self.state().frame.clone()
    }

    /// The tabs that [`Page::popup`] gave of this one, and those of them.
    pub(super) fn descendants(&self) -> Vec<(String, Arc<Self>)> {
        let opened = self.state().opened.clone();
        let inside: Vec<_> = opened
            .iter()
            .flat_map(|(_, tab)| tab.descendants())
            .collect();
        opened.into_iter().chain(inside).collect()
    }
}
