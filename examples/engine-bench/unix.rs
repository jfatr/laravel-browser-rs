#[path = "../../tests/engines/mod.rs"]
mod engines;

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use engines::{Engine, Limits, Tab, scenarios};
use serde_json::json;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn milliseconds(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

pub fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [name, workers, repeats, base, rest @ ..] = &arguments[..] else {
        panic!("engine-bench <engine> <workers> <repeats> <base URL> [prewarm]");
    };
    let engine = Engine::ALL
        .into_iter()
        .chain(Engine::OTHERS)
        .find(|engine| engine.name() == name)
        .expect("an engine's name");
    let (workers, repeats): (usize, usize) = (workers.parse().unwrap(), repeats.parse().unwrap());
    let prewarm = rest.first().is_some_and(|word| word == "prewarm");

    // The browser starts here once, and the first context waits for it, as in a process of tests.
    let started = Instant::now();
    let mut ready = 0.0;
    runtime().block_on(async {
        let tab = Tab::open(engine, base, Limits::default()).await;
        tab.goto("/about").await.unwrap();
        ready = started.elapsed().as_secs_f64() * 1000.0;
        tab.close_later();
        tokio::task::yield_now().await;
    });
    let sent = commands(engine);

    // `ENGINES_SCENARIOS` names some of them, for an engine that can't run all.
    let wanted = std::env::var("ENGINES_SCENARIOS").ok();
    let names = scenarios::NAMES.into_iter().filter(|name| {
        let listed = |wanted: &String| wanted.split(',').any(|word| word == *name);
        wanted.as_ref().is_none_or(listed)
    });
    let tests: Vec<&str> = (0..repeats).flat_map(|_| names.clone()).collect();
    let next = AtomicUsize::new(0);
    let results: Mutex<BTreeMap<&str, Vec<f64>>> = Mutex::default();
    let surplus = Mutex::new(Vec::new());
    let steps: Mutex<BTreeMap<&str, (f64, usize)>> = Mutex::default();
    let suite = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                let runtime = runtime();
                let mut warm: Option<tokio::task::JoinHandle<Tab>> = None;
                while let Some(name) = tests.get(next.fetch_add(1, Ordering::Relaxed)) {
                    runtime.block_on(async {
                        let test = Instant::now();
                        let tab = match warm.take() {
                            Some(opening) => opening.await.unwrap(),
                            None => Tab::open(engine, base, Limits::default()).await,
                        };
                        let opened = milliseconds(test);
                        if prewarm && next.load(Ordering::Relaxed) < tests.len() {
                            let base = base.clone();
                            warm = Some(tokio::spawn(async move {
                                Tab::open(engine, &base, Limits::default()).await
                            }));
                        }
                        scenarios::run(name, &tab).await.unwrap();
                        let taken = tab.steps.borrow().clone();
                        tab.close_later();
                        // Lets the closing start before this runtime stops being driven.
                        tokio::task::yield_now().await;
                        results
                            .lock()
                            .unwrap()
                            .entry(name)
                            .or_default()
                            .push(milliseconds(test));
                        let mut steps = steps.lock().unwrap();
                        let mut add = |step, time| {
                            let entry = steps.entry(step).or_insert((0.0, 0));
                            entry.0 += time;
                            entry.1 += 1;
                        };
                        add("open", opened);
                        for (step, time) in taken {
                            add(step, time.as_secs_f64() * 1000.0);
                        }
                    });
                }
                // Another worker took the test that this one opened a context for.
                if let Some(opening) = warm {
                    surplus.lock().unwrap().push((runtime, opening));
                }
            });
        }
    });
    let suite = milliseconds(suite);
    let sent = commands(engine) - sent;
    for (runtime, opening) in surplus.into_inner().unwrap() {
        runtime.block_on(async { opening.await.unwrap().close().await });
    }

    // The time of a round trip that does nothing.
    let trip = runtime().block_on(async {
        let tab = Tab::open(engine, base, Limits::default()).await;
        tab.goto("/about").await.unwrap();
        let mut trips = Vec::new();
        for _ in 0..200 {
            let trip = Instant::now();
            tab.script("1").await.unwrap();
            trips.push(milliseconds(trip));
        }
        trips.sort_by(f64::total_cmp);
        trips[trips.len() / 2]
    });
    println!(
        "{}",
        json!({
            "ready_ms": ready,
            "suite_ms": suite,
            "tests": tests.len(),
            "round_trip_ms": trip,
            "commands": sent,
            "scenarios": *results.lock().unwrap(),
            "steps": *steps.lock().unwrap(),
        })
    );
}

/// How many DevTools commands the direct engine sent.
fn commands(engine: Engine) -> u64 {
    if engine.is_direct() {
        engines::direct_browser(engine).commands_sent()
    } else {
        0
    }
}
