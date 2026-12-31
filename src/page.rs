use std::time::{Duration, Instant};

use playwright_rs::protocol::locator::{AriaRole, GetByRoleOptions};
use playwright_rs::server::channel_owner::ChannelOwner;
use playwright_rs::{Error, expect};
use serde_json::{Value, json};

use crate::driver;

const ASSERTION_TIMEOUT: Duration = Duration::from_secs(5);
/// How often an assertion looks at the page again. Playwright's client waits 100 ms, which
/// adds up over the assertions of a test.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Something a page wrote to its console, as [`Page::console_messages`] returns it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConsoleMessage {
    /// Its type, such as `log`, `error` or `warning`.
    pub kind: String,
    /// Its text.
    pub text: String,
}

/// A page of the frontend. Actions and assertions wait, as Playwright's do, until the element
/// can take the action or the page shows what's expected, then fail with the page's URL.
#[derive(Debug, Clone)]
pub struct Page {
    page: playwright_rs::protocol::Page,
    base_url: String,
}

impl Page {
    pub(crate) const fn new(page: playwright_rs::protocol::Page, base_url: String) -> Self {
        Self { page, base_url }
    }

    /// Go to `path` on this test's lane of the frontend, or to a whole `http://` or `https://` URL. After one of
    /// another host, a path is of the frontend again.
    ///
    /// # Panics
    ///
    /// Panics when the page doesn't load.
    pub async fn visit(&self, path: &str) -> &Self {
        let page = self.page.clone();
        let is_whole = path.starts_with("http://") || path.starts_with("https://");
        let base = if is_whole { "" } else { &self.base_url };
        let url = format!("{base}{path}");
        let target = url.clone();
        self.check(
            "visit",
            &url,
            driver::run(async move { page.goto(&target, None).await.map(drop) }).await,
        );
        self
    }

    /// Click the element `selector` matches, such as `#save` or `text=Save`.
    ///
    /// # Panics
    ///
    /// Panics when the element never becomes clickable.
    pub async fn click(&self, selector: &str) -> &Self {
        let page = self.page.clone();
        let target = selector.to_owned();
        let result = driver::run(async move { page.locator(target).click(None).await }).await;
        self.check("click", selector, result);
        self
    }

    /// Click the button or link whose accessible name contains `text`.
    ///
    /// # Panics
    ///
    /// Panics when no such element becomes clickable.
    pub async fn press(&self, text: &str) -> &Self {
        let page = self.page.clone();
        let target = text.to_owned();
        let result = driver::run(async move {
            let named = || {
                let mut options = GetByRoleOptions::default();
                options.name = Some(target.clone());
                Some(options)
            };
            page.get_by_role(AriaRole::Button, named())
                .or_(&page.get_by_role(AriaRole::Link, named()))
                .click(None)
                .await
        })
        .await;
        self.check("press", text, result);
        self
    }

    /// Type `value` into the field `selector` matches, replacing its content.
    ///
    /// # Panics
    ///
    /// Panics when the field never becomes editable.
    pub async fn fill(&self, selector: &str, value: &str) -> &Self {
        let page = self.page.clone();
        let (target, value) = (selector.to_owned(), value.to_owned());
        let result =
            driver::run(async move { page.locator(target).fill(&value, None).await }).await;
        self.check("fill", selector, result);
        self
    }

    /// Wait until the page shows `text`.
    ///
    /// # Panics
    ///
    /// Panics when the page doesn't show it within five seconds.
    pub async fn assert_see(&self, text: &str) -> &Self {
        let page = self.page.clone();
        let expected = text.to_owned();
        let result = driver::run(async move {
            expect(page.locator("body"))
                .with_timeout(ASSERTION_TIMEOUT)
                .with_poll_interval(POLL_INTERVAL)
                .to_contain_text(&expected)
                .await
        })
        .await;
        self.check("assert_see", text, result);
        self
    }

    /// Wait until the page no longer shows `text`.
    ///
    /// # Panics
    ///
    /// Panics when the page still shows it after five seconds.
    pub async fn assert_dont_see(&self, text: &str) -> &Self {
        let page = self.page.clone();
        let expected = text.to_owned();
        let result = driver::run(async move {
            expect(page.locator("body"))
                .with_timeout(ASSERTION_TIMEOUT)
                .with_poll_interval(POLL_INTERVAL)
                .not()
                .to_contain_text(&expected)
                .await
        })
        .await;
        self.check("assert_dont_see", text, result);
        self
    }

