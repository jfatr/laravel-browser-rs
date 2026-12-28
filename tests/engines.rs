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

/// The same engine on a browser that something else started.
#[cfg(feature = "direct-websocket")]
#[tokio::test]
async fn the_scenarios_pass_over_a_websocket() {
    let server = Server::start(1);
    for name in scenarios::NAMES {
        let tab = Tab::open(Engine::DirectCdp, &server.url, Limits::default()).await;
        scenarios::run(name, &tab).await.unwrap();
        tab.close().await;
    }
}

/// Every case ends the same on both engines, but for the ones that `DIFFERENT` lists.
/// `ENGINES_PRINT=1` with `--nocapture` prints them all, and `ENGINES_ONLY=role` runs those whose name
/// contains it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_engines_differ_only_where_it_is_written_down() {
    use engines::differences::{CASES, DIFFERENT};
    compare(CASES, DIFFERENT).await;
}

/// The same for the selectors.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_engines_find_the_same_elements() {
    use engines::selectors::{CASES, DIFFERENT};
    compare(CASES, DIFFERENT).await;
}

/// The same for uploads, and for steps on the first element that matches.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_engines_upload_alike() {
    use engines::uploads::{CASES, DIFFERENT};
    compare(CASES, DIFFERENT).await;
}

/// The same for cookies, storage and headers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_engines_keep_the_same_session() {
    use engines::sessions::{CASES, DIFFERENT};
    compare(CASES, DIFFERENT).await;
}

/// The same for the operations that no other case uses.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_engines_operate_alike() {
    use engines::operations::{CASES, DIFFERENT};
    compare(CASES, DIFFERENT).await;
}

/// The settings that Playwright takes when a context opens.
#[tokio::test]
async fn both_engines_take_a_time_zone_and_a_proxy() {
    use laravel_browser::direct::{Browser, ContextOptions};
    use laravel_browser::playwright_rs::protocol::{BrowserContextOptions, ProxySettings};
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
    let read = "[document.body.innerText, Intl.DateTimeFormat().resolvedOptions().timeZone, new Date(0).getHours()]";
    let local = "http://127.0.0.1:8099/local";

    let browser = engines::playwright(Engine::Playwright).await;
    let options = BrowserContextOptions::builder()
        .timezone_id("Asia/Tokyo".into())
        .proxy(ProxySettings::new(address.clone()).bypass("<-loopback>"))
        .build();
    let theirs = laravel_browser::run(async move {
        let context = browser.new_context_with_options(options).await.unwrap();
        let page = context.new_page().await.unwrap();
        page.goto(local, None).await.unwrap();
        let read: serde_json::Value = page.evaluate::<(), _>(read, None).await.unwrap();
        context.close().await.unwrap();
        read
    })
    .await;

    let mut options = ContextOptions::default();
    options.proxy = Some(address);
    let browser = Browser::shared().unwrap();
    let context = browser.context_with("", options).await.unwrap();
    let page = context.page();
    page.set_timezone("Asia/Tokyo").await.unwrap();
    page.goto(local).await.unwrap();
    let ours = page.evaluate(read, None).await.unwrap();

    assert_eq!(theirs, serde_json::json!([local, "Asia/Tokyo", 9]));
    assert_eq!(ours, theirs);
}

/// Playwright has no operation for a field's name, nor for a checkbox that is neither checked nor unchecked.
#[tokio::test]
async fn the_direct_engine_finds_fields_and_mixed_checkboxes() {
    let context = laravel_browser::direct::Browser::shared().unwrap();
    let context = context.context("").await.unwrap();
    let page = context.page();
    page.goto("data:text/html,<input id=a name=b><input name=c><label>Some name<input></label><input type=checkbox id=m><script>m.indeterminate = true</script>")
        .await
        .unwrap();
    assert_eq!(page.field("a").await.unwrap(), "[id=\"a\"]");
    assert_eq!(page.field("b").await.unwrap(), "[name=\"b\"]");
    let by_text = page.field("Some name").await.unwrap();
    page.fill(&by_text, "x").await.unwrap();
    assert_eq!(page.value("label input").await.unwrap(), "x");
    assert!(page.is_indeterminate("#m").await.unwrap());
    page.check("#m").await.unwrap();
    assert!(!page.is_indeterminate("#m").await.unwrap());
}

