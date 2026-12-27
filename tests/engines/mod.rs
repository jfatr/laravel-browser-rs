//! One set of steps over every engine, so that a scenario runs the same on each.
#![allow(dead_code, clippy::large_enum_variant, clippy::unit_arg)]

pub mod bareweb;
pub mod differences;
pub mod more;
pub mod scenarios;

use std::cell::RefCell;
use std::io::{BufRead as _, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use laravel_browser::direct;
use laravel_browser::playwright_rs::{self as pw, expect};
use serde_json::Value;

/// How often the crate's assertions look at the page: see `src/page.rs`.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// The fixture's pages, behind `workers` PHP processes.
pub struct Server {
    child: Child,
    pub url: String,
}

impl Server {
    pub fn start(workers: usize) -> Self {
        let mut command = Command::new("php");
        command
            .args(["-S", "127.0.0.1:0", "tests/fixtures/engines/router.php"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if workers > 1 {
            command.env("PHP_CLI_SERVER_WORKERS", workers.to_string());
        }
        let mut child = command.spawn().expect("install the PHP CLI");
        let mut log = BufReader::new(child.stderr.take().unwrap());
        let url = loop {
            let mut line = String::new();
            assert!(log.read_line(&mut line).unwrap() > 0, "PHP didn't start");
            if let Some((_, rest)) = line.split_once("(http://") {
                break format!("http://{}", rest.split(')').next().unwrap());
            }
        };
        std::thread::spawn(move || std::io::copy(&mut log, &mut std::io::sink()));
        Self { child, url }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // The workers are children of the first process and end with this signal, not with SIGKILL.
        let _ = Command::new("kill")
            .arg(self.child.id().to_string())
            .status();
        let _ = self.child.wait();
    }
}

/// Why a step failed, in words that both engines share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Timeout,
    Assertion,
    Strict,
    Selector,
    Element,
    Navigation,
    Script,
    Other,
}

#[derive(Debug, Clone)]
pub struct Failure {
    pub kind: Kind,
    pub message: String,
}

pub type Step<T = ()> = Result<T, Failure>;

impl From<direct::Error> for Failure {
    fn from(error: direct::Error) -> Self {
        use direct::Error as E;
        let kind = match &error {
            E::Timeout(_) => Kind::Timeout,
            E::Assertion(_) => Kind::Assertion,
            E::Strict(_) => Kind::Strict,
            E::Selector(_) => Kind::Selector,
            E::Element(_) => Kind::Element,
            E::Navigation(_) => Kind::Navigation,
            E::Script(_) => Kind::Script,
            _ => Kind::Other,
        };
        Self {
            kind,
            message: error.to_string(),
        }
    }
}

impl From<pw::Error> for Failure {
    fn from(error: pw::Error) -> Self {
        let message = error.to_string();
        let has = |part: &str| message.contains(part);
        let kind = if has("strict mode violation") {
            Kind::Strict
        } else if matches!(error, pw::Error::Timeout(_)) || has("Timeout") && has("exceeded") {
            Kind::Timeout
        } else if matches!(error, pw::Error::AssertionTimeout(_)) {
            Kind::Assertion
        } else if has("net::ERR") {
            Kind::Navigation
        } else if has("Unexpected token") || has("Unknown engine") || has("is not a valid selector")
        {
            Kind::Selector
        } else if has("Unknown key")
            || has("Element is not")
            || has("cannot be filled")
            || has("Cannot type text")
            || has("Not a checkbox")
            || has("Malformed value")
            || has("did not change its state")
        {
            Kind::Element
        } else {
            Kind::Script
        };
        Self { kind, message }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    /// The crate's engine as it is.
    Playwright,
    /// The crate's engine, with assertions that wait inside the page instead of polling it.
    PlaywrightPageWaits,
    /// The direct engine.
    Direct,
    /// The direct engine, without waiting two frames for a click's element to stay in place.
    DirectUnsteady,
    /// The crate's engine on the browser that `ENGINES_CDP` starts: see [`endpoint`].
    PlaywrightCdp,
    /// The direct engine on that browser.
    DirectCdp,
    /// bareweb, which has a protocol of its own.
    Bareweb,
}

impl Engine {
    pub const ALL: [Self; 4] = [
        Self::Playwright,
        Self::PlaywrightPageWaits,
        Self::Direct,
        Self::DirectUnsteady,
    ];

    /// Those that need another browser, which nothing here installs.
    pub const OTHERS: [Self; 3] = [Self::PlaywrightCdp, Self::DirectCdp, Self::Bareweb];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Playwright => "playwright",
            Self::PlaywrightPageWaits => "playwright-page-waits",
            Self::Direct => "direct",
            Self::DirectUnsteady => "direct-unsteady",
            Self::PlaywrightCdp => "playwright-cdp",
            Self::DirectCdp => "direct-cdp",
            Self::Bareweb => "bareweb",
        }
    }

    pub const fn is_direct(self) -> bool {
        matches!(self, Self::Direct | Self::DirectUnsteady | Self::DirectCdp)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub action: Duration,
    pub assertion: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            action: Duration::from_secs(30),
            assertion: Duration::from_secs(5),
        }
    }
}

