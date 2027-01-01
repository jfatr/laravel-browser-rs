//! One set of steps over every engine, so that a scenario runs the same on each.
#![allow(dead_code, clippy::large_enum_variant, clippy::unit_arg)]

pub mod bareweb;
pub mod contents;
pub mod dialogs;
pub mod differences;
pub mod frames;
pub mod more;
pub mod operations;
pub mod popups;
pub mod regressions;
pub mod scenarios;
pub mod selectors;
pub mod sessions;
pub mod steps;
pub mod trees;
pub mod uploads;

use std::cell::{OnceCell, RefCell};
use std::io::{BufRead as _, BufReader};
use std::os::unix::process::CommandExt as _;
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
        // The shell ends PHP and its workers, a group of processes of their own, when its input closes:
        // when this goes, or when the tests end in any other way. PHP doesn't end its workers on macOS.
        let mut command = Command::new("/bin/sh");
        command
            .args([
                "-c",
                "php -S 127.0.0.1:0 tests/fixtures/engines/router.php & exec 2>/dev/null; read _; kill -TERM -$$",
            ])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if workers > 1 {
            command.env("PHP_CLI_SERVER_WORKERS", workers.to_string());
        }
        let mut child = command.spawn().unwrap();
        let mut log = BufReader::new(child.stderr.take().unwrap());
        let url = loop {
            let mut line = String::new();
            assert!(
                log.read_line(&mut line).unwrap() > 0,
                "PHP didn't start: install its CLI"
            );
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
        drop(self.child.stdin.take());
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
        } else if [
            "Unexpected token",
            "Unknown engine",
            "is not a valid selector",
            "is not a valid XPath",
            "engine expects",
            "Malformed selector",
            "JSON.parse",
            "Malformed attribute selector",
            "Error while parsing",
            "Unexpected end of selector",
            "Unsupported token",
            "attribute is only supported for roles",
            "Unknown attribute",
            "selector cannot be first",
            "Selector cannot start with",
            "Selector cannot end with",
            "not allowed inside composite locators",
            "must be one of",
        ]
        .iter()
        .any(|part| has(part))
        {
            Kind::Selector
        } else if has("Unknown key")
            || has("Element is not")
            || has("cannot be filled")
            || has("Cannot type text")
            || has("Not a checkbox")
            || has("Malformed value")
            || has("did not change its state")
            || matches!(error, pw::Error::Io(_) | pw::Error::ElementNotFound(_))
            || has("single file")
            || has("Node is not an HTMLInputElement")
            || has("Node is not an HTMLElement")
            || has("Node is not an <input>")
            || has("requires passing a path to a directory")
            || has("not attached to the DOM")
            || has("Failed to read CSS file")
            || has("<iframe> was expected")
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
    /// The files that it uploads, which go with it.
    files: OnceCell<tempfile::TempDir>,
    /// The dialogs that Playwright told of.
    dialogs: dialogs::Heard,
    /// How long the steps of each name took.
    pub steps: RefCell<Vec<(&'static str, Duration)>>,
}

/// Runs a Playwright call where the crate runs it, and times the step.
macro_rules! step {
    ($self:ident, $name:literal, |$page:ident| $playwright:expr, |$tab:ident| $direct:expr) => {
        step!($self, $name, |$page| $playwright, |$tab| $direct, |$tab| {
            $direct
        })
    };
    ($self:ident, $name:literal, |$page:ident| $playwright:expr, |$tab:ident| $direct:expr, |$bareweb:pat_param| $other:expr) => {{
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
            Driver::Bareweb($bareweb) => $other,
        };
        $self.steps.borrow_mut().push(($name, started.elapsed()));
        result
    }};
}

