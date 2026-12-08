use std::time::Duration;

use playwright_rs::protocol::locator::{AriaRole, GetByRoleOptions};
use playwright_rs::{expect, expect_page};

use crate::driver;

const ASSERTION_TIMEOUT: Duration = Duration::from_secs(5);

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

    /// Go to `path` on this test's lane of the frontend.
    ///
    /// # Panics
    ///
    /// Panics when the page doesn't load.
    pub async fn visit(&self, path: &str) -> &Self {
        let page = self.page.clone();
        let url = format!("{}{path}", self.base_url);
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
        let pattern = format!("^https?://[^/]+{}([?#].*)?$", escape(path));
        let result = driver::run(async move {
            expect_page(&page)
                .with_timeout(ASSERTION_TIMEOUT)
                .to_have_url_regex(&pattern)
                .await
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

fn escape(path: &str) -> String {
    path.chars()
        .flat_map(|character| {
            let special = ".+*?^$()[]{}|\\".contains(character);
            special
                .then_some('\\')
                .into_iter()
                .chain(std::iter::once(character))
        })
        .collect()
}