enum Driver {
    Playwright {
        context: pw::protocol::BrowserContext,
        page: pw::protocol::Page,
        waits_in_page: bool,
    },
    Direct(direct::Context),
    Bareweb(bareweb::Bareweb),
}

/// The tab of one test, in a context of its own.
pub struct Tab {
    driver: Arc<Driver>,
    base: String,
    limits: Limits,
    /// How long the steps of each name took.
    pub steps: RefCell<Vec<(&'static str, Duration)>>,
}

/// Runs a Playwright call where the crate runs it, and times the step.
macro_rules! step {
    ($self:ident, $name:literal, |$page:ident| $playwright:expr, |$tab:ident| $direct:expr) => {{
        let started = Instant::now();
        let result: Step<_> = match &*$self.driver {
            Driver::Playwright { page, .. } => {
                let $page = page.clone();
                laravel_browser::run(async move { $playwright }).await
            }
            Driver::Direct(context) => {
                let $tab = context.page();
                $direct
            }
            Driver::Bareweb($tab) => $direct,
        };
        $self.steps.borrow_mut().push(($name, started.elapsed()));
        result
    }};
}

// Resolves once `test` holds: looks again at each change of the document, as the direct engine does.
const WAIT_IN_PAGE: &str = r"([selector, text, not, timeout]) => new Promise(resolve => {
  const normalize = text => text.replace(/[\u200b\u00ad]/g, '').trim().replace(/\s+/g, ' ');
  const wanted = normalize(text), end = performance.now() + timeout;
  const look = () => {
    const shown = normalize(document.querySelector(selector)?.innerText ?? '');
    if (shown.includes(wanted) !== not) return finish('');
    if (performance.now() >= end) return finish(shown || ' ');
  };
  const finish = result => { observer.disconnect(); clearInterval(timer); resolve(result) };
  const observer = new MutationObserver(look);
  observer.observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
  const timer = setInterval(look, 50);
  look();
})";

