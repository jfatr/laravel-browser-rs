//! Exercise two separate test binaries against one server and one origin.
use axum::{Router, response::Html, routing::get};
use laravel_browser::{Browse, SharedChromium};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fresh_context_per_process() {
    if let Ok(url) = std::env::var("SHARED_CHROMIUM_FIXTURE_URL") {
        let context = Browse::connect(&url).await;
        context.visit("/").await.assert_see("empty").await;
        context.visit("/").await.assert_see("populated").await;
        context.close().await;
        return;
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/",
        get(|| async {
            Html(
                r#"<div id="state"></div><script>
          const stored = localStorage.getItem('marker');
          const cookie = document.cookie.includes('marker=1');
          document.getElementById('state').textContent =
              stored && cookie ? 'populated' : stored || cookie ? 'partial' : 'empty';
          localStorage.setItem('marker','1');
          document.cookie = 'marker=1; Path=/';
        </script>"#,
            )
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut chromium = SharedChromium::launch().unwrap();
    let mut start = || {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", "fresh_context_per_process"])
            .env("SHARED_CHROMIUM_FIXTURE_URL", &url)
            // No local browsers: a child can only browse through the shared server.
            .env(
                "PLAYWRIGHT_BROWSERS_PATH",
                "/nonexistent-laravel-browser-test",
            );
        chromium.attach(&mut child).unwrap();
        child.spawn().unwrap()
    };
    for _ in 0..2 {
        assert!(start().wait().unwrap().success());
    }
    // At the same time, which may take more than one Chromium.
    let children = [start(), start(), start()];
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    server.abort();
}
