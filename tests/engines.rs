//! The same scenarios on Playwright and on the direct engine:
//! `cargo test --features direct-chrome --test engines`.
#![cfg(all(feature = "direct-chrome", unix))]

#[path = "engines/mod.rs"]
mod engines;

use engines::{Engine, Limits, Server, Tab, scenarios};

#[tokio::test]
async fn both_engines_pass_the_scenarios() {
    let server = Server::start(1);
    let mut failed = Vec::new();
    for engine in Engine::ALL {
        for name in scenarios::NAMES {
            let tab = Tab::open(engine, &server.url, Limits::default()).await;
            if let Err(failure) = scenarios::run(name, &tab).await {
                failed.push(format!("{name} on {}: {failure:?}", engine.name()));
            }
            tab.close().await;
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// Every case ends the same on both engines, but for the ones that `DIFFERENT` lists.
/// `ENGINES_PRINT=1` with `--nocapture` prints them all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_engines_differ_only_where_it_is_written_down() {
    use engines::differences::{CASES, DIFFERENT, run};
    use futures_util::StreamExt as _;

    let server = Server::start(4);
    let server = &server;
    let outcomes: Vec<_> = futures_util::stream::iter(CASES)
        .map(|case| async move {
            let playwright = run(Engine::Playwright, server, case).await;
            (case.0, playwright, run(Engine::Direct, server, case).await)
        })
        .buffered(4)
        .collect()
        .await;
    let mut unexpected = Vec::new();
    for (name, playwright, direct) in &outcomes {
        if std::env::var_os("ENGINES_PRINT").is_some() {
            println!("{name} | {playwright} | {direct}");
        }
        let known = DIFFERENT.iter().find(|(known, ..)| known == name);
        let is_expected = known.map_or(playwright == direct, |(_, one, other)| {
            playwright == one && direct == other
        });
        if !is_expected {
            unexpected.push(format!(
                "{name}: Playwright {playwright:?}, direct {direct:?}"
            ));
        }
    }
    assert!(unexpected.is_empty(), "{unexpected:#?}");
}
