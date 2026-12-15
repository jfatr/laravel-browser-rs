use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use laravel::Application;
use playwright_rs::protocol::BrowserContext;

use crate::{Frontend, Page, TestServer, coverage, driver, lane};

/// Browse a [`Frontend`] against the test's own application.
pub trait BrowsesFrontend {
    /// Serve the application for this test, start the frontend and the bridge once for the
    /// process, and open a browser context of the test's own: no cookies or storage from other
    /// tests.
    ///
    /// ```no_run
    /// # use std::sync::LazyLock;
    /// # use laravel::testing::prelude::*;
    /// # use laravel_browser::{BrowsesFrontend, Frontend};
    /// # static FRONTEND: LazyLock<Frontend> = LazyLock::new(|| Frontend::new("../frontend", 3101));
    /// #[laravel::test]
    /// async fn the_dashboard_greets_the_user(app: Application) {
    ///     let browser = app.browse(&FRONTEND).await;
    ///
    ///     browser.visit("/dashboard").await.assert_see("Welcome").await;
    /// }
    /// ```
    ///
    /// # Panics
    ///
    /// Panics when the frontend, the bridge or the browser can't start, with the frontend's log.
    fn browse(&self, frontend: &'static Frontend) -> impl Future<Output = Browse>;
}

impl BrowsesFrontend for Application {
    async fn browse(&self, frontend: &'static Frontend) -> Browse {
        let server = TestServer::start(self).await;

        if let Err(error) = frontend.ensure(self.config().app.base_path.clone()).await {
            panic!("{error}");
        }

        let headers = HashMap::from([(lane::HEADER.to_owned(), server.port().to_string())]);
        let url = format!(
            "http://{}:{}",
            lane::host(&frontend.subdomain, server.port()),
            frontend.port
        );
        Browse::open(url, server, Some(headers)).await
    }
}

/// One test's browser: its own context, on its own lane of the frontend.
#[derive(Debug)]
pub struct Browse<S = TestServer> {
    base_url: String,
    context: Option<BrowserContext>,
    covered_pages: Arc<Mutex<Vec<coverage::CoveredPage>>>,
    server: S,
}

impl Browse {
    /// Open an isolated context against a running HTTP(S) server without lane headers.
    /// The caller owns the server and must keep it running throughout the test.
    pub async fn connect(base_url: &str) -> Browse<()> {
        Browse::open(Self::normalize_url(base_url), (), None).await
    }

    /// Bind an isolated context to a local test case. Use only with local fixtures.
    pub async fn connect_case(base_url: &str, id: &str) -> Browse<()> {
        let headers = HashMap::from([("x-laravel-test-case".to_owned(), id.to_owned())]);
        Browse::open(Self::normalize_url(base_url), (), Some(headers)).await
    }

    /// Validate a server URL without launching Playwright.
    pub fn normalize_url(base_url: &str) -> String {
        let url = reqwest::Url::parse(base_url).expect("expected an absolute browser URL");
        assert!(
            matches!(url.scheme(), "http" | "https")
                && url.host().is_some()
                && url.query().is_none()
                && url.fragment().is_none()
                && url.username().is_empty()
                && url.password().is_none(),
            "expected an HTTP(S) base URL without credentials, query or fragment"
        );
        url.as_str().trim_end_matches('/').to_owned()
    }

    /// The application's server for this test, to read its URL or take what it reported.
    pub const fn server(&self) -> &TestServer {
        &self.server
    }
}

impl<S> Browse<S> {
    async fn open(base_url: String, server: S, headers: Option<HashMap<String, String>>) -> Self {
        let browser = driver::browser()
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        let context = driver::run(async move {
            let context = browser.new_context().await?;
            if let Some(headers) = headers {
                context.set_extra_http_headers(headers).await?;
            }
            if coverage::enabled() {
                coverage::prepare(&context).await?;
            }
            Ok::<_, playwright_rs::Error>(context)
        })
        .await
        .unwrap_or_else(|error| panic!("couldn't open a browser context: {error}"));

        Self {
            base_url,
            context: Some(context),
            covered_pages: Arc::default(),
            server,
        }
    }
    /// Open `path` of the frontend in a new page, such as `/dashboard`.
    ///
    /// # Panics
    ///
    /// Panics when the page can't open or load.
    pub async fn visit(&self, path: &str) -> Page {
        let context = self
            .context
            .clone()
            .expect("the context is open until the browse drops");
        let (page, covered) = driver::run(async move {
            let page = context.new_page().await?;
            let covered = if coverage::enabled() {
                Some(coverage::start(&context, &page).await?)
            } else {
                None
            };
            Ok::<_, playwright_rs::Error>((page, covered))
        })
        .await
        .unwrap_or_else(|error| panic!("couldn't open a page: {error}"));
        if let Some(covered) = covered {
            self.covered_pages
                .lock()
                .expect("the covered pages lock is never poisoned")
                .push(covered);
        }
        let page = Page::new(page, self.base_url.clone());
        page.visit(path).await;
        page
    }

    /// The frontend's URL for this test's lane, such as `http://app-w52811.localhost:3101`.
    pub fn url(&self) -> &str {
        &self.base_url
    }
}

impl<S> Drop for Browse<S> {
    fn drop(&mut self) {
        let Some(context) = self.context.take() else {
            return;
        };
        if !coverage::enabled() {
            driver::handle().spawn(async move {
                let _ = context.close().await;
            });
            return;
        }
        let pages = std::mem::take(
            &mut *self
                .covered_pages
                .lock()
                .expect("the covered pages lock is never poisoned"),
        );
        let pending = coverage::pending();
        let (done, finished) = std::sync::mpsc::channel();
        driver::handle().spawn(async move {
            coverage::finish(pages, pending).await;
            let _ = context.close().await;
            let _ = done.send(());
        });
        if finished.recv_timeout(COVERAGE_TIMEOUT).is_err() {
            eprintln!(
                "laravel-browser: saving this test's JavaScript coverage took longer than {}s; it is marked incomplete",
                COVERAGE_TIMEOUT.as_secs()
            );
        }
    }
}

const COVERAGE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
