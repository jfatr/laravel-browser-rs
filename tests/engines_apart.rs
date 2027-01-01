//! More comparisons of both engines, with the cases in `tests/engines/` as those of `tests/engines.rs`:
//! `cargo test --features direct-chrome --test engines_apart`. They are apart because some of those measure how long a
//! page takes, and running at the same time as these changes how they end.
#![cfg(all(feature = "direct-chrome", unix))]

#[path = "engines/mod.rs"]
mod engines;

use engines::{Server, compare};

/// The same for dialogs that a step answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_engines_answer_dialogs_alike() {
    use engines::dialogs::{CASES, DIFFERENT};
    compare(CASES, DIFFERENT).await;
}

/// The same for documents and styles that a step writes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_engines_write_documents_alike() {
    use engines::contents::{CASES, DIFFERENT};
    compare(CASES, DIFFERENT).await;
}

/// The same for steps inside of frames.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_engines_go_into_frames_alike() {
    use engines::frames::{CASES, DIFFERENT};
    compare(CASES, DIFFERENT).await;
}

/// The same for the tabs that a page opens.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_engines_follow_tabs_alike() {
    use engines::popups::{CASES, DIFFERENT};
    compare(CASES, DIFFERENT).await;
}

/// A server that asks who it is gets the credentials of the context, or refuses the page.
#[tokio::test]
async fn both_engines_give_their_credentials() {
    use engines::sessions::{CREDENTIALS, PRIVATE, credentials};
    use laravel_browser::direct::{Browser, ContextOptions, HttpCredentials};
    use laravel_browser::playwright_rs::protocol::HttpCredentials as Theirs;

    let server = Server::start(4);
    for (name, given, path, wanted) in CREDENTIALS {
        let given: Vec<_> = (given.iter())
            .map(|one| credentials(one, &server.url))
            .collect();
        let url = format!("{}{path}", server.url);
        let browser = engines::playwright(engines::Engine::Playwright).await;
        let (all, to) = (given.clone(), url.clone());
        let theirs = laravel_browser::run(async move {
            let context = browser.new_context().await.unwrap();
            let all = all.into_iter().map(|(user, password, origin)| {
                let one = Theirs::new(user, password);
                match origin {
                    Some(origin) => one.origin(origin),
                    None => one,
                }
            });
            context.set_http_credentials(all.collect()).await.unwrap();
            let page = context.new_page().await.unwrap();
            page.goto(&to, None).await.unwrap();
            let read: serde_json::Value = page.evaluate::<(), _>(PRIVATE, None).await.unwrap();
            context.close().await.unwrap();
            read
        })
        .await;

        let mut options = ContextOptions::default();
        let all = given.into_iter().map(|(user, password, origin)| {
            let mut one = HttpCredentials::new(user, password);
            one.origin = origin;
            one
        });
        options.http_credentials = all.collect();
        let browser = Browser::shared().unwrap();
        let context = browser.context_with("", options).await.unwrap();
        let page = context.page();
        page.goto(&url).await.unwrap();
        let ours = page.evaluate(PRIVATE, None).await.unwrap();

        assert_eq!(
            theirs,
            serde_json::json!([wanted, wanted, wanted]),
            "{name}"
        );
        assert_eq!(ours, theirs, "{name}");
    }
}
