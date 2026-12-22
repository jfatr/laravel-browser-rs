//! One scenario in an iOS app, run against a Rust and a PHP backend.
//!
//! It needs a Mac with Xcode, `agent-device` and a simulator of its own, as it erases the whole
//! keychain: `LARAVEL_BROWSER_SIMULATOR` names it, `laravel-browser` by default.
//!
//! ```shell
//! xcrun simctl create laravel-browser "iPhone 17"
//! cargo test --test mobile -- --ignored
//! ```
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

use laravel_browser::{Direction, Mobile, MobileApp, Regex};

static APP: LazyLock<MobileApp> = LazyLock::new(|| {
    let simulator =
        std::env::var("LARAVEL_BROWSER_SIMULATOR").unwrap_or_else(|_| "laravel-browser".to_owned());
    MobileApp::ios(build(), simulator)
});

/// The fixture app, built for the simulator with the compiler that comes with Xcode.
fn build() -> PathBuf {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mobile");
    let app = Path::new(env!("CARGO_TARGET_TMPDIR")).join("Fixture.app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::copy(fixture.join("Info.plist"), app.join("Info.plist")).unwrap();
    let target = format!("{}-apple-ios17.0-simulator", std::env::consts::ARCH);
    run(Command::new("xcrun")
        .args(["-sdk", "iphonesimulator", "swiftc", "-parse-as-library"])
        .args(["-target", &target.replace("aarch64", "arm64"), "-o"])
        .args([app.join("Fixture"), fixture.join("App.swift")]));
    // Without a signature the simulator doesn't let it use the keychain.
    run(Command::new("codesign").args(["-f", "-s", "-"]).arg(&app));
    app
}

fn run(command: &mut Command) {
    let output = command.output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{command:?} failed: {stderr}");
}

/// What both backends run: it knows nothing of which one it has.
async fn upload_invoice<S>(mobile: &Mobile<S>, name: &str) {
    mobile.assert_see("Last: none").await;
    mobile.assert_see("Secret: none").await;

    mobile.fill("#name", name).await;
    assert_eq!(mobile.text("#name").await, name);
    mobile.press("Upload").await;

    mobile.assert_see("Invoice received").await;
    mobile.assert_dont_see("Uploading").await;
}

/// Everything a locator does, on a list longer than the screen.
async fn browse_invoices<S>(mobile: &Mobile<S>) {
    let name = mobile.get_by_placeholder("File name");
    let upload = mobile.get_by_role("button").named("Upload invoice");
    name.assert_text("").await;
    upload.assert_disabled().await;
    // The driver takes what starts with a hyphen for an option, unless it's told otherwise.
    name.fill("-5 --json").await.assert_text("-5 --json").await;
    upload.assert_enabled().await;
    name.type_text("\u{8}!")
        .await
        .assert_text("-5 --jso!")
        .await;
    assert!(mobile.get_by_value("-5 --jso!").is_visible().await);
    name.clear().await.assert_text("").await;
    mobile.press_enter().await;

    let tab = mobile.get_by_role("button").named("Invoices");
    tab.click().await.assert_selected().await;
    let invoices = mobile.get_by_test_id(Regex::new(r"^invoice-\d+$").unwrap());
    let first = invoices.first();
    first.assert_see("INV-1").await;
    first.get_by_text("1,50 €").assert_visible().await;
    assert!(first.frame().await.y < invoices.last().frame().await.y);

    let third = invoices.with_text("INV-3");
    third.get_by_role("button").click().await;
    third.assert_hidden().await;
    invoices.nth(2).assert_dont_see("INV-3").await;
    invoices
        .with_text(Regex::new("^INV-[12]$").unwrap())
        .assert_count(2)
        .await;

    let last = mobile.get_by_text("INV-40");
    assert!(!last.is_visible().await);
    mobile.scroll_until_visible(&last, Direction::Down).await;
    last.assert_visible().await;
    mobile.restart().await;
    name.assert_visible().await;
}

mod rust {
    use laravel::http::{Json, StatusCode};
    use laravel::routing::Router;
    use laravel::storage;
    use laravel::testing::prelude::*;
    use laravel_browser::{BrowserServiceProvider, OpensMobileApp};
    use serde_json::{Value, json};
    use std::time::Duration;

    struct InvoiceReceived;

    async fn prepare(Json(input): Json<Value>) -> laravel::Result<Json<Value>> {
        let path = format!("invoices/{}", input["name"].as_str().unwrap_or_default());
        let upload = storage::disk("s3")?
            .temporary_upload_url(&path, Duration::from_secs(300))
            .await?;
        Ok(Json(json!({"url": upload.url, "path": path})))
    }

    async fn receive(Json(input): Json<Value>) -> laravel::Result<(StatusCode, &'static str)> {
        let path = input["path"].as_str().unwrap_or_default();
        if storage::disk("s3")?.missing(path).await? {
            return Ok((StatusCode::UNPROCESSABLE_ENTITY, "There's no such file"));
        }
        laravel::event::dispatch(InvoiceReceived).await?;
        Ok((StatusCode::CREATED, "Invoice received"))
    }

    fn application() -> Application {
        Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_providers(|providers| {
                providers.add(BrowserServiceProvider);
            })
            .with_routing(|routing, _| {
                routing.api(|route: &mut Router| {
                    route.post("/uploads", prepare);
                    route.post("/invoices", receive);
                });
            })
            .create()
    }

    async fn uploads_to_the_fake(app: Application, name: &str) -> laravel::Result<()> {
        let disk = storage::fake("s3")?;
        let events = laravel::event::fake();

        let mobile = app.mobile(&super::APP).await;
        super::upload_invoice(&mobile, name).await;

        disk.assert_contents(&format!("invoices/{name}"), format!("invoice {name}"))
            .await;
        events.assert_dispatched::<InvoiceReceived>();
        Ok(())
    }

    #[laravel::test(app = application)]
    #[ignore = "needs an iOS simulator"]
    async fn a_file_from_the_app_lands_in_the_fake_disk(app: Application) -> laravel::Result<()> {
        uploads_to_the_fake(app, "january.pdf").await
    }

    #[laravel::test(app = application)]
    #[ignore = "needs an iOS simulator"]
    async fn elements_are_told_apart_in_many_ways(app: Application) {
        super::browse_invoices(&app.mobile(&super::APP).await).await;
    }

    #[laravel::test(app = application)]
    #[ignore = "needs an iOS simulator"]
    async fn the_next_test_starts_clean_with_a_fake_of_its_own(
        app: Application,
    ) -> laravel::Result<()> {
        uploads_to_the_fake(app, "february.pdf").await
    }
}

mod php {
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::process::{Child, Command};

    async fn serve(disk: &std::path::Path) -> (Child, String) {
        let mut child = Command::new("php")
            .args([
                "-n",
                "-S",
                "127.0.0.1:0",
                "tests/fixtures/mobile/router.php",
            ])
            .env("FIXTURE_DISK", disk)
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("install PHP CLI");
        let mut log = BufReader::new(child.stderr.take().unwrap()).lines();
        let line = log.next_line().await.unwrap().expect("PHP starts");
        let port = line
            .split_once("(http://127.0.0.1:")
            .and_then(|(_, rest)| rest.split_once(')'))
            .unwrap_or_else(|| panic!("PHP startup failed: {line}"))
            .0;
        let url = format!("http://127.0.0.1:{port}");
        // PHP stops when nobody reads its log.
        tokio::spawn(async move { while let Ok(Some(_)) = log.next_line().await {} });
        (child, url)
    }

    #[tokio::test]
    #[ignore = "needs an iOS simulator"]
    async fn the_same_scenario_runs_against_php() {
        let disk = tempfile::tempdir().unwrap();
        let (_php, url) = serve(disk.path()).await;

        let mobile = super::APP.connect_case(&url, "case-7").await;
        super::upload_invoice(&mobile, "march.pdf").await;
        mobile.close().await;

        let read = |file: &str| std::fs::read_to_string(disk.path().join(file)).unwrap();
        assert_eq!(read("invoices/march.pdf"), "invoice march.pdf");
        assert_eq!(read("cases.log"), "case-7\n".repeat(3));
    }
}
