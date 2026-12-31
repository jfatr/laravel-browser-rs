//! What a page wrote to its console is there, in order, as soon as the page has loaded.
use axum::{Router, response::Html, routing::get};
use laravel_browser::Browse;

/// Pages open at the same time.
const WORKERS: usize = 4;

/// Writes to the console until just before the `load` event, and leaves two uncaught errors.
const PAGE: &str = "<!DOCTYPE html><script>
    for (let i = 0; i < 20; i++) console.log('message', i);
    setTimeout(() => { throw new Error('first') });
    addEventListener('load', () => { console.error('last'); throw new TypeError('second') });
</script>";

async fn serve() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new().route("/", get(|| async { Html(PAGE) }));
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

#[tokio::test(flavor = "multi_thread")]
async fn console_messages_are_complete_and_in_order_once_a_page_has_loaded() {
    let runs: usize =
        std::env::var("CONSOLE_RUNS").map_or(40, |runs| runs.parse().expect("a number of runs"));
    let url = serve().await;
    let mut wanted: Vec<_> = (0..20).map(|i| format!("log message {i}")).collect();
    wanted.push("error last".to_owned());
    let workers = (0..WORKERS).map(|_| {
        let (url, wanted) = (url.clone(), wanted.clone());
        tokio::spawn(async move {
            let (mut messages, mut errors) = (0, 0);
            for _ in 0..runs.div_ceil(WORKERS) {
                let browser = Browse::connect(&url).await;
                let page = browser.visit("/").await;
                let seen: Vec<_> = page
                    .console_messages()
                    .await
                    .iter()
                    .map(|message| format!("{} {}", message.kind, message.text))
                    .collect();
                let thrown = page.page_errors().await;
                messages += usize::from(seen != wanted);
                errors += usize::from(thrown != ["first", "second"]);
                browser.close().await;
            }
            (messages, errors)
        })
    });
    let (mut messages, mut errors) = (0, 0);
    for worker in workers.collect::<Vec<_>>() {
        let failed = worker.await.unwrap();
        messages += failed.0;
        errors += failed.1;
    }
    assert_eq!(
        (messages, errors),
        (0, 0),
        "of {runs} runs, with wrong console messages and with wrong errors"
    );
}
