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
