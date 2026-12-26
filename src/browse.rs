use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use laravel::Application;
use playwright_rs::protocol::{BrowserContext, BrowserContextOptions, ProxySettings};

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

        let ready = frontend.ensure(self.config().app.base_path.clone());

        let headers = HashMap::from([(lane::HEADER.to_owned(), server.port().to_string())]);
        let url = format!(
            "http://{}:{}",
            lane::host(&frontend.subdomain, server.port()),
            frontend.port
        );
        let options = BrowserContextOptions::builder()
            .extra_http_headers(headers)
            .build();
        Browse::open(url, server, options, None, ready).await
    }
}

/// One test's browser: its own context, on its own lane of the frontend.
#[derive(Debug)]
pub struct Browse<S = TestServer> {
    base_url: String,
    context: Option<BrowserContext>,
    covered_pages: Arc<Mutex<Vec<coverage::CoveredPage>>>,
    server: S,
    _case_proxy: Option<CaseProxy>,
}

impl Browse {
    /// Open an isolated context against a running HTTP(S) server without lane headers.
    /// The caller owns the server and must keep it running throughout the test.
    pub async fn connect(base_url: &str) -> Browse<()> {
        Self::connect_with_options(base_url, None, BrowserContextOptions::default()).await
    }

    /// Bind an isolated context to a local test case. Use only with local fixtures.
    pub async fn connect_case(base_url: &str, id: &str) -> Browse<()> {
        Self::connect_with_options(base_url, Some(id), BrowserContextOptions::default()).await
    }

