//! Match Pest Browser's visible text locators, including for negative checks.
use axum::{Router, response::Html, routing::get};
use laravel_browser::{Browse, Page};

async fn open() -> (Browse<()>, Page) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new().route(
        "/",
        get(|| async {
            Html(
                r#"<input type="submit" value="Confirm">
            <p hidden>Secret</p><p hidden>Denied</p><p>Denied</p>
            <div>North</div><div>South</div>"#,
            )
        }),
    );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let browser = Browse::connect(&url).await;
    let page = browser.visit("/").await;
    (browser, page)
}

#[tokio::test]
async fn any_visible_match_counts() {
    let (_browser, page) = open().await;
    page.assert_dont_see("Secret").await;
    page.assert_see("Denied").await;
    page.assert_see("confirm").await;
}

#[tokio::test]
#[should_panic(expected = "assert_dont_see(\"Confirm\") failed")]
async fn a_visible_submit_value_is_not_absent() {
    let (_browser, page) = open().await;
    page.assert_dont_see("Confirm").await;
}

#[tokio::test]
#[should_panic(expected = "assert_dont_see(\"DENIED\") failed")]
async fn a_hidden_first_match_cannot_mask_a_visible_one() {
    let (_browser, page) = open().await;
    page.assert_dont_see("DENIED").await;
}

#[tokio::test]
#[should_panic(expected = "assert_see(\"North South\") failed")]
async fn separate_blocks_do_not_insert_a_space_in_a_text_locator() {
    let (_browser, page) = open().await;
    page.assert_see("North South").await;
}

#[tokio::test]
async fn neither_a_missing_body_nor_a_partial_document_proves_absence() {
    let (_browser, page) = open().await;
    for script in [
        "document.body.remove()",
        "document.open(); document.write('<body>Loading')",
    ] {
        let tab = page.playwright().clone();
        laravel_browser::run(async move {
            tab.evaluate::<(), ()>(script, None).await.unwrap();
        })
        .await;
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(250),
                page.assert_dont_see("Payment failed")
            )
            .await
            .is_err()
        );
        page.visit("/").await;
    }
    page.assert_dont_see("Payment failed").await;
}

#[tokio::test]
async fn failed_text_check_includes_a_bounded_preview() {
    use futures_util::FutureExt;
    let (_browser, page) = open().await;
    let tab = page.playwright().clone();
    laravel_browser::run(async move {
        tab.evaluate::<(), ()>(
            "() => {document.body.innerText = 'Payment failed ' + '🔵'.repeat(800) + 'tail'}",
            None,
        )
        .await
        .unwrap();
    })
    .await;
    let error = std::panic::AssertUnwindSafe(page.assert_see("Success"))
        .catch_unwind()
        .await
        .unwrap_err();
    let message = error.downcast_ref::<String>().unwrap();
    assert!(message.contains("Payment failed") && message.contains("Success"));
    assert!(message.contains('…') && !message.contains("tail"));
    assert_eq!(message.matches('🔵').count(), 497);
}

#[tokio::test]
async fn a_page_reloading_itself_cannot_hide_a_persistent_failure() {
    use futures_util::FutureExt;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let visits = Arc::new(AtomicUsize::new(0));
    let observed = visits.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route("/", get(move || async move {
        observed.fetch_add(1, Ordering::Relaxed);
        Html("<p>Payment failed</p><script>onload = () => setTimeout(() => location.reload(), 80)</script>")
    }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let browser = Browse::connect(&url).await;
    let page = browser.visit("/").await;
    let error = std::panic::AssertUnwindSafe(page.assert_dont_see("Payment failed"))
        .catch_unwind()
        .await
        .unwrap_err();
    let message = error.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("could not confirm absence within 5s"),
        "{message}"
    );
    assert!(visits.load(Ordering::Relaxed) >= 3);
    browser.close().await;
}
