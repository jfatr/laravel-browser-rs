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
    context.close_and_wait().await.unwrap();
    assert!(browser.is_running());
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

/// The same for the lines of the page's tree.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_engines_give_the_same_tree() {
    use engines::trees::{CASES, DIFFERENT};
    compare(CASES, DIFFERENT).await;
}

/// Each ref of a tree has a selector that finds one element, and it is the one of the ref.
#[tokio::test]
async fn the_selector_of_a_ref_finds_its_element() -> Result<(), laravel_browser::direct::Error> {
    let server = Server::start(1);
    let browser = laravel_browser::direct::Browser::shared()?;
    let refs = laravel_browser::Regex::new(r"\[ref=(e\d+)\]").unwrap();
    for (name, html, _) in engines::trees::CASES {
        let context = browser.context(&server.url).await?;
        let page = context.visit("/").await?;
        let argument = serde_json::Value::from(*html);
        let write = "html => { document.body.innerHTML = html }";
        page.evaluate(write, Some(&argument)).await?;
        let tree = page.tree().await?;
        for found in refs.captures_iter(&tree) {
            let selector = page.selector_of(&found[1]).await?;
            assert_eq!(page.count(&selector).await?, 1, "{name}: {selector}");
            // A ref is of an element, so the same one gives the same selector.
            assert_eq!(page.selector_of(&found[1]).await?, selector, "{name}");
        }
        assert_eq!(page.tree().await?, tree, "{name}");
        page.evaluate("document.body.replaceChildren()", None)
            .await?;
        // The first one can be the body itself.
        if let Some(found) = refs.captures_iter(&tree).last() {
            assert!(page.selector_of(&found[1]).await.is_err(), "{name}");
        }
        context.close_and_wait().await?;
    }
    let context = browser.context(&server.url).await?;
    let page = context.visit("/").await?;
    let html = "<label>Customer <select><option>None<option>Acme</select></label>\
        <button>Save</button><button>Save</button><button data-testid=pay>Pay</button>\
        <input id=amount><input id=row-7><input placeholder='Say \"hi\"'>";
    let write = "html => { document.body.innerHTML = html }";
    page.evaluate(write, Some(&html.into())).await?;
    let tree = page.tree().await?;
    let mut selectors = Vec::new();
    for found in refs.captures_iter(&tree) {
        selectors.push(page.selector_of(&found[1]).await?);
    }
    for selector in [
        r#"internal:role=combobox[name="Customer"s]"#,
        r#"internal:role=button[name="Save"s] >> nth=1"#,
        r#"internal:testid=[data-testid="pay"s]"#,
        "#amount",
        "internal:role=textbox >> nth=1",
        r#"internal:role=textbox[name="Say \"hi\""s]"#,
    ] {
        assert!(
            selectors.iter().any(|one| one == selector),
            "{selector}: {selectors:#?}"
        );
    }
    context.close_and_wait().await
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
        let is_expected = if *name == "replaced all the time" {
            // On a slow machine Playwright may never see the button still. The direct engine has to click.
            direct.is_empty() && ["", "Timeout"].contains(&playwright.as_str())
        } else {
            known.map_or(playwright == direct, |(_, one, other)| {
                playwright == one && direct == other
            })
        };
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

/// A tab that something still holds when its test ends goes nowhere, as Playwright's.
#[tokio::test]
async fn a_closed_context_takes_no_more_steps() {
    use laravel_browser::direct::{Browser, Error};
    let server = Server::start(1);
    let browser = Browser::shared().unwrap();
    let (first, second) = (
        browser.context(&server.url).await.unwrap(),
        browser.context(&server.url).await.unwrap(),
    );
    first.visit("/about").await.unwrap();
    first.close();
    first.close();
    let went = first.page().goto("about:blank").await;
    assert!(matches!(went, Err(Error::Closed(_))), "{went:?}");
    let read = first.page().evaluate("1", None).await;
    assert!(matches!(read, Err(Error::Closed(_))), "{read:?}");
    assert!(first.page().text("h1").await.is_err());
    assert!(first.cookies().await.is_err());
    second.visit("/about").await.unwrap();
}

/// Before it goes anywhere, a tab has the size that it will have.
#[tokio::test]
async fn the_size_of_the_first_document() {
    let server = Server::start(1);
    let mut sizes = Vec::new();
    for engine in [Engine::Playwright, Engine::Direct] {
        let tab = Tab::open(engine, &server.url, Limits::default()).await;
        sizes.push(tab.script(engines::differences::SIZE).await.unwrap());
        tab.close().await;
    }
    assert_eq!(sizes[0], sizes[1]);
}

/// While an assertion waits, a page that renders in many small steps has to get to its end, and one that is
/// busy when the time is over is looked at once more. What comes later isn't seen on either engine.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_assertion_lets_the_page_render() {
    let server = &Server::start(4);
    let limits = Limits {
        assertion: std::time::Duration::from_secs(1),
        ..Limits::default()
    };
    for (page, text, is_seen) in [
        ("rows", "All done", None),
        ("busy-2000", "All done", Some(true)),
        ("busy-2000", "Not done", Some(false)),
        ("after-2000", "All done", Some(false)),
        ("timer-2000", "All done", Some(false)),
    ] {
        for engine in [Engine::Playwright, Engine::Direct] {
            let limits = if is_seen.is_some() {
                limits
            } else {
                Limits::default()
            };
            let tab = Tab::open(engine, &server.url, limits).await;
            tab.goto(&format!("/renders?{page}")).await.unwrap();
            let selector = format!("internal:text=\"{text}\"i >> visible=true >> nth=0");
            let seen = tab.assert_visible(&selector, true).await;
            assert_eq!(
                seen.is_ok(),
                is_seen.unwrap_or(true),
                "{text} in {page} on {}: {seen:?}",
                engine.name()
            );
            tab.close().await;
        }
    }
}

