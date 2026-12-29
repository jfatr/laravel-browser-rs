//! The direct engine on Blood Browser, next to Chrome. Nothing here runs by itself, CI included: it needs
//! the path of the browser, and says how each case ends on it.
//! `LARAVEL_BROWSER_BLOOD=/path cargo test --features direct-chrome --test blood -- --ignored --nocapture`.
#![cfg(all(feature = "direct-chrome", unix))]

#[path = "engines/mod.rs"]
mod engines;

use std::collections::BTreeMap;

use engines::differences::{self, Case, run};
use engines::{
    Engine, Limits, Server, Tab, guards, more, operations, regressions, scenarios, selectors,
    sessions, steps, uploads,
};
use futures_util::StreamExt as _;

#[tokio::test]
#[ignore = "needs Blood Browser"]
async fn blood_passes_the_scenarios() {
    let server = Server::start(1);
    let mut failed = Vec::new();
    for name in scenarios::NAMES {
        let tab = Tab::open(Engine::Blood, &server.url, Limits::default()).await;
        if let Err(failure) = scenarios::run(name, &tab).await {
            failed.push(format!("{name}: {failure:?}"));
        }
        tab.close().await;
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// Whether a step of the case failed: what comes before the events that reached the page says so.
fn stops(outcome: &str) -> bool {
    const KINDS: [&str; 8] = [
        "Timeout",
        "Assertion",
        "Strict",
        "Selector",
        "Element",
        "Navigation",
        "Script",
        "Other",
    ];
    let steps = outcome.split('[').next().unwrap();
    steps.split(' ').any(|word| KINDS.contains(&word))
}

/// The cases of every other test, and the ones of what the engine does on Blood Browser alone.
fn cases() -> impl Iterator<Item = Case> {
    let sets: [&[Case]; 8] = [
        guards::CASES,
        differences::CASES,
        more::CASES,
        selectors::CASES,
        uploads::CASES,
        steps::CASES,
        sessions::CASES,
        operations::CASES,
    ];
    let known = regressions::CASES.iter();
    let known = known.map(|(name, page, steps, ..)| (*name, *page, *steps));
    sets.into_iter().flatten().copied().chain(known)
}

/// Prints each case that ends in another way than on Chrome. A wrong pass went through all its steps where
/// Chrome stops at one, and there can be none. `ENGINES_ONLY=clip` runs those whose name contains it, and
/// `ENGINES_PART=0/2` the first half of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs Blood Browser"]
async fn blood_passes_nothing_that_chrome_stops() {
    let server = &Server::start(4);
    for engine in [Engine::Direct, Engine::Blood] {
        let version = engines::direct_browser(engine).await.version().await;
        println!("{} | {}", engine.name(), version.unwrap());
    }
    let only = std::env::var("ENGINES_ONLY").unwrap_or_default();
    let part = std::env::var("ENGINES_PART").unwrap_or("0/1".into());
    let (part, parts) = part.split_once('/').unwrap();
    let (part, parts): (usize, usize) = (part.parse().unwrap(), parts.parse().unwrap());
    let cases = cases()
        .filter(|(name, ..)| name.contains(&only))
        .skip(part)
        .step_by(parts);
    let outcomes: Vec<_> = futures_util::stream::iter(cases)
        .map(|case| async move {
            let mut chrome = run(Engine::Direct, server, &case).await;
            let blood = run(Engine::Blood, server, &case).await;
            // Chrome itself stops now and then at some that it takes the other times.
            for _ in 0..3 {
                if stops(&chrome) && !stops(&blood) {
                    chrome = run(Engine::Direct, server, &case).await;
                }
            }
            (case.0, chrome, blood)
        })
        .buffered(4)
        .collect()
        .await;
    let mut counts = BTreeMap::new();
    let mut wrong = Vec::new();
    for (name, chrome, blood) in &outcomes {
        let kind = match (stops(chrome), stops(blood)) {
            _ if chrome == blood => "same",
            (true, false) if guards::FASTER.contains(name) => "faster",
            (true, false) => "wrong pass",
            (false, true) => "wrong failure",
            _ => "differs",
        };
        *counts.entry(kind).or_insert(0) += 1;
        if kind != "same" {
            println!("{kind} | {name} | {chrome} | {blood}");
        }
        if kind == "wrong pass" {
            wrong.push(name);
        }
    }
    let stopped = outcomes.iter().filter(|(_, chrome, _)| stops(chrome));
    let stopped = stopped.count();
    println!(
        "{} cases, {stopped} that Chrome stops: {counts:?}",
        outcomes.len()
    );
    for engine in [Engine::Direct, Engine::Blood] {
        let seen = more::contexts_share(engine, server).await;
        println!("what a second context sees on {} | {seen}", engine.name());
    }
    assert!(wrong.is_empty(), "wrong passes: {wrong:?}");
}

/// What the engine can't tell on Blood Browser is an error there, not a pass.
#[tokio::test]
#[ignore = "needs Blood Browser"]
async fn what_it_cannot_tell_is_refused() {
    let server = Server::start(1);
    for case in guards::REFUSED {
        let chrome = run(Engine::Direct, &server, case).await;
        assert!(!stops(&chrome), "{} on Chrome: {chrome}", case.0);
        let blood = run(Engine::Blood, &server, case).await;
        assert!(stops(&blood), "{} on Blood: {blood}", case.0);
    }
}

/// Counts how a case ends on each browser when it runs often: `ENGINES_CASE="hover style" ENGINES_TIMES=100`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "repeats one case"]
async fn repeat_a_case() {
    let wanted = std::env::var("ENGINES_CASE").expect("the name of a case");
    let times = std::env::var("ENGINES_TIMES").map_or(100, |times| times.parse().unwrap());
    let case = &cases().find(|(name, ..)| *name == wanted).unwrap();
    let server = &Server::start(4);
    for engine in [Engine::Direct, Engine::Blood] {
        let mut counts = BTreeMap::new();
        let mut ends = futures_util::stream::iter(0..times)
            .map(|_| run(engine, server, case))
            .buffer_unordered(4);
        while let Some(end) = ends.next().await {
            *counts.entry(end).or_insert(0) += 1;
        }
        println!("{}: {counts:?}", engine.name());
    }
}
