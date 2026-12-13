//! A bridge port shared by two processes keeps answering when one of them exits.

use std::io::{BufRead as _, BufReader};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::Duration;

use laravel::Application;
use laravel_browser::{BrowserServiceProvider, BrowsesFrontend, Frontend};

const HELPER: &str = "LARAVEL_BROWSER_BRIDGE_HELPER";
const BRIDGE_IDENTITY_URL: &str = "http://127.0.0.1:9888/__laravel-browser/bridge";

static WEB: LazyLock<Frontend> = LazyLock::new(|| {
    Frontend::new("tests/fixtures/frontend", 3188)
        .command("node", ["server.mjs", "{port}"])
        .backend_url_env("BACKEND_URL")
        .ready_path("/health")
        .bridge_port(9888)
});

fn application() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(BrowserServiceProvider);
        })
        .create()
}

#[laravel::test(app = application)]
#[ignore = "run by the handover test in a second process"]
async fn helper_joins_the_bridge_and_waits(app: Application) {
    if std::env::var_os(HELPER).is_none() {
        return;
    }
    let _web = app.browse(&WEB).await;
    println!("joined");
    tokio::time::sleep(Duration::from_secs(60)).await;
}

#[laravel::test(app = application)]
async fn the_bridge_keeps_answering_when_another_process_using_it_exits(app: Application) {
    let mut helper = Command::new(std::env::current_exe().unwrap())
        .args([
            "helper_joins_the_bridge_and_waits",
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env(HELPER, "1")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = BufReader::new(helper.stdout.take().unwrap());
    assert!(
        output
            .lines()
            .map_while(Result::ok)
            .any(|line| line == "joined"),
        "the helper process never joined the bridge"
    );

    let _web = app.browse(&WEB).await;
    helper.kill().unwrap();
    helper.wait().unwrap();

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for _ in 0..50 {
        let response = client.get(BRIDGE_IDENTITY_URL).send().await;
        assert!(
            response.is_ok_and(|response| response.status().is_success()),
            "the bridge stopped answering after the other process exited"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
