//! One scenario in an app, run on iOS and Android against a Rust and a PHP backend.
//!
//! It needs `agent-device`. iOS needs a Mac with Xcode and a simulator of its own, as it erases
//! the whole keychain; Android the SDK, a JDK and an emulator. `LARAVEL_BROWSER_SIMULATOR` and
//! `LARAVEL_BROWSER_EMULATOR` name them, both `laravel-browser` by default.
//!
//! ```shell
//! xcrun simctl create laravel-browser "iPhone 17"
//! cargo test --test mobile ios:: -- --ignored
//! avdmanager create avd -n laravel-browser -k "system-images;android-35;google_apis;arm64-v8a" -d pixel_7
//! cargo test --test mobile android:: -- --ignored
//! ```

use std::path::{Path, PathBuf};
use std::process::Command;

use laravel_browser::{Direction, Mobile, MobileApp, Regex};

fn device(variable: &str) -> String {
    std::env::var(variable).unwrap_or_else(|_| "laravel-browser".to_owned())
}

/// Where to build the app for `device`, apart from a run on another at the same time.
fn output(platform: &str, device: &str) -> PathBuf {
    let output = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{platform}-{device}"));
    std::fs::create_dir_all(&output).unwrap();
    output
}

fn fixture(file: &str) -> PathBuf {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mobile");
    fixtures.join(file)
}

/// The iOS app, built with the compiler that comes with Xcode.
fn ios() -> MobileApp {
    let simulator = device("LARAVEL_BROWSER_SIMULATOR");
    let app = output("ios", &simulator).join("Fixture.app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::copy(fixture("ios/Info.plist"), app.join("Info.plist")).unwrap();
    let target = format!("{}-apple-ios17.0-simulator", std::env::consts::ARCH);
    run(Command::new("xcrun")
        .args(["-sdk", "iphonesimulator", "swiftc", "-parse-as-library"])
        .args(["-target", &target.replace("aarch64", "arm64"), "-o"])
        .args([app.join("Fixture"), fixture("ios/App.swift")]));
    // Without a signature the simulator doesn't let it use the keychain.
    run(Command::new("codesign").args(["-f", "-s", "-"]).arg(&app));
    MobileApp::ios(app, simulator)
}

/// The Android app, built with the tools of the SDK.
fn android() -> MobileApp {
    let sdk = PathBuf::from(std::env::var_os("ANDROID_HOME").expect("set ANDROID_HOME"));
    let tools = newest(&sdk.join("build-tools"));
    let library = newest(&sdk.join("platforms")).join("android.jar");
    let emulator = device("LARAVEL_BROWSER_EMULATOR");
    let out = output("android", &emulator);
    let [apk, key] = ["fixture.apk", "key.jks"].map(|file| out.join(file));

    run(Command::new(tools.join("aapt2"))
        .args(["link", "-o"])
        .arg(&apk)
        .arg("-I")
        .arg(&library)
        .arg("--manifest")
        .arg(fixture("android/AndroidManifest.xml")));
    run(Command::new("javac")
        .args(["-source", "11", "-target", "11", "-classpath"])
        .arg(&library)
        .arg("-d")
        .arg(&out)
        .arg(fixture("android/MainActivity.java")));
    let package = out.join("dev/laravelbrowser/fixture");
    let classes = std::fs::read_dir(package).unwrap();
    run(Command::new(tools.join("d8"))
        .args(["--min-api", "26", "--lib"])
        .arg(&library)
        .arg("--output")
        .arg(&out)
        .args(classes.map(|class| class.unwrap().path())));
    run(Command::new("jar")
        .arg("uf")
        .arg(&apk)
        .arg("-C")
        .arg(&out)
        .arg("classes.dex"));
    if !key.exists() {
        run(Command::new("keytool")
            .args(["-genkeypair", "-storepass", "android", "-alias", "key"])
            .args(["-keyalg", "RSA", "-dname", "CN=Fixture", "-keystore"])
            .arg(&key));
    }
    run(Command::new(tools.join("apksigner"))
        .args(["sign", "--ks-pass", "pass:android", "--ks"])
        .args([&key, &apk]));
    MobileApp::android(apk, emulator)
}

fn newest(directory: &Path) -> PathBuf {
    let versions = std::fs::read_dir(directory).unwrap();
    let version = |path: &PathBuf| -> Vec<u32> {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        name.split(|digit: char| !digit.is_ascii_digit())
            .filter_map(|number| number.parse().ok())
            .collect()
    };
    versions
        .map(|entry| entry.unwrap().path())
        .max_by_key(version)
        .expect("the Android SDK has a version installed")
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

    let list = mobile.get_by_role("scroll-view");
    assert!(list.get_by_text("INV-1").is_visible().await);
    assert!(!list.get_by_text("Invoices").is_visible().await);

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
    use laravel_browser::{BrowserServiceProvider, MobileApp, OpensMobileApp};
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

    pub(crate) fn application() -> Application {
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

    pub(crate) async fn upload(app: Application, phone: &MobileApp, name: &str) {
        let disk = storage::fake("s3").unwrap();
        let events = laravel::event::fake();

        let mobile = app.mobile(phone).await;
        super::upload_invoice(&mobile, name).await;

        disk.assert_contents(&format!("invoices/{name}"), format!("invoice {name}"))
            .await;
        events.assert_dispatched::<InvoiceReceived>();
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

    pub(crate) async fn upload(phone: &laravel_browser::MobileApp) {
        let disk = tempfile::tempdir().unwrap();
        let (_php, url) = serve(disk.path()).await;

        let mobile = phone.connect_case(&url, "case-7").await;
        super::upload_invoice(&mobile, "march.pdf").await;
        mobile.close().await;

        let read = |file: &str| std::fs::read_to_string(disk.path().join(file)).unwrap();
        assert_eq!(read("invoices/march.pdf"), "invoice march.pdf");
        assert_eq!(read("cases.log"), "case-7\n".repeat(3));
    }
}

macro_rules! on {
    ($platform:ident, $needs:literal) => {
        mod $platform {
            use std::sync::LazyLock;

            use laravel::testing::prelude::*;
            use laravel_browser::{MobileApp, OpensMobileApp};

            use super::rust::application;

            static APP: LazyLock<MobileApp> = LazyLock::new(super::$platform);

            #[laravel::test(app = application)]
            #[ignore = $needs]
            async fn a_file_from_the_app_lands_in_the_fake_disk(app: Application) {
                super::rust::upload(app, &APP, "january.pdf").await;
            }

            #[laravel::test(app = application)]
            #[ignore = $needs]
            async fn the_next_test_starts_clean_with_a_fake_of_its_own(app: Application) {
                super::rust::upload(app, &APP, "february.pdf").await;
            }

            #[laravel::test(app = application)]
            #[ignore = $needs]
            async fn elements_are_told_apart_in_many_ways(app: Application) {
                super::browse_invoices(&app.mobile(&APP).await).await;
            }

            #[tokio::test]
            #[ignore = $needs]
            async fn the_same_scenario_runs_against_php() {
                super::php::upload(&APP).await;
            }
        }
    };
}

on!(ios, "needs an iOS simulator");
on!(android, "needs an Android emulator");
