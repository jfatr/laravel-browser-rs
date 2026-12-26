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

#[tokio::test]
async fn cross_origin_redirect_does_not_forward_case_id() {
    let dst = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirect = format!("http://{}/", dst.local_addr().unwrap());
    let other = Router::new().route(
        "/",
        get(|headers: HeaderMap| async move {
            if headers.contains_key("x-laravel-test-case") {
                "unexpected header"
            } else {
                "isolated destination"
            }
        }),
    );
    let downstream = tokio::spawn(async move { axum::serve(dst, other).await.unwrap() });
    let src = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", src.local_addr().unwrap());
    let first = Router::new().route(
        "/",
        get(move |headers: HeaderMap| async move {
            assert_eq!(headers["x-laravel-test-case"], "case-a");
            axum::response::Redirect::temporary(&redirect)
        }),
    );
    let upstream = tokio::spawn(async move { axum::serve(src, first).await.unwrap() });
    let browser = Browse::connect_case(&base, "case-a").await;
    browser
        .visit("/")
        .await
        .assert_see("Outside test origin")
        .await;
    browser.close().await;
    upstream.abort();
    downstream.abort();
}

#[tokio::test]
async fn local_redirect_preserves_case_and_session() {
    use axum::{http::header, response::Redirect};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route(
            "/",
            get(|| async {
                (
                    [(header::SET_COOKIE, "session=abc; Path=/")],
                    Redirect::to("/home"),
                )
            }),
        )
        .route(
            "/home",
            get(|headers: HeaderMap| async move {
                if headers
                    .get("x-laravel-test-case")
                    .is_some_and(|v| v == "case-a")
                    && headers.get("cookie").is_some_and(|v| v == "session=abc")
                {
                    String::from("session restored")
                } else {
                    String::from("missing state")
                }
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let browser = Browse::connect_case(&base, "case-a").await;
    browser
        .visit("/")
        .await
        .assert_see("session restored")
        .await;
    browser.close().await;
    server.abort();
}

#[tokio::test]
async fn case_proxy_forwards_a_posted_form() {
    use axum::routing::post;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route(
            "/",
            get(|| async {
                axum::response::Html(
                    r#"<form method="post" action="/submit"><input name="note"><button type="submit">Send</button></form>"#,
                )
            }),
        )
        .route(
            "/submit",
            post(|headers: HeaderMap, body: String| async move {
                let case = headers
                    .get("x-laravel-test-case")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("missing case")
                    .to_string();
                format!("received {body} for {case}")
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let browser = Browse::connect_case(&base, "case-post").await;
    browser
        .visit("/")
        .await
        .fill("input[name=note]", "hello world")
        .await
        .press("Send")
        .await
        .assert_see("received note=hello+world for case-post")
        .await;
    browser.close().await;
    server.abort();
}

#[tokio::test]
async fn first_script_sees_the_desktop_and_the_case_is_still_routed() {
    use axum::response::Html;
    use laravel_browser::playwright_rs::protocol::{BrowserContextOptions, Viewport};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/",
        get(|headers: HeaderMap| async move {
            let case = if headers.contains_key("x-laravel-test-case") {
                assert_eq!(headers["x-laravel-test-case"], "case-first");
                "bound"
            } else {
                "plain"
            };
            Html(format!(
                r#"<body>{case} <script>
            document.body.append([innerWidth, innerHeight, devicePixelRatio,
                Intl.DateTimeFormat().resolvedOptions().timeZone].join('/'))
            </script>"#
            ))
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    for (id, label) in [(Some("case-first"), "bound"), (None, "plain")] {
        let options = BrowserContextOptions::builder()
            .viewport(Viewport {
                width: 1728,
                height: 1117,
            })
            .device_scale_factor(2.0)
            .timezone_id("Europe/Madrid".into())
            .build();
        let browser = Browse::connect_with_options(&url, id, options).await;
        let page = browser.visit("/").await;
        assert_eq!(
            page.text("body").await,
            format!("{label} 1728/1117/2/Europe/Madrid")
        );
        browser.close().await;
    }
}

#[tokio::test]
#[should_panic(expected = "a case requires its own proxy")]
async fn a_custom_proxy_cannot_replace_the_case_proxy() {
    use laravel_browser::playwright_rs::protocol::{BrowserContextOptions, ProxySettings};
    let options = BrowserContextOptions::builder()
        .proxy(ProxySettings::new("http://127.0.0.1:1".to_owned()))
        .build();
    Browse::connect_with_options("http://localhost", Some("case-first"), options).await;
}
