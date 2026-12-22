use std::future::Future;
use std::sync::OnceLock;

use playwright_rs::protocol::{Browser, Playwright};
use tokio::runtime::{Handle, Runtime};
use tokio::sync::OnceCell;
use tokio::task::{JoinError, JoinSet};

use crate::Error;

static RUNTIME: OnceLock<Runtime> = OnceLock::new();
static BROWSER: OnceCell<(Option<Playwright>, Browser)> = OnceCell::const_new();

/// The process's own runtime, which outlives every test's runtime, so the Playwright connection,
/// the bridge and the frontend probe keep running between tests.
pub(crate) fn handle() -> &'static Handle {
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("laravel-browser")
                .enable_all()
                .build()
                .expect("the browser runtime couldn't be created")
        })
        .handle()
}

/// Run `future` on the process's runtime and wait for it from any test's runtime.
pub(crate) async fn run<F>(future: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    finished(handle().spawn(future).await)
}

/// Like [`run`], but `future` ends when nobody waits for it any more.
pub(crate) async fn run_while_awaited<F>(future: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    // Dropping the set ends its task.
    let mut tasks = JoinSet::new();
    tasks.spawn_on(future, handle());
    finished(tasks.join_next().await.expect("the set has a task"))
}

fn finished<T>(joined: Result<T, JoinError>) -> T {
    match joined {
        Ok(output) => output,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(error) => panic!("the browser runtime stopped: {error}"),
    }
}

/// The process's browser, launched on first use and shared by every test.
pub(crate) async fn browser() -> Result<Browser, Error> {
    run(async {
        BROWSER
            .get_or_try_init(|| async {
                if let Some(endpoint) = std::env::var_os(crate::shared::KEY) {
                    let browser = shared_browser(&endpoint.to_string_lossy()).await?;
                    return Ok((None, browser));
                }
                let playwright = Playwright::launch().await.map_err(Error::Browser)?;
                let browser = playwright
                    .chromium()
                    .launch()
                    .await
                    .map_err(Error::Browser)?;
                Ok::<_, Error>((Some(playwright), browser))
            })
            .await
            .map(|(_, browser)| browser.clone())
    })
    .await
}

// Connect directly to the pre-launched browser. BrowserType::connect would
// first require a second, unused Node driver in every test binary.
async fn shared_browser(endpoint: &str) -> Result<Browser, Error> {
    use playwright_rs::server::{
        connection::{Connection, ConnectionExt},
        transport::WebSocketTransport,
    };
    use std::sync::Arc;
    let invalid = || playwright_rs::Error::ProtocolError("shared Chromium unavailable".into());
    if !crate::shared::local_endpoint(endpoint) {
        return Err(invalid().into());
    }
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let (socket, messages) = WebSocketTransport::connect(endpoint, None)
            .await
            .map_err(|_| invalid())?;
        let (tx, rx) = socket.into_parts();
        let connection = Arc::new(Connection::new(tx, rx, messages));
        let reader = connection.clone();
        tokio::spawn(async move {
            reader.run().await;
        });
        let root = connection.initialize_playwright().await?;
        let guid = root.initializer()["preLaunchedBrowser"]["guid"]
            .as_str()
            .ok_or_else(invalid)?;
        connection.get_typed::<Browser>(guid).await
    })
    .await
    .map_err(|_| invalid())?
    .map_err(Error::Browser)
}
