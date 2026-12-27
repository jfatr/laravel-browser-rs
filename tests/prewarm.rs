//! The next test's context opens while a test runs, and is still that test's own.
use std::time::{Duration, Instant};

use axum::{Router, http::HeaderMap, response::Html, routing::get};
use futures_util::FutureExt;
use laravel_browser::playwright_rs::protocol::{Browser, BrowserContext};
use laravel_browser::playwright_rs::server::channel_owner::ChannelOwner;
use laravel_browser::{Browse, Page, run};

const SCENARIO: &str = "LARAVEL_BROWSER_PREWARM_SCENARIO";

/// Shows what a page can tell about its context, then leaves its marks there.
const PAGE: &str = "<!DOCTYPE html><p id=case>CASE</p><p id=seen></p><script>
    document.getElementById('seen').textContent = JSON.stringify([
        document.cookie, localStorage.length, sessionStorage.length, history.length, innerWidth, innerHeight,
        devicePixelRatio, document.referrer, document.visibilityState, document.hasFocus(), String(opener),
        name, navigator.userAgent, Intl.DateTimeFormat().resolvedOptions().timeZone,
    ]);
    document.cookie = 'marker=1'; localStorage.marker = 1; sessionStorage.marker = 1; name = 'marker';
</script>";

async fn serve() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new().route(
        "/",
        get(|headers: HeaderMap| async move {
            let case = headers
                .get("x-laravel-test-case")
                .map_or("none", |case| case.to_str().unwrap());
            Html(PAGE.replace("CASE", case))
        }),
    );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

fn context(page: &Page) -> BrowserContext {
    page.playwright().context().unwrap()
}

fn chromium(page: &Page) -> Browser {
    context(page).browser().unwrap()
}

/// The context that waits for the next test, once its page is open.
async fn waiting(chromium: &Browser, page: &Page) -> BrowserContext {
    let own = context(page).guid().to_owned();
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let found = chromium
            .contexts()
            .into_iter()
            .find(|context| context.guid() != own && !context.pages().is_empty());
        if let Some(found) = found {
            return found;
        }
        assert!(Instant::now() < until, "no context was opened ahead");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The scenarios share the process's contexts, so each has a process of its own.
#[tokio::test(flavor = "multi_thread")]
async fn scenario() {
    let Ok(name) = std::env::var(SCENARIO) else {
        return;
    };
    let url = serve().await;
    let first = Browse::connect(&url).await;
    let page = first.visit("/").await;
    let chromium = chromium(&page);
    let cold = page.text("#seen").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(chromium.contexts().len(), 1, "one browser needs no other");
    first.close().await;

    match &*name {
        "off" => {
            let browser = Browse::connect(&url).await;
            browser.visit("/").await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(chromium.contexts().len(), 1);
        }
        "fresh" => {
            let mut browser = Browse::connect(&url).await;
            for _ in 0..5 {
                let page = browser.visit("/").await;
                assert_eq!(
                    page.text("#seen").await,
                    cold,
                    "as in a context just opened"
                );
                let next = waiting(&chromium, &page).await;
                assert_eq!(chromium.contexts().len(), 2, "one test, one more context");
                browser.close().await;
                browser = Browse::connect(&url).await;
                let page = browser.visit("/").await;
                assert_eq!(context(&page).guid(), next.guid());
                browser.close().await;
                browser = Browse::connect(&url).await;
            }
        }
        "cases" => {
            for id in ["a", "b", "c"] {
                let (case, plain) =
                    tokio::join!(Browse::connect_case(&url, id), Browse::connect(&url));
                case.visit("/").await.assert_see(id).await;
                assert_eq!(case.visit("/").await.text("#case").await, id);
                assert_eq!(plain.visit("/").await.text("#case").await, "none");
                case.close().await;
                plain.close().await;
            }
        }
        "closed" | "crashed" => {
            let browser = Browse::connect(&url).await;
            let page = browser.visit("/").await;
            let next = waiting(&chromium, &page).await;
            let gone = next.guid().to_owned();
            if name == "closed" {
                run(async move { next.close().await }).await.unwrap();
            } else {
                run(async move { next.pages()[0].goto("chrome://crash", None).await.map(drop) })
                    .await
                    .unwrap_err();
            }
            let other = Browse::connect(&url).await;
            let page = other.visit("/").await;
            assert_ne!(context(&page).guid(), gone);
            assert_eq!(page.text("#seen").await, cold);
        }
        "stopped" => {
            let browser = Browse::connect(&url).await;
            let page = browser.visit("/").await;
            waiting(&chromium, &page).await;
            run(async move { chromium.close().await }).await.unwrap();
            // Neither the context that waited nor a new one: the test hears why.
            let error = std::panic::AssertUnwindSafe(Browse::connect(&url))
                .catch_unwind()
                .await
                .unwrap_err();
            let message = error.downcast_ref::<String>().unwrap();
            assert!(
                message.contains("couldn't open a browser context: "),
                "{message}"
            );
            assert!(message.contains("closed"), "{message}");
        }
        _ => panic!("no scenario {name}"),
    }
}

fn passes(scenario: &str) {
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .args(["--exact", "scenario", "--nocapture"])
        .env(SCENARIO, scenario)
        // However few cores there are.
        .env(
            "LARAVEL_BROWSER_PREWARM",
            if scenario == "off" { "0" } else { "1" },
        );
    if scenario == "stopped" {
        // A Chromium of its own, since closing a shared one doesn't stop it.
        child.env_remove("LARAVEL_BROWSER_SHARED_WS");
    }
    let output = child.output().unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_context_opened_ahead_is_like_a_new_one_and_serves_one_test() {
    passes("fresh");
}

#[test]
fn each_case_keeps_its_own_proxy() {
    passes("cases");
}

#[test]
fn a_test_opens_its_own_context_when_the_one_ahead_closed() {
    passes("closed");
}

#[test]
fn a_test_opens_its_own_context_when_the_page_ahead_crashed() {
    passes("crashed");
}

#[test]
fn a_test_hears_that_the_browser_stopped() {
    passes("stopped");
}

#[test]
fn a_variable_turns_it_off() {
    passes("off");
}
