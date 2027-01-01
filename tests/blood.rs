//! The direct engine on Blood Browser, next to Chrome. Nothing here runs by itself, CI included: it needs
//! the path of the browser, and says how each case ends on it.
//! `LARAVEL_BROWSER_BLOOD=/path cargo test --features direct-chrome --test blood -- --ignored --nocapture`.
#![cfg(all(feature = "direct-chrome", unix))]

#[path = "engines/mod.rs"]
mod engines;

use std::collections::BTreeMap;

use engines::differences::{self, Case, run};
use engines::{
    Engine, Limits, Server, Tab, contents, dialogs, frames, guards, more, operations, popups,
    regressions, scenarios, selectors, sessions, steps, trees, uploads,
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
    let sets: [&[Case]; 12] = [
        guards::CASES,
        differences::CASES,
        more::CASES,
        selectors::CASES,
        uploads::CASES,
        steps::CASES,
        sessions::CASES,
        operations::CASES,
        trees::CASES,
        dialogs::CASES,
        contents::CASES,
        frames::CASES,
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
    for case in guards::REFUSED.iter().chain(&popups::CASES[1..2]) {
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

/// What a context is told to show its pages, its proxy too, on both.
#[tokio::test]
#[ignore = "needs Blood Browser"]
async fn a_context_shows_the_same_on_both() {
    use laravel_browser::direct::{ContextOptions, Device};
    use std::io::{BufRead as _, BufReader, Write as _};

    // Answers with the address it was asked for, which is a whole one when it is asked as a proxy.
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", proxy.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in proxy.incoming() {
            let mut stream = stream.unwrap();
            let mut asked = String::new();
            let _ = BufReader::new(&stream).read_line(&mut asked);
            let asked = asked.split(' ').nth(1).unwrap_or_default();
            let length = asked.len();
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close";
            let _ = write!(stream, "{head}\r\nContent-Length: {length}\r\n\r\n{asked}");
        }
    });
    let mut shown = Vec::new();
    for engine in [Engine::Direct, Engine::Blood] {
        let mut options = ContextOptions::default();
        options.proxy = Some(address.clone());
        options.viewport = (375, 812);
        options.device = Some(Device {
            scale: 3.0,
            is_mobile: true,
            has_touch: true,
        });
        options.locale = Some("es-ES".into());
        options.timezone = Some("America/New_York".into());
        options.color_scheme = Some("dark".into());
        options.user_agent = Some("Test/1.0 (Linux; Android 14)".into());
        options.geolocation = Some((41.4, 2.2));
        options.permissions = vec!["geolocation".into()];
        let browser = engines::direct_browser(engine).await;
        let context = browser.context_with("", options).await.unwrap();
        let page = context.page();
        page.goto("http://127.0.0.1:8099/local").await.unwrap();
        let read = "() => new Promise(done => navigator.geolocation.getCurrentPosition(at => done([at.coords.latitude, \
             document.body.innerText, screen.width, devicePixelRatio, navigator.maxTouchPoints > 0, navigator.language, \
             new Date(0).getHours(), matchMedia('(prefers-color-scheme: dark)').matches, navigator.userAgent])))";
        shown.push(page.evaluate(read, None).await.unwrap());
    }
    assert_eq!(shown[0][1], "http://127.0.0.1:8099/local");
    assert_eq!(shown[0], shown[1]);
}

/// Blood Browser says that it can compile any script.
#[tokio::test]
#[ignore = "needs Blood Browser"]
async fn expressions_are_told_from_statements() {
    for engine in [Engine::Direct, Engine::Blood] {
        let context = engines::direct_browser(engine).await.context("").await;
        let context = context.unwrap();
        // The policy of a page is about its own scripts.
        let page = "data:text/html,<meta http-equiv=content-security-policy content=\"script-src 'none'\">";
        context.page().goto(page).await.unwrap();
        for (script, wanted) in [
            ("() => 1", true),
            ("{ a: 1 }", true),
            ("1 // A note.", true),
            ("return 1", false),
            ("1; 2", false),
            ("let x = 1; x", false),
            ("missing()", true),
        ] {
            let is = context.page().is_expression(script).await.unwrap();
            assert_eq!(is, wanted, "{script} on {}", engine.name());
        }
    }
}

/// The names and the content of the files that a page gives. Blood Browser has to be able to write where this
/// process does, which a jail may not let it.
#[tokio::test]
#[ignore = "needs Blood Browser"]
async fn files_are_the_same_on_both() {
    for engine in [Engine::Direct, Engine::Blood] {
        let mut options = laravel_browser::direct::ContextOptions::default();
        options.timeout = std::time::Duration::from_secs(3);
        let browser = engines::direct_browser(engine).await;
        let context = browser.context_with("", options).await.unwrap();
        let page = context.page();
        let html =
            "data:text/html,<a href='data:text/plain,report' download=report.txt>A</a><b>None</b>";
        page.goto(html).await.unwrap();
        for _ in 0..2 {
            let file = page.download(page.click("a")).await;
            let file = file.unwrap_or_else(|error| panic!("{}: {error}", engine.name()));
            assert_eq!(
                (file.name.as_str(), &file.content[..]),
                ("report.txt", &b"report"[..])
            );
        }
        assert!(
            page.download(page.click("b")).await.is_err(),
            "{}",
            engine.name()
        );
    }
}

/// A session that is put in the place of another one keeps no service worker of it.
#[tokio::test]
#[ignore = "needs Blood Browser"]
async fn another_session_has_no_worker_of_the_one_before() {
    // A server of its own, whose every page is also the script of a worker.
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.local_addr().unwrap());
    std::thread::spawn(move || {
        use std::io::{BufRead as _, BufReader, Write as _};
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let mut asked = String::new();
            let _ = BufReader::new(&stream).read_line(&mut asked);
            let (kind, body) = if asked.contains("/worker.js") {
                ("text/javascript", "// Nothing.")
            } else {
                ("text/html", "<p>A</p>")
            };
            let length = body.len();
            let head = "HTTP/1.1 200 OK\r\nConnection: close";
            let _ = write!(
                stream,
                "{head}\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\n\r\n{body}"
            );
        }
    });
    let count = "navigator.serviceWorker.getRegistrations().then(all => all.length)";
    for engine in [Engine::Direct, Engine::Blood] {
        let browser = engines::direct_browser(engine).await;
        let context = browser.context(&url).await.unwrap();
        let page = context.visit("/").await.unwrap();
        let register =
            format!("navigator.serviceWorker.register('/worker.js').then(() => {count})");
        let name = engine.name();
        assert_eq!(page.evaluate(&register, None).await.unwrap(), 1, "{name}");
        context
            .set_storage_state(&Default::default())
            .await
            .unwrap();
        context.visit("/").await.unwrap();
        assert_eq!(page.evaluate(count, None).await.unwrap(), 0, "{name}");
    }
}
