use std::collections::HashMap;

use laravel::Application;
use laravel::testing::TestServer;
use playwright_rs::protocol::BrowserContext;

use crate::bridge::{self, LaneGuard};
use crate::{Frontend, Page, driver, lane};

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
        let server = self.serve_for_test().await;
        let lane = bridge::register(server.port());

        if let Err(error) = frontend.ensure(self.config().app.base_path.clone()).await {
            panic!("{error}");
        }

        let browser = driver::browser()
            .await
            .unwrap_or_else(|error| panic!("{error}"));
        let headers = HashMap::from([(lane::HEADER.to_owned(), server.port().to_string())]);
        let context = driver::run(async move {
            let context = browser.new_context().await?;
            context.set_extra_http_headers(headers).await?;
            Ok::<_, playwright_rs::Error>(context)
        })
        .await
        .unwrap_or_else(|error| panic!("couldn't open a browser context: {error}"));

        Browse {
            base_url: format!(
                "http://{}:{}",
                lane::host(&frontend.subdomain, server.port()),
                frontend.port
            ),
            context: Some(context),
            _lane: lane,
            server,
        }
    }
}

/// One test's browser: its own context, on its own lane of the frontend.
#[derive(Debug)]
pub struct Browse {
    base_url: String,
    context: Option<BrowserContext>,
    _lane: LaneGuard,
    server: TestServer,
}

impl Browse {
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
        let page = driver::run(async move { context.new_page().await })
            .await
            .unwrap_or_else(|error| panic!("couldn't open a page: {error}"));
        let page = Page::new(page, self.base_url.clone());
        page.visit(path).await;
        page
    }

    /// The frontend's URL for this test's lane, such as `http://app-w52811.localhost:3101`.
    pub fn url(&self) -> &str {
        &self.base_url
    }

    /// The application's server for this test, to read its URL or take what it reported.
    pub const fn server(&self) -> &TestServer {
        &self.server
    }
}

impl Drop for Browse {
    fn drop(&mut self) {
        if let Some(context) = self.context.take() {
            driver::handle().spawn(async move {
                let _ = context.close().await;
            });
        }
    }
}
