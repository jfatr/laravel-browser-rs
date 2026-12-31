use std::future::Future;
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};

use playwright_rs::protocol::{Browser, Playwright};
use playwright_rs::server::connection::{Connection, ConnectionExt};
use playwright_rs::server::transport::PipeTransport;
use tokio::io::AsyncReadExt;
use tokio::process::Child;
use tokio::runtime::{Handle, Runtime};
use tokio::sync::OnceCell;
use tokio::task::{JoinError, JoinSet};

use crate::Error;

static RUNTIME: OnceLock<Runtime> = OnceLock::new();
/// The driver's process, when this process has one of its own, and its browser.
static BROWSER: OnceCell<(Option<(Child, Playwright)>, Browser)> = OnceCell::const_new();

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
                let (process, playwright) = launch_driver().await?;
                let browser = playwright.chromium().launch().await?;
                Ok::<_, Error>((Some((process, playwright)), browser))
            })
            .await
            .map(|(_, browser)| browser.clone())
    })
    .await
}

/// `Playwright::launch`, with Node's compile cache: that one takes no environment for the driver, and
/// setting a variable of this process would reach everything else a test starts.
///
/// The driver closes its browser and ends when this process does, as its standard input closes.
async fn launch_driver() -> playwright_rs::Result<(Child, Playwright)> {
    let (node, cli) = playwright_rs::server::driver::get_driver_executable()?;
    let mut command = Command::new(node);
    command
        .arg(cli)
        .arg("run-driver")
        .env("PW_LANG_NAME", "rust")
        .env("PW_LANG_NAME_VERSION", env!("CARGO_PKG_RUST_VERSION"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // Inherited, what Node writes there while it stops would reach the user's terminal.
        .stderr(Stdio::piped());
    // Ctrl-C in the terminal ends this process, and that ends the driver in order.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    crate::compile_cache::enable(&mut command);

    let failed = |reason: String| {
        playwright_rs::Error::LaunchFailed(format!("the Playwright driver didn't start: {reason}"))
    };
    let mut process = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| failed(error.to_string()))?;
    let (stdin, stdout, mut stderr) = (
        process.stdin.take().expect("stdin is piped"),
        process.stdout.take().expect("stdout is piped"),
        process.stderr.take().expect("stderr is piped"),
    );
    let (transport, messages) = PipeTransport::new(stdin, stdout);
    let (sender, receiver) = transport.into_parts();
    let connection = Arc::new(Connection::new(sender, receiver, messages));
    let reader = Arc::clone(&connection);
    tokio::spawn(async move { reader.run().await });

    // Nobody answers once the driver has ended, so its end is the answer. What it wrote says why.
    let mut log = Vec::new();
    let root = tokio::select! {
        root = connection.initialize_playwright() => root?,
        _ = stderr.read_to_end(&mut log) => {
            return Err(failed(String::from_utf8_lossy(&log).trim().to_owned()));
        }
    };
    // Keep reading: a full pipe would stop the driver.
    tokio::spawn(async move { tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await });
    let playwright = connection.get_typed::<Playwright>(root.guid()).await?;
    Ok((process, playwright))
}

// Connect directly to the pre-launched browser. BrowserType::connect would
// first require a second, unused Node driver in every test binary.
async fn shared_browser(endpoint: &str) -> Result<Browser, Error> {
    use playwright_rs::server::transport::WebSocketTransport;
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
