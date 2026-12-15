//! Context headers belong to a single browser test.
use axum::{Router, http::HeaderMap, routing::get};
use laravel_browser::Browse;
#[tokio::test]
async fn case_context_is_local_to_one_browser() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new().route(
        "/",
        get(|headers: HeaderMap| async move {
            headers
                .get("x-laravel-test-case")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("plain")
                .to_string()
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let a = Browse::connect_case(&url, "case-first").await;
    let b = Browse::connect_case(&url, "case-second").await;
    let plain = Browse::connect(&url).await;
    a.visit("/").await.assert_see("case-first").await;
    b.visit("/").await.assert_see("case-second").await;
    plain.visit("/").await.assert_see("plain").await;
    a.visit("/").await.assert_see("case-first").await;
    server.abort();
}
#[test]
fn normalization_needs_no_browser() {
    assert_eq!(
        Browse::normalize_url("http://localhost:9000/app/"),
        "http://localhost:9000/app"
    );
    for url in [
        "file:///tmp/x",
        "https://user@example.com",
        "https://example.com/?x=1",
        "https://example.com/#fragment",
    ] {
        assert!(std::panic::catch_unwind(|| Browse::normalize_url(url)).is_err());
    }
}
