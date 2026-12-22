//! A frontend outlives the test process that started it, and stops once nobody uses it.
#![cfg(unix)]

use std::net::TcpStream;
use std::process::Command;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use laravel::Application;
use laravel_browser::{BrowserServiceProvider, BrowsesFrontend, Frontend};

const PORT: u16 = 3186;
const IDLE: Duration = Duration::from_secs(2);

static WEB: LazyLock<Frontend> = LazyLock::new(|| {
    Frontend::new("tests/fixtures/frontend", PORT)
        .command("node", ["server.mjs", "{port}"])
        .backend_url_env("BACKEND_URL")
        .ready_path("/health")
        .bridge_port(9885)
        .idle_timeout(IDLE)
});

fn application() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(BrowserServiceProvider);
        })
        .create()
}

fn answers() -> bool {
    TcpStream::connect(("127.0.0.1", PORT)).is_ok()
}

#[laravel::test(app = application)]
#[ignore = "a_frontend_nobody_uses_stops runs it in a process of its own"]
async fn a_run_longer_than_the_idle_timeout(app: Application) {
    let _web = app.browse(&WEB).await;
    tokio::time::sleep(IDLE * 3).await;
    assert!(answers(), "the frontend stopped while a test used it");
}

#[test]
fn a_frontend_nobody_uses_stops() {
    assert!(!answers(), "port {PORT} is free");
    let run = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "a_run_longer_than_the_idle_timeout"])
        .status()
        .unwrap();
    assert!(run.success());
    assert!(answers(), "the next run can reuse the frontend");

    let deadline = Instant::now() + Duration::from_secs(15);
    while answers() {
        assert!(
            Instant::now() < deadline,
            "the frontend still runs with nobody using it"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}