async fn playwright_text(
    page: pw::protocol::Page,
    selector: String,
    text: String,
    not: bool,
    limit: Duration,
    waits_in_page: bool,
) -> Step {
    if waits_in_page {
        let deadline = Instant::now() + limit;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let argument = (&selector, &text, not, left.as_secs_f64() * 1000.0);
            match page
                .evaluate::<_, String>(WAIT_IN_PAGE, Some(&argument))
                .await
            {
                Ok(shown) if shown.is_empty() => return Ok(()),
                Ok(shown) => {
                    return Err(
                        pw::Error::AssertionTimeout(format!("the text was {shown:?}")).into(),
                    );
                }
                // The page went somewhere else meanwhile: wait in the next one.
                Err(error) if error.to_string().contains("context was destroyed") => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    let check = expect(page.locator(selector))
        .with_timeout(limit)
        .with_poll_interval(POLL_INTERVAL);
    let check = if not { check.not() } else { check };
    Ok(check.to_contain_text(&text).await?)
}

impl Tab {
    pub async fn open(engine: Engine, base: &str, limits: Limits) -> Self {
        let driver = if engine.is_direct() {
            let mut options = direct::ContextOptions::default();
            options.timeout = limits.action;
            options.assertion_timeout = limits.assertion;
            options.steady = engine != Engine::DirectUnsteady;
            Driver::Direct(
                direct_browser(engine)
                    .context_with(base, options)
                    .await
                    .unwrap(),
            )
        } else if engine == Engine::Bareweb {
            Driver::Bareweb(bareweb::Bareweb::start(limits))
        } else {
            let browser = playwright(engine).await;
            let (context, page) = laravel_browser::run(async move {
                let context = browser.new_context().await?;
                let page = context.new_page().await?;
                Ok::<_, pw::Error>((context, page))
            })
            .await
            .unwrap();
            let timeout = limits.action.as_secs_f64() * 1000.0;
            if limits.action != Limits::default().action {
                page.set_default_timeout(timeout).await;
                page.set_default_navigation_timeout(timeout).await;
            }
            Driver::Playwright {
                context,
                page,
                waits_in_page: engine == Engine::PlaywrightPageWaits,
            }
        };
        Self {
            driver: Arc::new(driver),
            base: base.to_owned(),
            limits,
            steps: RefCell::default(),
        }
    }

    /// Close the context without waiting for it, as dropping a `Browse` or a direct context does.
    pub fn close_later(self) {
        if let Driver::Playwright { context, .. } = &*self.driver {
            let context = context.clone();
            tokio::spawn(laravel_browser::run(async move {
                let _ = context.close().await;
            }));
        }
    }

    /// Close the context and wait for it, as `Browse::close` does.
    pub async fn close(self) {
        if let Driver::Playwright { context, .. } = &*self.driver {
            let context = context.clone();
            laravel_browser::run(async move { context.close().await })
                .await
                .unwrap();
        }
    }

    pub async fn goto(&self, path: &str) -> Step {
        let url = if path.contains("://") {
            path.to_owned()
        } else {
            format!("{}{path}", self.base)
        };
        step!(
            self,
            "goto",
            |page| Ok(page.goto(&url, None).await.map(drop)?),
            |tab| Ok(tab.goto(&url).await?)
        )
    }

    /// Load a page whose body is `body`.
    pub async fn html(&self, body: &str) -> Step {
        let mut query = String::new();
        for byte in body.bytes() {
            query.push_str(&format!("%{byte:02X}"));
        }
        self.goto(&format!("/html?body={query}")).await
    }

    pub async fn click(&self, selector: &str) -> Step {
        let target = selector.to_owned();
        step!(
            self,
            "click",
            |page| Ok(page.locator(target).click(None).await?),
            |tab| Ok(tab.click(selector).await?)
        )
    }

    pub async fn press(&self, text: &str) -> Step {
        let target = text.to_owned();
        step!(
            self,
            "click",
            |page| {
                use pw::protocol::locator::{AriaRole, GetByRoleOptions};
                let named = || {
                    let mut options = GetByRoleOptions::default();
                    options.name = Some(target.clone());
                    Some(options)
                };
                Ok(page
                    .get_by_role(AriaRole::Button, named())
                    .or_(&page.get_by_role(AriaRole::Link, named()))
                    .click(None)
                    .await?)
            },
            |tab| Ok(tab.press(text).await?)
        )
    }

    pub async fn fill(&self, selector: &str, value: &str) -> Step {
        let (target, new) = (selector.to_owned(), value.to_owned());
        step!(
            self,
            "fill",
            |page| Ok(page.locator(target).fill(&new, None).await?),
            |tab| Ok(tab.fill(selector, value).await?)
        )
    }

    pub async fn type_text(&self, selector: &str, text: &str) -> Step {
        let (target, new) = (selector.to_owned(), text.to_owned());
        step!(
            self,
            "type",
            |page| Ok(page.locator(target).press_sequentially(&new, None).await?),
            |tab| Ok(tab.type_text(selector, text).await?)
        )
    }

    pub async fn keys(&self, selector: &str, keys: &str) -> Step {
        let (target, new) = (selector.to_owned(), keys.to_owned());
        step!(
            self,
            "keys",
            |page| Ok(page.locator(target).press(&new, None).await?),
            |tab| Ok(tab.press_key(selector, keys).await?)
        )
    }

    /// Select by value or label, as `browser_select` of laravel-testing-rs does over Playwright.
    pub async fn select(&self, selector: &str, choice: &str) -> Step {
        let (target, new) = (selector.to_owned(), choice.to_owned());
        step!(
            self,
            "select",
            |page| {
                let field = page.locator(target);
                let by_value: bool = field
                    .evaluate(
                        "(select, choice) => [...select.options].some(option => option.value === choice)",
                        Some(&new),
                    )
                    .await?;
                let option = if by_value {
                    pw::protocol::SelectOption::Value(new)
                } else {
                    pw::protocol::SelectOption::Label(new)
                };
                Ok(field.select_option(option, None).await.map(drop)?)
            },
            |tab| Ok(tab.select(selector, &[choice]).await.map(drop)?)
        )
    }

    pub async fn set_checked(&self, selector: &str, checked: bool) -> Step {
        let target = selector.to_owned();
        step!(
            self,
            "check",
            |page| Ok(page.locator(target).set_checked(checked, None).await?),
            |tab| Ok(if checked {
                tab.check(selector).await?
            } else {
                tab.uncheck(selector).await?
            })
        )
    }

    pub async fn text(&self, selector: &str) -> Step<String> {
        let target = selector.to_owned();
        step!(
            self,
            "read",
            |page| Ok(page.locator(target).inner_text().await?),
            |tab| Ok(tab.text(selector).await?)
        )
    }

    pub async fn value(&self, selector: &str) -> Step<String> {
        let target = selector.to_owned();
        step!(
            self,
            "read",
            |page| Ok(page.locator(target).input_value(None).await?),
            |tab| Ok(tab.value(selector).await?)
        )
    }

    pub async fn attribute(&self, selector: &str, name: &str) -> Step<Option<String>> {
        let (target, wanted) = (selector.to_owned(), name.to_owned());
        step!(
            self,
            "read",
            |page| Ok(page.locator(target).get_attribute(&wanted).await?),
            |tab| Ok(tab.attribute(selector, name).await?)
        )
    }

    pub async fn is_checked(&self, selector: &str) -> Step<bool> {
        let target = selector.to_owned();
        step!(
            self,
            "read",
            |page| Ok(page.locator(target).is_checked().await?),
            |tab| Ok(tab.is_checked(selector).await?)
        )
    }

    pub async fn is_visible(&self, selector: &str) -> Step<bool> {
        let target = selector.to_owned();
        step!(
            self,
            "read",
            |page| Ok(page.locator(target).is_visible().await?),
            |tab| Ok(tab.is_visible(selector).await?)
        )
    }

    pub async fn count(&self, selector: &str) -> Step<usize> {
        let target = selector.to_owned();
        step!(
            self,
            "read",
            |page| Ok(page.locator(target).count().await?),
            |tab| Ok(tab.count(selector).await?)
        )
    }

    pub async fn assert_count(&self, selector: &str, count: usize) -> Step {
        let target = selector.to_owned();
        let limit = self.limits.assertion;
        step!(
            self,
            "assert",
            |page| Ok(expect(page.locator(target))
                .with_timeout(limit)
                .with_poll_interval(POLL_INTERVAL)
                .to_have_count(count)
                .await?),
            |tab| Ok(tab.assert_count(selector, count).await?)
        )
    }

    pub async fn see(&self, text: &str) -> Step {
        self.see_in("body", text, false).await
    }

    pub async fn dont_see(&self, text: &str) -> Step {
        self.see_in("body", text, true).await
    }

    pub async fn see_in(&self, selector: &str, text: &str, not: bool) -> Step {
        let limit = self.limits.assertion;
        let (target, wanted) = (selector.to_owned(), text.to_owned());
        let in_page = matches!(
            &*self.driver,
            Driver::Playwright {
                waits_in_page: true,
                ..
            }
        );
        step!(
            self,
            "assert",
            |page| playwright_text(page, target, wanted, not, limit, in_page).await,
            |tab| Ok(if not {
                tab.assert_dont_see(text).await?
            } else {
                tab.assert_text(selector, text).await?
            })
        )
    }

    /// As `TestApp::assert_visibility` of laravel-testing-rs: two matches for a moment don't end the wait.
    pub async fn assert_visible(&self, selector: &str, visible: bool) -> Step {
        let target = selector.to_owned();
        let limit = self.limits.assertion;
        step!(
            self,
            "assert",
            |page| {
                let deadline = Instant::now() + limit;
                loop {
                    let check = expect(page.locator(target.as_str()))
                        .with_timeout(deadline.saturating_duration_since(Instant::now()))
                        .with_poll_interval(POLL_INTERVAL);
                    let result = if visible {
                        check.to_be_visible().await
                    } else {
                        check.to_be_hidden().await
                    };
                    match result {
                        Err(error)
                            if error.to_string().contains("strict mode violation")
                                && Instant::now() < deadline =>
                        {
                            tokio::time::sleep(POLL_INTERVAL).await;
                        }
                        result => break Ok(result?),
                    }
                }
            },
            |tab| Ok(tab.assert_visibility(selector, visible).await?)
        )
    }

    pub async fn assert_enabled(&self, selector: &str, enabled: bool) -> Step {
        let target = selector.to_owned();
        let limit = self.limits.assertion;
        step!(
            self,
            "assert",
            |page| {
                let check = expect(page.locator(target))
                    .with_timeout(limit)
                    .with_poll_interval(POLL_INTERVAL);
                Ok(if enabled {
                    check.to_be_enabled().await?
                } else {
                    check.to_be_disabled().await?
                })
            },
            |tab| Ok(tab.assert_enabled(selector, enabled).await?)
        )
    }

    /// As `Page::assert_path`: reads the URL that the events left here.
    pub async fn assert_path(&self, path: &str) -> Step {
        let limit = self.limits.assertion;
        let wanted = path.to_owned();
        step!(
            self,
            "assert",
            |page| {
                let deadline = Instant::now() + limit;
                loop {
                    let url = page.url();
                    let at = url
                        .split("://")
                        .nth(1)
                        .and_then(|rest| rest.find('/').map(|at| &rest[at..]));
                    if at.is_some_and(|at| at.split(['?', '#']).next() == Some(&wanted)) {
                        break Ok(());
                    }
                    if Instant::now() >= deadline {
                        break Err(pw::Error::AssertionTimeout(format!("the URL was {url}")).into());
                    }
                    tokio::time::sleep(POLL_INTERVAL).await;
                }
            },
            |tab| Ok(tab.assert_path(path).await?)
        )
    }

    pub async fn script(&self, source: &str) -> Step<Value> {
        let code = source.to_owned();
        step!(
            self,
            "script",
            |page| Ok(page.evaluate::<(), Value>(&code, None).await?),
            |tab| Ok(tab.evaluate(source, None).await?)
        )
    }

    pub async fn screenshot(&self, selector: Option<&str>, full: bool) -> Step<Vec<u8>> {
        let target = selector.map(str::to_owned);
        step!(
            self,
            "screenshot",
            |page| Ok(match target {
                Some(target) => page.locator(target).screenshot(None).await?,
                None => {
                    page.screenshot(
                        pw::protocol::ScreenshotOptions::builder()
                            .full_page(full)
                            .build(),
                    )
                    .await?
                }
            }),
            |tab| Ok(match selector {
                Some(selector) => tab.screenshot_element(selector).await?,
                None => tab.screenshot(full).await?,
            })
        )
    }

    /// The names and values of the context's cookies.
    pub async fn cookies(&self) -> Step<Vec<(String, String)>> {
        let mut cookies = match &*self.driver {
            Driver::Playwright { context, .. } => {
                let context = context.clone();
                laravel_browser::run(async move { context.cookies(None).await })
                    .await?
                    .into_iter()
                    .map(|cookie| (cookie.name, cookie.value))
                    .collect::<Vec<_>>()
            }
            Driver::Bareweb(tab) => tab.cookies().await?,
            Driver::Direct(context) => context
                .cookies()
                .await?
                .into_iter()
                .map(|cookie| (cookie.name, cookie.value))
                .collect(),
        };
        cookies.sort();
        Ok(cookies)
    }

    pub fn url(&self) -> String {
        match &*self.driver {
            Driver::Playwright { page, .. } => page.url(),
            Driver::Direct(context) => context.page().url(),
            Driver::Bareweb(tab) => tab.url(),
        }
        .replace(&self.base, "")
    }

    /// The type and text of what the page wrote to its console.
    pub fn console(&self) -> Vec<(String, String)> {
        match &*self.driver {
            Driver::Playwright { page, .. } => page
                .console_messages()
                .iter()
                .map(|entry| (entry.type_().to_owned(), entry.text().to_owned()))
                .collect(),
            Driver::Bareweb(tab) => tab.console_messages(),
            Driver::Direct(context) => context
                .page()
                .console_messages()
                .into_iter()
                .map(|entry| (entry.kind, entry.text))
                .collect(),
        }
    }

    /// The first line of each uncaught error.
    pub fn page_errors(&self) -> Vec<String> {
        let first = |error: String| {
            error
                .lines()
                .next()
                .unwrap_or_default()
                .replace("Error: ", "")
        };
        match &*self.driver {
            Driver::Playwright { page, .. } => page
                .page_errors()
                .into_iter()
                .map(|error| first(error.to_string()))
                .collect(),
            Driver::Bareweb(tab) => tab.page_errors().into_iter().map(first).collect(),
            Driver::Direct(context) => context
                .page()
                .page_errors()
                .into_iter()
                .map(first)
                .collect(),
        }
    }
}

/// The browser of the direct engine: the process's own Chrome, or the one behind [`endpoint`].
pub fn direct_browser(engine: Engine) -> direct::Browser {
    #[cfg(feature = "direct-websocket")]
    if engine == Engine::DirectCdp {
        static CONNECTED: OnceLock<direct::Browser> = OnceLock::new();
        return CONNECTED
            .get_or_init(|| direct::Browser::connect(endpoint()).unwrap())
            .clone();
    }
    assert_ne!(
        engine,
        Engine::DirectCdp,
        "needs the feature direct-websocket"
    );
    direct::Browser::shared().unwrap()
}

/// Where the browser that `ENGINES_CDP` starts listens: a command that prints a `ws://` address, such as
/// `blood-browser serve --cdp --port=0`. The headless shell of the direct engine if it isn't set.
pub fn endpoint() -> &'static str {
    static STARTED: OnceLock<(String, Mutex<Child>)> = OnceLock::new();
    &STARTED
        .get_or_init(|| {
            let command = std::env::var("ENGINES_CDP").unwrap_or_else(|_| {
                let chrome = direct::find_chrome().unwrap();
                format!(
                    "{} --no-sandbox --remote-debugging-port=0",
                    chrome.display()
                )
            });
            // Its input closes with this process, however it ends, and then the browser goes too.
            let mut child = Command::new("/bin/sh")
                .args(["-c", "\"$@\" & read -r _; kill $!; wait", "sh"])
                .args(command.split_whitespace())
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut log = BufReader::new(child.stderr.take().unwrap());
            let address = loop {
                let mut line = String::new();
                assert!(
                    log.read_line(&mut line).unwrap() > 0,
                    "it printed no address"
                );
                if let Some(at) = line.find("ws://") {
                    break line[at..].trim().to_owned();
                }
            };
            std::thread::spawn(move || std::io::copy(&mut log, &mut std::io::sink()));
            (address, Mutex::new(child))
        })
        .0
}

/// The browser of the process, launched as `src/driver.rs` does: once, on first use. The variable
/// `ENGINES_CHANNEL=chromium` runs the whole Chromium instead of the headless shell.
pub async fn playwright(engine: Engine) -> pw::protocol::Browser {
    use tokio::sync::OnceCell;
    type Launched = OnceCell<(pw::protocol::Playwright, pw::protocol::Browser)>;
    static CHROME: Launched = OnceCell::const_new();
    static CONNECTED: Launched = OnceCell::const_new();
    laravel_browser::run(async move {
        let browser = if engine == Engine::PlaywrightCdp {
            &CONNECTED
        } else {
            &CHROME
        };
        browser
            .get_or_init(|| async move {
                let playwright = pw::protocol::Playwright::launch().await.unwrap();
                if engine == Engine::PlaywrightCdp {
                    let browser = playwright.chromium().connect_over_cdp(endpoint(), None);
                    let browser = browser.await.unwrap();
                    return (playwright, browser);
                }
                let mut options = pw::api::LaunchOptions::new();
                if let Ok(channel) = std::env::var("ENGINES_CHANNEL") {
                    options = options.channel(channel);
                }
                let browser = playwright
                    .chromium()
                    .launch_with_options(options)
                    .await
                    .unwrap();
                (playwright, browser)
            })
            .await
            .1
            .clone()
    })
    .await
}