    /// Apply Playwright settings such as viewport, scale and timezone before
    /// scripts in the first document run. Each call creates a fresh context.
    ///
    /// For local fixtures, passing a case ID routes requests through the same
    /// local proxy as [`Self::connect_case`]. It cannot be combined with a custom proxy.
    pub async fn connect_with_options(
        base_url: &str,
        case_id: Option<&str>,
        mut options: BrowserContextOptions,
    ) -> Browse<()> {
        let url = Self::normalize_url(base_url);
        let proxy = if let Some(id) = case_id {
            assert!(valid_case(id), "invalid case identifier");
            assert!(options.proxy.is_none(), "a case requires its own proxy");
            let proxy = CaseProxy::start(&url, id).await;
            options.proxy = Some(ProxySettings::new(proxy.url.clone()).bypass("<-loopback>"));
            Some(proxy)
        } else {
            None
        };
        Browse::open(url, (), options, proxy, std::future::ready(Ok(()))).await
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
    async fn open(
        base_url: String,
        server: S,
        options: BrowserContextOptions,
        case_proxy: Option<CaseProxy>,
        ready: impl Future<Output = Result<(), crate::Error>>,
    ) -> Self {
        // Chromium can start while the frontend boots. Keep the readiness
        // barrier before creating a context or sending any page requests.
        let browser = match tokio::join!(ready, driver::browser()) {
            (Ok(()), Ok(browser)) => browser,
            (Err(frontend), Err(browser)) => {
                panic!("{frontend}\nBrowser startup also failed: {browser}")
            }
            (Err(error), _) | (_, Err(error)) => panic!("{error}"),
        };
        let context = driver::run(async move {
            let context = browser.new_context_with_options(options).await?;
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
            _case_proxy: case_proxy,
        }
    }
    /// Close this context, saving its coverage first, before releasing its test server.
    ///
    /// It awaits the browser instead of blocking the thread, so a server running on the
    /// caller's own runtime can still answer the source map requests coverage makes.
    pub async fn close(mut self) {
        if let Some(shutdown) = self.shutdown() {
            driver::run(shutdown).await.expect("close browser context");
        }
    }

    /// Takes the context and returns the work that saves its coverage and closes it.
    fn shutdown(
        &mut self,
    ) -> Option<impl Future<Output = Result<(), playwright_rs::Error>> + Send + 'static> {
        let context = self.context.take()?;
        let coverage = coverage::enabled().then(|| {
            let pages = std::mem::take(
                &mut *self
                    .covered_pages
                    .lock()
                    .expect("the covered pages lock is never poisoned"),
            );
            (pages, coverage::pending())
        });
        Some(async move {
            if let Some((pages, pending)) = coverage {
                coverage::finish(pages, pending).await;
            }
            context.close().await
        })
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
        let pages = self
            .covered_pages
            .lock()
            .expect("the covered pages lock is never poisoned")
            .len();
        let Some(shutdown) = self.shutdown() else {
            return;
        };
        if !coverage::enabled() {
            driver::handle().spawn(async move {
                let _ = shutdown.await;
            });
            return;
        }
        // Drop can't await: wait here so the coverage is on disk before the test ends.
        // The shutdown gives up on each page after PAGE_TIMEOUT and reports it; the margin leaves
        // room for closing the context.
        let (done, finished) = std::sync::mpsc::channel();
        driver::handle().spawn(async move {
            let _ = shutdown.await;
            let _ = done.send(());
        });
        let _ = finished.recv_timeout(
            coverage::PAGE_TIMEOUT * u32::try_from(pages).unwrap_or(u32::MAX)
                + std::time::Duration::from_secs(5),
        );
    }
}

/// Whether a pool of servers can know a test by `id`.
pub(crate) fn valid_case(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

// Chromium follows redirects outside Playwright's route handler. A per-context
// loopback listener checks each hop and never places the ID in the browser.
#[derive(Debug)]
struct CaseProxy {
    url: String,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for CaseProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}
/// How long the case proxy waits to connect upstream, and for each next piece of a response.
const CASE_PROXY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

impl CaseProxy {
    async fn start(base: &str, id: &str) -> Self {
        Self::start_with(base, id, CASE_PROXY_TIMEOUT).await
    }

    async fn start_with(base: &str, id: &str, timeout: std::time::Duration) -> Self {
        use axum::{
            Router,
            body::{Body, HttpBody},
            extract::Request,
            http::{StatusCode, header},
            response::{IntoResponse, Response},
        };
        let base = reqwest::Url::parse(base).unwrap();
        assert!(
            base.scheme() == "http"
                && (base.host_str() == Some("localhost")
                    || base.host_str() == Some("[::1]")
                    || base
                        .host_str()
                        .and_then(|s| s.parse::<std::net::Ipv4Addr>().ok())
                        .is_some_and(|ip| ip.is_loopback())),
            "leased cases require loopback HTTP"
        );
        let origin = base.origin();
        let id = id.to_owned();
        driver::run(async move {
            // Bound connecting and each silence, not the whole response: the proxy streams
            // bodies, and a live response (server-sent events, long polls) may run longer.
            let client = crate::loopback::builder()
                .connect_timeout(timeout)
                .read_timeout(timeout)
                .build()
                .expect("a loopback client builds");
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let app = Router::new().fallback(move |request: Request| {
                let client = client.clone();
                let id = id.clone();
                let origin = origin.clone();
                async move {
                    let (mut parts, body) = request.into_parts();
                    let Ok(target) = reqwest::Url::parse(&parts.uri.to_string()) else {
                        return StatusCode::FORBIDDEN.into_response();
                    };
                    if target.origin() != origin
                        || !target.username().is_empty()
                        || target.password().is_some()
                    {
                        return (StatusCode::FORBIDDEN, "Outside test origin").into_response();
                    }
                    for key in [
                        "host",
                        "proxy-connection",
                        "proxy-authorization",
                        "x-laravel-test-case",
                        "connection",
                        "transfer-encoding",
                        "upgrade",
                    ] {
                        parts.headers.remove(key);
                    }
                    let mut req = client
                        .request(parts.method, target)
                        .headers(parts.headers)
                        .header("x-laravel-test-case", id);
                    if !body.is_end_stream() {
                        req = req.body(reqwest::Body::wrap_stream(body.into_data_stream()));
                    }
                    let Ok(res) = req.send().await else {
                        return StatusCode::BAD_GATEWAY.into_response();
                    };
                    let mut headers = res.headers().clone();
                    headers.remove(header::CONNECTION);
                    headers.remove(header::TRANSFER_ENCODING);
                    let status = res.status();
                    let mut response = Response::new(Body::from_stream(res.bytes_stream()));
                    *response.status_mut() = status;
                    *response.headers_mut() = headers;
                    response
                }
            });
            let task = tokio::spawn(async move {
                let _ = axum::serve(listener, app).await;
            });
            Self { url, task }
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::CaseProxy;
    use std::time::Duration;

    #[tokio::test(flavor = "multi_thread")]
    async fn the_case_proxy_keeps_a_response_that_streams_longer_than_its_timeout() {
        use axum::{Router, body::Body, routing::get};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        // Six chunks 200ms apart: 1.2s in all, never 500ms of silence.
        let app = Router::new().route(
            "/",
            get(|| async {
                Body::from_stream(futures_util::stream::unfold(0, |chunk| async move {
                    if chunk == 6 {
                        return None;
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    Some((Ok::<_, std::io::Error>(format!("{chunk}")), chunk + 1))
                }))
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let proxy = CaseProxy::start_with(&url, "case-a", Duration::from_millis(500)).await;
        let client = crate::loopback::builder()
            .proxy(reqwest::Proxy::http(&proxy.url).unwrap())
            .build()
            .unwrap();
        let body = client
            .get(format!("{url}/"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .expect("the whole response arrives");
        assert_eq!(body, "012345");
        server.abort();
    }
}
