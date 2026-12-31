//! The next test's browser context, opened in the background while a test runs.
//!
//! Each context still serves one test: [`take`] hands it over and it never comes back. None is left
//! for later than a process needs: it opens none until its second browser, so a process with one
//! browser test pays nothing, and never keeps more of them than browsers are open. The driver closes
//! what is left when the process ends.
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use playwright_rs::protocol::{BrowserContext, BrowserContextOptions, Page, ProxySettings};
use tokio::task::JoinHandle;

use crate::browse::CaseProxy;
use crate::{Error, coverage, driver};

/// `0` opens each context when its test asks for it, and `1` opens them ahead however busy the
/// machine is. Without it that depends on [`CORES_EACH`].
const KEY: &str = "LARAVEL_BROWSER_PREWARM";

/// The cores there must be for each open browser. A test keeps more than one busy, with its Chromium
/// and the driver. On 4 cores, opening ahead took 10 % off the time with one browser at a time, but
/// nothing beyond the noise with 2, 3 or 4, where it cost 4 % more CPU time.
const CORES_EACH: usize = 4;

/// How long a test waits for a context that is still opening, or for the answer of an open one,
/// before it opens its own.
const PATIENCE: Duration = Duration::from_secs(5);

static STATE: Mutex<State> = Mutex::new(State::new());

/// What a context has from the start. The rest is set once a test takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Playwright's defaults.
    Plain,
    /// Every request goes through a proxy of its own.
    Case,
}

/// A context for one test.
#[derive(Debug)]
pub(crate) struct Opened {
    pub(crate) context: BrowserContext,
    /// Its first page, when it was opened ahead.
    pub(crate) page: Option<Page>,
    pub(crate) proxy: Option<CaseProxy>,
}

struct State {
    /// Browsers this process has opened, and those still open.
    opened: usize,
    open: usize,
    waiting: Vec<(Kind, JoinHandle<Result<Opened, Error>>)>,
}

impl State {
    const fn new() -> Self {
        Self {
            opened: 0,
            open: 0,
            waiting: Vec::new(),
        }
    }

    const fn wants_another(&self, cores: usize) -> bool {
        self.opened > 1 && self.waiting.len() < self.open && self.open <= cores / CORES_EACH
    }
}

/// Counts a browser until it closes.
#[derive(Debug)]
pub(crate) struct Counted(());

impl Drop for Counted {
    fn drop(&mut self) {
        state().open -= 1;
    }
}

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Open a context for a test, or take the one that waits for it, and open the next.
pub(crate) async fn open(kind: Kind) -> Result<(Opened, Counted), Error> {
    let opened = match take(kind).await {
        Some(opened) => opened,
        // Also when the background failed: this error is the test's own.
        None => driver::run(create(kind)).await?,
    };
    let counted = {
        let mut state = state();
        state.opened += 1;
        state.open += 1;
        if state.wants_another(cores()) {
            state
                .waiting
                .push((kind, driver::handle().spawn(ahead(kind))));
        }
        Counted(())
    };
    Ok((opened, counted))
}

/// The cores that count for opening ahead: none when it is off.
///
/// Coverage follows each page from the moment its test opens it, so it does without.
fn cores() -> usize {
    static CORES: OnceLock<usize> = OnceLock::new();
    *CORES.get_or_init(|| match std::env::var(KEY).as_deref() {
        _ if coverage::enabled() => 0,
        Ok("0") => 0,
        Ok("1") => usize::MAX,
        _ => std::thread::available_parallelism().map_or(1, usize::from),
    })
}

async fn take(kind: Kind) -> Option<Opened> {
    let opening = {
        let mut state = state();
        let found = state.waiting.iter().position(|(other, _)| *other == kind)?;
        state.waiting.swap_remove(found).1
    };
    driver::run(async move {
        let mut opening = opening;
        let Ok(finished) = tokio::time::timeout(PATIENCE, &mut opening).await else {
            tokio::spawn(async move {
                if let Ok(Ok(late)) = opening.await {
                    let _ = late.context.close().await;
                }
            });
            return None;
        };
        let opened = finished.ok()?.ok()?;
        // The browser or the page may have stopped since.
        let answer = opened.page.as_ref()?.evaluate_value("1");
        if matches!(tokio::time::timeout(PATIENCE, answer).await, Ok(Ok(_))) {
            return Some(opened);
        }
        tokio::spawn(async move { opened.context.close().await });
        None
    })
    .await
}

async fn ahead(kind: Kind) -> Result<Opened, Error> {
    let mut opened = create(kind).await?;
    opened.page = Some(opened.context.new_page().await?);
    Ok(opened)
}

async fn create(kind: Kind) -> Result<Opened, Error> {
    let browser = driver::browser().await?;
    let (context, proxy) = match kind {
        Kind::Plain => (browser.new_context().await?, None),
        Kind::Case => {
            let proxy = CaseProxy::ahead().await;
            let options = BrowserContextOptions::builder()
                .proxy(ProxySettings::new(proxy.url().to_owned()).bypass("<-loopback>"))
                .build();
            (
                browser.new_context_with_options(options).await?,
                Some(proxy),
            )
        }
    };
    if coverage::enabled() {
        coverage::prepare(&context).await?;
    }
    Ok(Opened {
        context,
        page: None,
        proxy,
    })
}

#[cfg(test)]
mod tests {
    use super::State;

    #[test]
    fn only_a_process_with_more_tests_and_free_cores_opens_ahead() {
        let wants = |opened, open, cores| {
            let state = State {
                opened,
                open,
                waiting: Vec::new(),
            };
            state.wants_another(cores)
        };
        assert!(!wants(1, 1, 8), "maybe its only browser");
        assert!(wants(2, 1, 8));
        assert!(wants(5, 1, 4));
        assert!(!wants(5, 2, 4), "too busy");
        assert!(!wants(5, 1, 2), "two cores");
        assert!(!wants(5, 1, 0), "turned off");
        assert!(wants(99, 99, usize::MAX), "asked for");
    }
}
