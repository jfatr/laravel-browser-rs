//! Two scenarios ported from jfatr/pest-plugin-browser, run against both servers.
use laravel_browser::Browse;

async fn press_button(base: &str) {
    let browser = Browse::connect(base).await;
    let page = browser.visit("/").await;
    assert_eq!(page.text("#result").await, "");
    page.press("Submit").await;
    assert_eq!(page.text("#result").await, "Button Pressed");
}

async fn click_link(base: &str) {
    let browser = Browse::connect(base).await;
    let page = browser.visit("/").await;
    assert_eq!(page.url(), format!("{}/", browser.url()));
    page.click("text=About Us").await;
    page.assert_path("/about").await;
    assert_eq!(page.url(), format!("{}/about", browser.url()));
    page.assert_see("About Page").await;
}

mod php {
    use std::{process::Stdio, time::Duration};
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        process::Command,
        time::timeout,
    };

    async fn run(test: impl AsyncFn(&str)) {
        if let Ok(url) = std::env::var("PHP_BASE_URL") {
            return test(&url).await;
        }
        let mut child = Command::new("php")
            .args([
                "-n",
                "-S",
                "127.0.0.1:0",
                "tests/fixtures/parity/router.php",
            ])
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("install PHP CLI or set PHP_BASE_URL");
        let mut log = BufReader::new(child.stderr.take().unwrap()).lines();
        let line = timeout(Duration::from_secs(10), log.next_line())
            .await
            .expect("PHP startup timed out")
            .unwrap()
            .expect("PHP exited before startup");
        let url = line
            .split_once("(http://127.0.0.1:")
            .and_then(|(_, s)| s.split_once(')'))
            .and_then(|(port, _)| port.parse::<u16>().ok())
            .map(|port| format!("http://127.0.0.1:{port}"))
            .unwrap_or_else(|| panic!("PHP startup failed: {line}"));
        test(&url).await;
        child.kill().await.unwrap();
    }

    #[tokio::test]
    async fn press_button() {
        run(super::press_button).await;
    }
    #[tokio::test]
    async fn click_link() {
        run(super::click_link).await;
    }
}

mod rust {
    use axum::response::Html;
    use laravel::{Application, routing::Router};
    use laravel_browser::{BrowserServiceProvider, TestServer};

    fn application() -> Application {
        Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_providers(|providers| { providers.add(BrowserServiceProvider); })
            .with_routing(|routing, _| {
                routing.web(|route: &mut Router| {
                    route.get("/", || async { Html(r#"<form>
                        <button type="button" id="submit-btn" onclick="document.getElementById('result').textContent = 'Button Pressed'">Submit</button>
                        <div id="result"></div></form><a href="/about">About Us</a>"#) });
                    route.get("/about", || async { Html("About Page") });
                });
            }).create()
    }

    async fn run(app: Application, test: impl AsyncFn(&str)) {
        if let Ok(url) = std::env::var("RUST_BASE_URL") {
            return test(&url).await;
        }
        let server = TestServer::start(&app).await;
        test(&server.url()).await;
        server.shutdown().await;
    }

    #[laravel::test(app = application)]
    async fn press_button(app: Application) {
        run(app, super::press_button).await;
    }
    #[laravel::test(app = application)]
    async fn click_link(app: Application) {
        run(app, super::click_link).await;
    }
}
