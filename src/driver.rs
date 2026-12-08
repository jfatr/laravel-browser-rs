use std::future::Future;
use std::sync::OnceLock;

use playwright_rs::protocol::{Browser, Playwright};
use tokio::runtime::{Handle, Runtime};
use tokio::sync::OnceCell;

use crate::Error;

static RUNTIME: OnceLock<Runtime> = OnceLock::new();
static BROWSER: OnceCell<(Playwright, Browser)> = OnceCell::const_new();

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
    match handle().spawn(future).await {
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
                let playwright = Playwright::launch().await.map_err(Error::Browser)?;
                let browser = playwright
                    .chromium()
                    .launch()
                    .await
                    .map_err(Error::Browser)?;
                Ok::<_, Error>((playwright, browser))
            })
            .await
            .map(|(_, browser)| browser.clone())
    })
    .await
}