    /// Wait until the page's path, without the query string, is `path`.
    ///
    /// # Panics
    ///
    /// Panics when the page doesn't reach it within five seconds.
    pub async fn assert_path(&self, path: &str) -> &Self {
        let page = self.page.clone();
        let expected = path.to_owned();
        let result = driver::run(async move {
            // `expect_page` has no setting for its interval. `Page::url` reads what the
            // navigation events left here, without asking the browser.
            let deadline = Instant::now() + ASSERTION_TIMEOUT;
            loop {
                let url = page.url();
                if is_at(&url, &expected) {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err(Error::AssertionTimeout(format!(
                        "Expected page path to be '{expected}', but the URL was '{url}' after {ASSERTION_TIMEOUT:?}"
                    )));
                }
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        })
        .await;
        self.check("assert_path", path, result);
        self
    }

    /// The text of the element `selector` matches.
    ///
    /// # Panics
    ///
    /// Panics when no element matches.
    pub async fn text(&self, selector: &str) -> String {
        let page = self.page.clone();
        let target = selector.to_owned();
        let result = driver::run(async move { page.locator(target).inner_text().await }).await;
        match result {
            Ok(text) => text,
            Err(error) => self.fail("text", selector, &error),
        }
    }

    /// What the page wrote to its console, in order: all of it until its last navigation or script
    /// of the test ended, though Playwright keeps only the last 200 messages.
    ///
    /// `playwright().console_messages()` can miss the latest ones and mix up their order:
    /// playwright-rs handles each event in a task of its own, which can end after the navigation.
    /// This asks Playwright's driver, which wrote them down before it answered that navigation.
    ///
    /// # Panics
    ///
    /// Panics when the page is closed.
    pub async fn console_messages(&self) -> Vec<ConsoleMessage> {
        let text =
            |message: &Value, key: &str| message[key].as_str().unwrap_or_default().to_owned();
        self.recorded("consoleMessages", "messages")
            .await
            .iter()
            .map(|message| ConsoleMessage {
                kind: text(message, "type"),
                text: text(message, "text"),
            })
            .collect()
    }

    /// The message of each uncaught error of the page, read as [`Page::console_messages`] does.
    ///
    /// # Panics
    ///
    /// Panics when the page is closed.
    pub async fn page_errors(&self) -> Vec<String> {
        self.recorded("pageErrors", "errors")
            .await
            .iter()
            .map(|error| match error["error"]["message"].as_str() {
                Some(message) => message.to_owned(),
                // Not an `Error`: what was thrown, as the protocol writes it.
                None => error["value"].to_string(),
            })
            .collect()
    }

    /// A list that the driver keeps for this page.
    async fn recorded(&self, method: &'static str, list: &str) -> Vec<Value> {
        let page = self.page.clone();
        let result = driver::run(async move {
            page.channel()
                .send::<_, Value>(method, json!({ "filter": "all" }))
                .await
        })
        .await;
        match result {
            Ok(mut reply) => match reply[list].take() {
                Value::Array(items) => items,
                other => self.fail(
                    method,
                    list,
                    &Error::ProtocolError(format!("expected a list, not {other}")),
                ),
            },
            Err(error) => self.fail(method, list, &error),
        }
    }

    /// The page's current URL.
    pub fn url(&self) -> String {
        self.page.url()
    }

    /// The Playwright page, for anything this API doesn't cover. Await its methods through
    /// [`laravel_browser::run`](crate::run).
    pub const fn playwright(&self) -> &playwright_rs::protocol::Page {
        &self.page
    }

    fn check(&self, action: &str, target: &str, result: playwright_rs::Result<()>) {
        if let Err(error) = result {
            self.fail(action, target, &error);
        }
    }

    fn fail(&self, action: &str, target: &str, error: &playwright_rs::Error) -> ! {
        panic!(
            "{action}({target:?}) failed on {}: {error}",
            self.page.url()
        );
    }
}

/// Whether an HTTP(S) URL is at `path`, whatever query string or fragment follows it.
fn is_at(url: &str, path: &str) -> bool {
    url.strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .and_then(|rest| rest[rest.find('/')?..].strip_prefix(path))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['?', '#']))
}

#[cfg(test)]
mod tests {
    use super::is_at;

    #[test]
    fn a_url_is_at_its_path_whatever_follows_it() {
        for url in [
            "http://app-w1.localhost:3101/login",
            "https://localhost/login?next=/home#top",
            "http://localhost/login#a?b",
        ] {
            assert!(is_at(url, "/login"), "{url}");
        }
        assert!(is_at("http://localhost/", "/"));
        assert!(is_at("http://localhost/a.b?tab=1&x=2", "/a.b"));
        assert!(is_at("http://localhost/posts?tab=1", "/posts?tab=1"));
    }

    #[test]
    fn a_url_is_not_at_another_path() {
        for url in [
            "http://localhost/",
            "http://localhost/login/",
            "http://localhost/logins",
            "http://localhost/en/login",
            "http://localhost/home?next=/login",
            "about:blank",
        ] {
            assert!(!is_at(url, "/login"), "{url}");
        }
    }
}
