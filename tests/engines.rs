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

/// The same for keys that stay down, drags and whole documents.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_engines_take_the_same_steps() {
    use engines::steps::{CASES, DIFFERENT};
    compare(CASES, DIFFERENT).await;
}

/// A device, a language and a place are of one context, and a script's value keeps its type.
#[tokio::test]
async fn a_context_shows_its_pages_as_it_is_told() {
    use laravel_browser::direct::{Browser, ContextOptions, Device, Ready};

    let server = Server::start(1);
    let mut options = ContextOptions::default();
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
    options.follows_network = true;
    let browser = Browser::launch(&Default::default()).unwrap();
    let context = browser.context_with(&server.url, options).await.unwrap();
    let page = context.page();
    page.listen("tell").await.unwrap();
    page.add_init_script("window.tell('began')").await.unwrap();
    context.visit("/about").await.unwrap();
    page.wait_until(Ready::NetworkIdle).await.unwrap();
    let shown = page
        .evaluate(
            "() => [screen.width, devicePixelRatio, navigator.maxTouchPoints > 0, navigator.language, new Date(0).getHours(), \
             matchMedia('(prefers-color-scheme: dark)').matches, navigator.userAgent]",
            None,
        )
        .await
        .unwrap();
    let wanted = serde_json::json!([
        375,
        3,
        true,
        "es-ES",
        19,
        true,
        "Test/1.0 (Linux; Android 14)"
    ]);
    assert_eq!(shown, wanted);
    let place = "() => new Promise(done => navigator.geolocation.getCurrentPosition(at => done(at.coords.latitude)))";
    assert_eq!(page.evaluate(place, None).await.unwrap(), 41.4);
    assert_eq!(page.heard("tell"), ["began"]);
    let typed = page
        .evaluate_typed("[undefined, new Date(0)]")
        .await
        .unwrap();
    let wanted =
        serde_json::json!({ "a": [{ "v": "undefined" }, { "d": "1970-01-01T00:00:00.000Z" }] });
    assert_eq!(typed, wanted);
    assert!(page.is_expression("() => 1").await.unwrap());
    assert!(!page.is_expression("return 1").await.unwrap());
    context.close().await.unwrap();
    assert!(browser.is_running());
}

/// The same for cookies, storage and headers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_engines_keep_the_same_session() {
    use engines::sessions::{CASES, DIFFERENT};
    compare(CASES, DIFFERENT).await;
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
    use engines::{differences, differences::run, selectors, sessions, steps, uploads};
    use futures_util::StreamExt as _;

    let wanted = std::env::var("ENGINES_CASE").expect("the name of a case");
    let times = std::env::var("ENGINES_TIMES").map_or(100, |times| times.parse().unwrap());
    let mut cases = differences::CASES
        .iter()
        .chain(selectors::CASES)
        .chain(uploads::CASES)
        .chain(sessions::CASES)
        .chain(steps::CASES);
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