// Resolves once `test` holds: looks again at each change of the document, as the direct engine does.
const WAIT_IN_PAGE: &str = r"([selector, text, not, timeout]) => new Promise(resolve => {
  const space = /[\t-\r \x85\xa0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+/;
  const normalize = text => text.split(space).filter(Boolean).join(' ');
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
            files: OnceCell::new(),
            dialogs: dialogs::Heard::default(),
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
        let url = if path.contains("://") || path.starts_with("about:") {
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
    pub async fn select(&self, selector: &str, choices: &[&str]) -> Step {
        // The options, in their order, that have a choice as their value or their label.
        const MATCHES: &str = r"(element, choices) => {
            const select = element.control || element;
            const normalize = text => text.replace(/[\u200b\u00ad]/g, '').trim().replace(/\s+/g, ' ');
            const matches = [];
            for (const option of select.options) {
                const label = normalize(option.label), before = choices.length;
                const byValue = choices.includes(option.value);
                choices = choices.filter(choice => choice !== option.value && normalize(choice) !== label);
                if (choices.length === before) continue;
                matches.push([byValue, byValue ? option.value : option.label]);
                if (!select.multiple) return matches;
            }
            return choices.length ? null : matches;
        }";
        let target = selector.to_owned();
        let wanted: Vec<String> = choices.iter().map(ToString::to_string).collect();
        let limit = self.limits.action;
        step!(
            self,
            "select",
            |page| {
                use pw::protocol::SelectOption;
                let field = page.locator(target);
                let deadline = Instant::now() + limit;
                loop {
                    let matches: Option<Vec<(bool, String)>> =
                        field.evaluate(MATCHES, Some(&wanted)).await?;
                    if let Some(matches) = matches {
                        let options: Vec<_> = matches
                            .into_iter()
                            .map(|(by_value, found)| {
                                if by_value {
                                    SelectOption::Value(found)
                                } else {
                                    SelectOption::Label(found)
                                }
                            })
                            .collect();
                        let selected = field.select_option_multiple(&options, None).await;
                        break Ok(selected.map(drop)?);
                    }
                    if Instant::now() >= deadline {
                        break Err(pw::Error::Timeout("did not find some options".into()).into());
                    }
                    tokio::time::sleep(POLL_INTERVAL).await;
                }
            },
            |tab| Ok(tab.select(selector, choices).await.map(drop)?)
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

    /// The tree of roles, with `[ref]` where each engine has a number of its own.
    pub async fn tree(&self) -> Step<String> {
        let tree: Step<String> = step!(
            self,
            "read",
            |page| {
                let options = pw::protocol::AriaSnapshotOptions::default()
                    .mode(pw::protocol::AriaSnapshotMode::Ai);
                Ok(page.locator("body").aria_snapshot(options).await?)
            },
            |tab| Ok(tab.tree().await?),
            |_| bareweb::unsupported("the tree of a page")
        );
        let refs = laravel_browser::Regex::new(r"\[ref=e\d+\]").unwrap();
        Ok(refs.replace_all(&tree?, "[ref]").into_owned())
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

    /// The operations that `differences` alone uses, by the name of its step.
    pub async fn operate(&self, verb: &str, target: &str) -> Step<String> {
        let (step, to) = (verb.to_owned(), target.to_owned());
        let none = String::new;
        if let ("init", Driver::Direct(context)) = (verb, &*self.driver) {
            return Ok(context.add_init_script(target).await.map(|()| none())?);
        }
        if verb == "errors" {
            if let Driver::Playwright { page, .. } = &*self.driver {
                wait_for_errors(page).await;
            }
            return Ok(self.page_errors().join(", "));
        }
        // A step on the session that must fail, and lets the case go on.
        if verb == "refused" {
            let (verb, target) = target.split_once(' ').unwrap();
            let refused = self.session(verb, target).await.is_err();
            return Ok(if refused { "refused" } else { "taken" }.into());
        }
        let limit = self.limits.assertion;
        let action = self.limits.action;
        let url = format!("{}{target}", self.base);
        let (field, files) = if verb == "attach" {
            self.upload(target)
        } else {
            (String::new(), Vec::new())
        };
        let style = target.split_once('|').filter(|_| verb == "style");
        let style = style.map(|(kind, given)| match kind {
            "path" => (kind, self.upload(&format!("|{given}")).1[0].clone()),
            _ => (kind, given.into()),
        });
        let sheet = style.clone().map(|(kind, given)| (kind.to_owned(), given));
        let (into, given) = (field.clone(), files.clone());
        let heard = self.dialogs.clone();
        let home = self.base.clone();
        step!(
            self,
            "operate",
            |page| {
                use pw::protocol::{
                    Animations, Caret, ClickOptions, KeyboardModifier, MouseButton, Scale,
                    ScreenshotOptions,
                };
                let locator = page.locator(to.as_str());
                let click = ClickOptions::builder();
                Ok(match step.as_str() {
                    "hover" => locator.hover(None).await.map(|()| none())?,
                    "focus" => locator.focus().await.map(|()| none())?,
                    "double" => locator.dblclick(None).await.map(|()| none())?,
                    "right" => {
                        let click = click.button(MouseButton::Right).build();
                        locator.click(click).await.map(|()| none())?
                    }
                    "shift-click" => {
                        let click = click.modifiers(vec![KeyboardModifier::Shift]).build();
                        locator.click(click).await.map(|()| none())?
                    }
                    "force" => {
                        let click = click.force(true).build();
                        locator.click(click).await.map(|()| none())?
                    }
                    "back" => page.go_back(None).await.map(|_| none())?,
                    "forward" => page.go_forward(None).await.map(|_| none())?,
                    "reload" => page.reload(None).await.map(|_| none())?,
                    "resize" => {
                        let (width, height) = size(&to);
                        let size = pw::protocol::Viewport { width, height };
                        page.set_viewport_size(size).await.map(|()| none())?
                    }
                    "navigation-limit" => {
                        let limit = to.parse().unwrap();
                        page.set_default_navigation_timeout(limit).await;
                        none()
                    }
                    "go-commit" | "go-idle" => {
                        use pw::protocol::WaitUntil;
                        let options = pw::protocol::GotoOptions::new();
                        let options = options.wait_until(if step == "go-idle" {
                            WaitUntil::NetworkIdle
                        } else {
                            WaitUntil::Commit
                        });
                        page.goto(&url, Some(options)).await.map(|_| none())?
                    }
                    "assert-value" | "assert-count" | "assert-checked" | "assert-unchecked"
                    | "assert-enabled" | "assert-disabled" => {
                        let (target, value) = to.split_once('|').unwrap_or((&to, ""));
                        let check = expect(page.locator(target))
                            .with_timeout(limit)
                            .with_poll_interval(POLL_INTERVAL);
                        match step.as_str() {
                            "assert-value" => check.to_have_value(value).await,
                            "assert-count" => check.to_have_count(value.parse().unwrap()).await,
                            "assert-checked" => check.to_be_checked().await,
                            "assert-unchecked" => check.not().to_be_checked().await,
                            "assert-enabled" => check.to_be_enabled().await,
                            _ => check.to_be_disabled().await,
                        }
                        .map(|()| none())?
                    }
                    "type-slowly" => {
                        let (target, text) = to.split_once('|').unwrap();
                        let pause = pw::protocol::PressSequentiallyOptions::builder().delay(20.0);
                        page.locator(target)
                            .press_sequentially(text, pause.build())
                            .await
                            .map(|()| none())?
                    }
                    "read-enabled" => locator.is_enabled().await?.to_string(),
                    "read-focused" => locator.is_focused().await?.to_string(),
                    "read-texts" => format!("{:?}", locator.all_inner_texts().await?),
                    "read-content" => locator.text_content().await?.unwrap_or_default(),
                    "read-html" => locator.inner_html().await?,
                    "by-text" => page.get_by_text(&to, false).count().await?.to_string(),
                    "by-exact-text" => page.get_by_text(&to, true).count().await?.to_string(),
                    "attach" => {
                        let files: Vec<_> = given.iter().collect();
                        let field = page.locator(into);
                        match files[..] {
                            [file] => field.set_input_files(file, None).await,
                            _ => field.set_input_files_multiple(&files, None).await,
                        }
                        .map(|()| none())?
                    }
                    "scroll" => locator
                        .scroll_into_view_if_needed()
                        .await
                        .map(|()| none())?,
                    "box" => match locator.bounding_box().await? {
                        Some(at) => format!("{} {} {} {}", at.x, at.y, at.width, at.height),
                        None => "none".into(),
                    },
                    "state" => {
                        let (target, state) = to.split_once('|').unwrap();
                        let element = page.main_frame().await?.query_selector(target).await?;
                        let missing = || pw::Error::ElementNotFound(target.to_owned());
                        element
                            .ok_or_else(missing)?
                            .wait_for_element_state(state, Some(1000.0))
                            .await
                            .map(|()| none())?
                    }
                    "init" => {
                        let context = page.context()?;
                        context.add_init_script(&to).await.map(|()| none())?
                    }
                    "picture-of" => fingerprint(&locator.screenshot(None).await?),
                    "jpeg-of" => {
                        let (target, quality) = to.split_once('|').unwrap();
                        let options = ScreenshotOptions::builder()
                            .screenshot_type(pw::protocol::ScreenshotType::Jpeg)
                            .quality(quality.parse().unwrap())
                            .build();
                        hashed(&page.locator(target).screenshot(options).await?)
                    }
                    "wait-for" => {
                        use pw::protocol::{WaitForOptions, WaitForState as S};
                        let (target, state, strict) = presence(&to);
                        let state = match state {
                            "attached" => S::Attached,
                            "detached" => S::Detached,
                            "visible" => S::Visible,
                            _ => S::Hidden,
                        };
                        let mut locator = page.locator(target);
                        if !strict {
                            locator = locator.first();
                        }
                        let options = WaitForOptions::builder().state(state).build();
                        locator.wait_for(options).await.map(|()| none())?
                    }
                    "any-visible" => {
                        let mut is_visible = false;
                        for at in 0..locator.count().await?.min(100) {
                            is_visible |= locator.nth(at as i32).is_visible().await?;
                        }
                        is_visible.to_string()
                    }
                    "viewport" => {
                        let (width, height) = size(&to);
                        let size = pw::protocol::Viewport { width, height };
                        page.set_viewport_size(size).await.map(|()| none())?
                    }
                    "wait-function" => page.wait_for_function(&to, None).await.map(|_| none())?,
                    "wait-url" => {
                        let options = pw::protocol::GotoOptions::new()
                            .timeout(action)
                            .wait_until(pw::protocol::WaitUntil::Load);
                        page.wait_for_url(&format!("**{to}"), Some(options))
                            .await
                            .map(|()| none())?
                    }
                    "set-content" => {
                        let options = pw::protocol::GotoOptions::new().timeout(action);
                        let written = page.set_content(&to, Some(options)).await;
                        written.map(|()| none())?
                    }
                    "style" => {
                        let (kind, given) = sheet.unwrap();
                        let options = pw::protocol::AddStyleTagOptions::builder();
                        let given = given.to_str().unwrap();
                        let options = match kind.as_str() {
                            "content" => options.content(given),
                            "url" => options.url(given),
                            _ => options.path(given),
                        };
                        page.add_style_tag(options.build()).await.map(|_| none())?
                    }
                    "popup" => popups::playwright(&page, &to, action)
                        .await?
                        .replace(&home, ""),
                    "count-of" => locator.count().await?.to_string(),
                    "answer" => heard.click(&page, &to, action).await?,
                    "dialogs" => format!("{:?}", heard.all()),
                    "hold" => page.keyboard().down(&to).await.map(|()| none())?,
                    "release" => page.keyboard().up(&to).await.map(|()| none())?,
                    "drag" => {
                        let (from, to) = to.split_once('|').unwrap();
                        let to = page.locator(to);
                        page.locator(from)
                            .drag_to(&to, None)
                            .await
                            .map(|()| none())?
                    }
                    "page-title" => page.title().await?,
                    "page-source" => page.content().await?,
                    "editable" => locator.is_editable().await?.to_string(),
                    "all-contents" => locator.all_text_contents().await?.join("|"),
                    "offline" => {
                        let context = page.context()?;
                        context.set_offline(to == "true").await.map(|()| none())?
                    }
                    "picture" => fingerprint(
                        &page
                            .screenshot(
                                ScreenshotOptions::builder()
                                    .full_page(to == "full")
                                    .scale(Scale::Css)
                                    .caret(Caret::Hide)
                                    .animations(Animations::Disabled)
                                    .build(),
                            )
                            .await?,
                    ),
                    _ => panic!("no step {step}"),
                })
            },
            |tab| {
                use direct::{Button, Click};
                let mut click = Click::default();
                let by_text = |exact| {
                    let flag = if exact { 's' } else { 'i' };
                    format!("internal:text={}{flag}", Value::from(target))
                };
                Ok(match verb {
                    "hover" => tab.hover(target).await.map(|()| none())?,
                    "focus" => tab.focus(target).await.map(|()| none())?,
                    "double" | "right" | "shift-click" | "force" => {
                        match verb {
                            "double" => click.count = 2,
                            "right" => click.button = Button::Right,
                            "shift-click" => click.modifiers.push("Shift"),
                            _ => click.force = true,
                        }
                        tab.click_with(target, &click).await.map(|()| none())?
                    }
                    "resize" => {
                        let (width, height) = size(target);
                        tab.resize(width, height, 1.0).await.map(|()| none())?
                    }
                    "back" => tab.back().await.map(|()| none())?,
                    "navigation-limit" => {
                        let limit = target.parse().unwrap();
                        tab.set_navigation_timeout(Duration::from_millis(limit));
                        none()
                    }
                    "forward" => tab.forward().await.map(|()| none())?,
                    "reload" => tab.reload().await.map(|()| none())?,
                    "go-commit" | "go-idle" => {
                        let ready = if verb == "go-idle" {
                            direct::Ready::NetworkIdle
                        } else {
                            direct::Ready::Commit
                        };
                        tab.goto_until(&url, ready, self.limits.action)
                            .await
                            .map(|()| none())?
                    }
                    "assert-value" => {
                        let (target, value) = target.split_once('|').unwrap();
                        tab.assert_value(target, value).await.map(|()| none())?
                    }
                    "assert-count" => {
                        let (target, count) = target.split_once('|').unwrap();
                        let count = count.parse().unwrap();
                        tab.assert_count(target, count).await.map(|()| none())?
                    }
                    "assert-checked" | "assert-unchecked" => tab
                        .assert_checked(target, verb == "assert-checked")
                        .await
                        .map(|()| none())?,
                    "assert-enabled" | "assert-disabled" => tab
                        .assert_enabled(target, verb == "assert-enabled")
                        .await
                        .map(|()| none())?,
                    "type-slowly" => {
                        let (target, text) = target.split_once('|').unwrap();
                        tab.type_slowly(target, text, Duration::from_millis(20))
                            .await
                            .map(|()| none())?
                    }
                    "read-enabled" => tab.is_enabled(target).await?.to_string(),
                    "read-focused" => tab.is_focused(target).await?.to_string(),
                    "read-texts" => format!("{:?}", tab.texts(target).await?),
                    "read-content" => tab.text_content(target).await?,
                    "read-html" => tab.inner_html(target).await?,
                    "by-text" => tab.count(&by_text(false)).await?.to_string(),
                    "by-exact-text" => tab.count(&by_text(true)).await?.to_string(),
                    "attach" => tab.set_input_files(&field, &files).await.map(|()| none())?,
                    "scroll" => tab.scroll_into_view(target).await.map(|()| none())?,
                    "box" => match tab.bounding_box(target).await? {
                        Some(at) => format!("{} {} {} {}", at.x, at.y, at.width, at.height),
                        None => "none".into(),
                    },
                    "state" => {
                        use direct::State as S;
                        let (target, state) = target.split_once('|').unwrap();
                        let state = match state {
                            "visible" => S::Visible,
                            "hidden" => S::Hidden,
                            "stable" => S::Stable,
                            "enabled" => S::Enabled,
                            "disabled" => S::Disabled,
                            _ => S::Editable,
                        };
                        tab.wait_for_state(target, state).await.map(|()| none())?
                    }
                    "picture-of" => fingerprint(&tab.screenshot_element(target).await?),
                    "jpeg-of" => {
                        let (target, quality) = target.split_once('|').unwrap();
                        hashed(&tab.jpeg_element(target, quality.parse().unwrap()).await?)
                    }
                    "wait-for" => {
                        use direct::Presence as P;
                        let (target, state, strict) = presence(target);
                        let state = match state {
                            "attached" => P::Attached,
                            "detached" => P::Detached,
                            "visible" => P::Visible,
                            _ => P::Hidden,
                        };
                        tab.wait_for(target, state, strict).await.map(|()| none())?
                    }
                    "any-visible" => tab.is_any_visible(target).await?.to_string(),
                    "viewport" => {
                        let (width, height) = size(target);
                        tab.set_viewport(width, height).await.map(|()| none())?
                    }
                    "wait-function" => tab.wait_for_function(target).await.map(|()| none())?,
                    "wait-url" => {
                        (tab.wait_for_url(|url| url.ends_with(target)).await).map(|()| none())?
                    }
                    "set-content" => tab.set_content(target).await.map(|()| none())?,
                    "style" => {
                        let (kind, given) = style.unwrap();
                        let text = given.to_str().unwrap().to_owned();
                        let style = match kind {
                            "content" => direct::StyleTag::Content(text),
                            "url" => direct::StyleTag::Url(text),
                            _ => direct::StyleTag::Path(given),
                        };
                        tab.add_style_tag(&style).await.map(|()| none())?
                    }
                    "popup" => popups::direct(tab, target).await?.replace(&self.base, ""),
                    "count-of" => tab.count(target).await?.to_string(),
                    "answer" => dialogs::direct(tab, target).await?,
                    "dialogs" => {
                        let all: Vec<_> = tab.dialogs().iter().map(dialogs::shown).collect();
                        format!("{all:?}")
                    }
                    "hold" => tab.hold_key(target).await.map(|()| none())?,
                    "release" => tab.release_key(target).await.map(|()| none())?,
                    "drag" => {
                        let (from, to) = target.split_once('|').unwrap();
                        tab.drag(from, to).await.map(|()| none())?
                    }
                    "page-title" => tab.title().await?,
                    "page-source" => tab.content().await?,
                    "editable" => tab.is_editable(target).await?.to_string(),
                    "all-contents" => tab.text_contents(target).await?.join("|"),
                    "offline" => tab.set_offline(target == "true").await.map(|()| none())?,
                    "picture" => fingerprint(&tab.still_screenshot(target == "full").await?),
                    _ => panic!("no step {verb}"),
                })
            },
            |_| bareweb::unsupported(verb)
        )
    }

    /// A field and the files for it, from `field|one, other`. They are in a folder with some files.
    fn upload(&self, step: &str) -> (String, Vec<std::path::PathBuf>) {
        let folder = self.files.get_or_init(|| {
            let folder = tempfile::tempdir().unwrap();
            for (name, content) in [
                ("a.txt", "first"),
                ("hides.css", "#a { display: none }"),
                ("b.csv", "1,2"),
                ("empty.json", ""),
                ("Dos ñ.PDF", "%PDF"),
                ("page.xml", "<a/>"),
                ("notes.yaml", "a: 1"),
                ("run.log", "log"),
                ("photo.jpeg", "x"),
                ("sheet.xlsx", "x"),
                ("voice.m4a", "x"),
                ("odd.zzzz", "x"),
                ("none", "x"),
            ] {
                std::fs::write(folder.path().join(name), content).unwrap();
            }
            std::fs::write(folder.path().join("large.bin"), vec![7; 3 << 20]).unwrap();
            std::fs::create_dir(folder.path().join("folder")).unwrap();
            folder
        });
        let (field, files) = step.split_once('|').unwrap();
        let files = files.split(", ").filter(|name| !name.is_empty());
        let files = files.map(|name| folder.path().join(name)).collect();
        (field.to_owned(), files)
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

    /// The operations on the session of the context, by the name of its step. `@` is the server.
    pub async fn session(&self, verb: &str, target: &str) -> Step<String> {
        let (target, base) = (target.to_owned(), self.base.clone());
        let read = match &*self.driver {
            Driver::Playwright { context, .. } => {
                let (context, verb) = (context.clone(), verb.to_owned());
                laravel_browser::run(async move {
                    sessions::playwright(&context, &verb, &target, &base).await
                })
                .await?
            }
            Driver::Direct(context) => sessions::direct(context, verb, &target, &base).await?,
            Driver::Bareweb(_) => bareweb::unsupported(verb)?,
        };
        Ok(read.replace(&self.base, "@"))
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

/// Runs each case on both engines, and fails with those that end otherwise than `different` says.
pub async fn compare(cases: &[differences::Case], different: &[(&str, &str, &str)]) {
    use differences::{RACES, run};
    use futures_util::StreamExt as _;

    let server = Server::start(4);
    let server = &server;
    let only = std::env::var("ENGINES_ONLY").unwrap_or_default();
    let cases = cases.iter().filter(|(name, ..)| name.contains(&only));
    let outcomes: Vec<_> = futures_util::stream::iter(cases)
        .map(|case| async move {
            let playwright = run(Engine::Playwright, server, case).await;
            let direct = run(Engine::Direct, server, case).await;
            if case.0 == "console after loading" {
                return (
                    case.0,
                    String::new(),
                    if direct == "2 []" {
                        String::new()
                    } else {
                        direct
                    },
                );
            }
            if RACES.contains(&case.0) {
                let steps = |outcome: String| outcome.split('[').next().unwrap().trim().to_owned();
                return (case.0, steps(playwright), steps(direct));
            }
            (case.0, playwright, direct)
        })
        .buffered(4)
        .collect()
        .await;
    let mut unexpected = Vec::new();
    for (name, playwright, direct) in &outcomes {
        if std::env::var_os("ENGINES_PRINT").is_some() {
            println!("{name} | {playwright} | {direct}");
        }
        let known = different.iter().find(|(known, ..)| known == name);
        let is_expected = if *name == "replaced all the time" {
            // On a slow machine Playwright may never see the button still. The direct engine has to click.
            direct.is_empty() && ["", "Timeout"].contains(&playwright.as_str())
        } else {
            known.map_or(playwright == direct, |(_, one, other)| {
                playwright == one && direct == other
            })
        };
        if !is_expected {
            unexpected.push(format!(
                "{name}: Playwright {playwright:?}, direct {direct:?}"
            ));
        }
    }
    assert!(unexpected.is_empty(), "{unexpected:#?}");
}

/// The errors of a page can come after the answer to the step that made them on Playwright. The direct engine gets
/// no time, because there they come before it.
pub async fn wait_for_errors(page: &pw::protocol::Page) {
    let deadline = Instant::now() + Duration::from_secs(1);
    while page.page_errors().is_empty() && Instant::now() < deadline {
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// `800x600`
fn size(step: &str) -> (u32, u32) {
    let (width, height) = step.split_once('x').unwrap();
    (width.parse().unwrap(), height.parse().unwrap())
}

/// An element, the state to wait for, and whether two are an error: `selector|state|strict`.
fn presence(step: &str) -> (&str, &str, bool) {
    let mut parts = step.split('|');
    let (target, state) = (parts.next().unwrap(), parts.next().unwrap());
    (target, state, parts.next() == Some("strict"))
}

/// The size of a PNG and a hash of all of it.
fn fingerprint(png: &[u8]) -> String {
    let side = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    format!("{}x{} {}", side(16), side(20), hashed(png))
}

fn hashed(picture: &[u8]) -> String {
    use std::hash::{DefaultHasher, Hash as _, Hasher as _};
    let mut hasher = DefaultHasher::new();
    picture.hash(&mut hasher);
    format!("{:x}", hasher.finish())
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