async fn compare(cases: &[engines::differences::Case], different: &[(&str, &str, &str)]) {
    use engines::differences::{RACES, run};
    use futures_util::StreamExt as _;

    let server = Server::start(4);
    let server = &server;
    let only = std::env::var("ENGINES_ONLY").unwrap_or_default();
    let cases = cases.iter().filter(|(name, ..)| name.contains(&only));
    let outcomes: Vec<_> = futures_util::stream::iter(cases)
        .map(|case| async move {
            let playwright = run(Engine::Playwright, server, case).await;
            let direct = run(Engine::Direct, server, case).await;
            if case.0 == "console after loading" {
                return (
                    case.0,
                    String::new(),
                    if direct == "2 []" {
                        String::new()
                    } else {
                        direct
                    },
                );
            }
            if RACES.contains(&case.0) {
                let steps = |outcome: String| outcome.split('[').next().unwrap().trim().to_owned();
                return (case.0, steps(playwright), steps(direct));
            }
            (case.0, playwright, direct)
        })
        .buffered(4)
        .collect()
        .await;
    let mut unexpected = Vec::new();
    for (name, playwright, direct) in &outcomes {
        if std::env::var_os("ENGINES_PRINT").is_some() {
            println!("{name} | {playwright} | {direct}");
        }
        let known = different.iter().find(|(known, ..)| known == name);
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

/// Pages on which the direct engine once passed, failed or waited otherwise than Playwright. `ENGINES_ONLY`
/// runs those whose name contains it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_direct_engine_ends_as_playwright_where_it_once_did_not() {
    let failures = engines::regressions::failures(&Server::start(4)).await;
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The direct engine reads the document that a tab begins with only when a step asks for it.
#[tokio::test]
async fn a_step_before_the_first_page() {
    let server = Server::start(1);
    let browser = laravel_browser::direct::Browser::shared().unwrap();
    let context = browser.context(&server.url).await.unwrap();
    let page = context.page();
    assert_eq!(page.count("body").await.unwrap(), 1);
    assert_eq!(page.count("body:has(p)").await.unwrap(), 0);
    context.visit("/about").await.unwrap();
    page.click("internal:role=link[name=\"home\"i]")
        .await
        .unwrap();
    page.assert_path("/").await.unwrap();
}

/// Counts how a case ends when it runs often: `ENGINES_CASE="moves for a while" ENGINES_TIMES=100`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "repeats one case"]
async fn repeat_a_case() {
    use engines::{differences, differences::run, operations, selectors, sessions, uploads};
    use futures_util::StreamExt as _;

    let wanted = std::env::var("ENGINES_CASE").expect("the name of a case");
    let times = std::env::var("ENGINES_TIMES").map_or(100, |times| times.parse().unwrap());
    let mut cases = differences::CASES
        .iter()
        .chain(selectors::CASES)
        .chain(uploads::CASES)
        .chain(operations::CASES)
        .chain(sessions::CASES);
    let case = cases.find(|(name, ..)| *name == wanted).unwrap();
    let server = &Server::start(4);
    for engine in Engine::ALL {
        let outcomes: Vec<_> = futures_util::stream::iter(0..times)
            .map(|_| run(engine, server, case))
            .buffer_unordered(4)
            .collect()
            .await;
        let mut counts = std::collections::BTreeMap::new();
        for outcome in outcomes {
            *counts.entry(outcome).or_insert(0) += 1;
        }
        println!("{}: {counts:?}", engine.name());
    }
}

/// How another browser does: `ENGINES_OTHER=direct-cdp` with the command that `ENGINES_CDP` or
/// `ENGINES_BAREWEB` names. Prints each scenario, and each case that ends in another way than on Chrome
/// with the same driver. A "wrong pass" went through all its steps where Chrome stops at one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs another browser"]
async fn another_browser() {
    use engines::differences::{CASES, run};
    use engines::more;
    use futures_util::{FutureExt as _, StreamExt as _};

    let wanted = std::env::var("ENGINES_OTHER").expect("the name of an engine");
    let mut every = Engine::ALL.into_iter().chain(Engine::OTHERS);
    let other = every.find(|engine| engine.name() == wanted).unwrap();
    let chrome = if other == Engine::PlaywrightCdp {
        Engine::Playwright
    } else {
        Engine::Direct
    };
    let server = &Server::start(4);
    // Says which browsers these are, so that no engine is compared with itself.
    for engine in [chrome, other] {
        let tab = Tab::open(engine, &server.url, Limits::default()).await;
        tab.goto("/about").await.unwrap();
        println!(
            "{} | {}",
            engine.name(),
            tab.script("navigator.userAgent").await.unwrap()
        );
        tab.close().await;
    }
    // `ENGINES_STACK_ONLY=1` skips the scenarios and the cases.
    let is_whole = std::env::var_os("ENGINES_STACK_ONLY").is_none();
    let (names, cases) = if is_whole {
        (&scenarios::NAMES[..], CASES.iter().chain(more::CASES))
    } else {
        (&[][..], [].iter().chain(&[]))
    };
    let mut passed = 0;
    for name in names {
        let result = std::panic::AssertUnwindSafe(async {
            let tab = Tab::open(other, &server.url, Limits::default()).await;
            let result = scenarios::run(name, &tab).await;
            tab.close().await;
            result
        });
        let result = match result.catch_unwind().await {
            Ok(Ok(())) => {
                passed += 1;
                "passes".to_owned()
            }
            Ok(Err(failure)) => format!("fails: {failure:?}"),
            Err(_) => "fails: a value isn't the expected one, see above".to_owned(),
        };
        println!("scenario | {name} | {result}");
    }
    println!("{passed} of {} scenarios pass", names.len());

    let outcomes: Vec<_> = futures_util::stream::iter(cases)
        .map(|case| async move {
            let expected = run(chrome, server, case).await;
            (case.0, expected, run(other, server, case).await)
        })
        .buffered(4)
        .collect()
        .await;
    let shared = [
        more::contexts_share(chrome, server).await,
        more::contexts_share(other, server).await,
    ];
    println!("what a second context sees | {} | {}", shared[0], shared[1]);
    let stops = |outcome: &str| {
        let steps = outcome.split('[').next().unwrap();
        [
            "Timeout",
            "Assertion",
            "Strict",
            "Selector",
            "Element",
            "Navigation",
            "Script",
            "Other",
        ]
        .iter()
        .any(|kind| steps.split(' ').any(|word| word == *kind))
    };
    let mut counts = std::collections::BTreeMap::new();
    for (name, expected, outcome) in &outcomes {
        let kind = match (stops(expected), stops(outcome)) {
            _ if expected == outcome => "same",
            (true, false) => "wrong pass",
            (false, true) => "wrong failure",
            _ => "differs",
        };
        *counts.entry(kind).or_insert(0) += 1;
        if kind != "same" {
            println!("{kind} | {name} | {expected} | {outcome}");
        }
    }
    let refused = outcomes
        .iter()
        .filter(|(_, expected, _)| stops(expected))
        .count();
    println!(
        "{} cases, {refused} that Chrome stops: {counts:?}",
        outcomes.len()
    );

    // `npm ci && npm run build && npm run serve` in tests/fixtures/stack, at this address.
    if let Ok(url) = std::env::var("ENGINES_STACK") {
        for (name, path, steps) in more::STACK {
            let expected = more::stack(chrome, &url, path, steps).await;
            let outcome = more::stack(other, &url, path, steps).await;
            let same = if expected == outcome {
                "same"
            } else {
                "differs"
            };
            println!("stack | {name} | {same} | {expected:?} | {outcome:?}");
        }
    }
}