/// Counts how a case ends when it runs often: `ENGINES_CASE="moves for a while" ENGINES_TIMES=100`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "repeats one case"]
async fn repeat_a_case() {
    use engines::{differences, differences::run, operations, selectors, sessions, steps, uploads};
    use futures_util::StreamExt as _;

    let wanted = std::env::var("ENGINES_CASE").expect("the name of a case");
    let times = std::env::var("ENGINES_TIMES").map_or(100, |times| times.parse().unwrap());
    let mut cases = differences::CASES
        .iter()
        .chain(selectors::CASES)
        .chain(uploads::CASES)
        .chain(operations::CASES)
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

/// A process that keeps one processor busy until this goes, also when the test panics.
struct Busy(std::process::Child);

impl Busy {
    fn start() -> Self {
        let mut busy = std::process::Command::new("/bin/sh");
        Self(busy.args(["-c", "while :; do :; done"]).spawn().unwrap())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// How long a text that comes late takes to be seen, with other work on the machine:
/// `LATE_PAGE=rows LATE_RUNS=100 LATE_WORKERS=4 LATE_LOAD=8`. `LATE_LOAD` is how many processes keep it busy.
/// A page can be a script too, `LATE_PAGE=/path/of/one.js`, such as a framework with what it renders.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "measures"]
async fn a_text_that_comes_late() {
    use futures_util::StreamExt as _;
    use std::time::Instant;

    let read = |name: &str, or: usize| {
        std::env::var(name).map_or(or, |value| value.parse().expect("a number"))
    };
    let (runs, workers) = (read("LATE_RUNS", 100), read("LATE_WORKERS", 4));
    let pages = std::env::var("LATE_PAGE").unwrap_or_else(|_| "rows,tree,request,timer".into());
    let server = &Server::start(workers.max(2));
    let _load: Vec<_> = (0..read("LATE_LOAD", 0)).map(|_| Busy::start()).collect();
    for page in pages.split(',') {
        for engine in [Engine::Playwright, Engine::Direct] {
            let mut took: Vec<(bool, f64, f64)> = futures_util::stream::iter(0..runs)
                .map(|_| async move {
                    let tab = Tab::open(engine, &server.url, Limits::default()).await;
                    if page.contains('/') {
                        tab.goto("/about").await.unwrap();
                        let script = std::fs::read_to_string(page).unwrap();
                        tab.script(&script).await.unwrap();
                    } else {
                        tab.goto(&format!("/renders?{page}")).await.unwrap();
                    }
                    let loaded = Instant::now();
                    let text = "internal:text=\"All done\"i >> visible=true >> nth=0";
                    let seen = tab.assert_visible(text, true).await.is_ok();
                    let waited = loaded.elapsed().as_secs_f64() * 1000.0;
                    let rendered = tab.script("window.rendered ?? -1").await;
                    let rendered = rendered.ok().and_then(|at| at.as_f64()).unwrap_or(-1.0);
                    tab.close().await;
                    (seen, waited, rendered)
                })
                .buffer_unordered(workers)
                .collect()
                .await;
            took.sort_by(|a, b| a.1.total_cmp(&b.1));
            let missed = took.iter().filter(|(seen, ..)| !seen).count();
            let at = |part: usize| took[(took.len() - 1) * part / 100].1;
            let mut rendered: Vec<f64> = took.iter().map(|(.., at)| *at).collect();
            rendered.sort_by(f64::total_cmp);
            println!(
                "{page} {}: {missed} of {runs} not seen; waited {:.0} ms (p90 {:.0}, most {:.0}); the page rendered at {:.0} (most {:.0})",
                engine.name(),
                at(50),
                at(90),
                at(100),
                rendered[rendered.len() / 2],
                rendered[rendered.len() - 1],
            );
        }
    }
}
