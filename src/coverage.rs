use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use playwright_rs::protocol::{
    BrowserContext, CDPSession, JSCoverageEntry, JSFunctionCoverage, Page, StartJSCoverageOptions,
};
use serde_json::{Value, json};

pub(crate) const COVERAGE_DIR_ENV: &str = "LARAVEL_TIA_JS_COVERAGE_DIR";
pub(crate) const SOURCES_DIR_ENV: &str = "LARAVEL_TIA_JS_SOURCES_DIR";
const ISTANBUL_BINDING: &str = "__laravelTiaIstanbul";
const ISTANBUL_ON_PAGEHIDE: &str = "addEventListener('pagehide', () => { \
    if (globalThis.__coverage__ && globalThis.__laravelTiaIstanbul) { \
        globalThis.__laravelTiaIstanbul(JSON.stringify(globalThis.__coverage__)); \
    } \
});";
const MAP_FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

static NEXT_FILE: AtomicUsize = AtomicUsize::new(0);
static UNWRITTEN_MARKERS: AtomicUsize = AtomicUsize::new(0);

struct Output {
    coverage: PathBuf,
    sources: PathBuf,
}

type SourceMapUrls = HashMap<(String, String), String>;

/// A page whose JavaScript coverage is being collected, with the source map URL V8 parsed for each script.
#[derive(Debug)]
pub(crate) struct CoveredPage {
    page: Page,
    _session: CDPSession,
    source_maps: Arc<Mutex<SourceMapUrls>>,
}

enum SourceMap {
    None,
    Fetched(String),
    Failed(String),
}

/// Returns where JavaScript coverage goes when a test impact analysis records this process.
fn output() -> Option<&'static Output> {
    static OUTPUT: OnceLock<Option<Output>> = OnceLock::new();
    OUTPUT
        .get_or_init(|| {
            let coverage = PathBuf::from(std::env::var_os(COVERAGE_DIR_ENV)?);
            let sources = std::env::var_os(SOURCES_DIR_ENV)
                .map_or_else(|| coverage.join("sources"), PathBuf::from);
            Some(Output { coverage, sources })
        })
        .as_ref()
}

/// Returns true when this process records JavaScript coverage for a test impact analysis.
pub(crate) fn enabled() -> bool {
    output().is_some()
}

/// Saves the Istanbul counters of every document of `context` when the document is replaced.
pub(crate) async fn prepare(context: &BrowserContext) -> Result<(), playwright_rs::Error> {
    context
        .expose_function(ISTANBUL_BINDING, |arguments| async move {
            if let Some(output) = output() {
                save_istanbul(output, arguments.first().and_then(Value::as_str));
            }
            Value::Null
        })
        .await?;
    context.add_init_script(ISTANBUL_ON_PAGEHIDE).await
}

/// Starts collecting the JavaScript `page` runs across its navigations, and the source map URL of every script it parses.
pub(crate) async fn start(
    context: &BrowserContext,
    page: &Page,
) -> Result<CoveredPage, playwright_rs::Error> {
    let session = context.new_cdp_session(page).await?;
    let source_maps: Arc<Mutex<SourceMapUrls>> = Arc::default();
    let recorded = Arc::clone(&source_maps);
    session.on("Debugger.scriptParsed", move |event| {
        let recorded = Arc::clone(&recorded);
        async move {
            let text = |field: &str| event[field].as_str().unwrap_or_default().to_string();
            recorded
                .lock()
                .expect("the source map lock is never poisoned")
                .insert((text("scriptId"), text("url")), text("sourceMapURL"));
            Ok(())
        }
    });
    session.send("Debugger.enable", None).await?;
    session
        .send("Debugger.setSkipAllPauses", Some(json!({ "skip": true })))
        .await?;
    page.coverage()
        .start_js_coverage(StartJSCoverageOptions::default().reset_on_navigation(false))
        .await?;
    Ok(CoveredPage {
        page: page.clone(),
        _session: session,
        source_maps,
    })
}

/// Writes a marker saying this test's coverage is not complete yet; `finish` removes it once everything is saved.
pub(crate) fn pending() -> Option<PathBuf> {
    output().and_then(|output| {
        mark(
            output,
            "the browser did not finish saving this test's coverage",
        )
    })
}

/// Stops collecting on `pages` and writes what they ran, with each script's source and source map.
pub(crate) async fn finish(pages: Vec<CoveredPage>, pending: Option<PathBuf>) {
    let Some(output) = output() else {
        return;
    };
    for covered in pages {
        let page = &covered.page;
        match page
            .evaluate_value("JSON.stringify(globalThis.__coverage__ ?? null)")
            .await
        {
            Ok(text) => save_istanbul(output, Some(&text)),
            Err(error) => {
                mark(
                    output,
                    &format!("reading the Istanbul counters failed: {error}"),
                );
            }
        }
        match page.coverage().stop_js_coverage().await {
            Ok(entries) => {
                let source_maps = std::mem::take(
                    &mut *covered
                        .source_maps
                        .lock()
                        .expect("the source map lock is never poisoned"),
                );
                save_scripts(output, entries, &source_maps).await;
            }
            Err(error) => {
                mark(output, &format!("stopping the V8 coverage failed: {error}"));
            }
        }
    }
    settle(pending);
}

/// Removes the pending marker, unless a later marker could not be written: then it stays as the trace of the gap.
fn settle(pending: Option<PathBuf>) {
    if let Some(pending) = pending
        && UNWRITTEN_MARKERS.load(Ordering::Relaxed) == 0
    {
        let _ = std::fs::remove_file(pending);
    }
}

fn save_istanbul(output: &Output, text: Option<&str>) {
    let Some(text) = text.filter(|text| *text != "null") else {
        return;
    };
    match serde_json::from_str::<Value>(text) {
        Ok(value) => {
            if let Err(error) = write(&output.coverage, "istanbul", &value) {
                mark(
                    output,
                    &format!("writing the Istanbul counters failed: {error}"),
                );
            }
        }
        Err(error) => {
            mark(
                output,
                &format!("the Istanbul counters do not parse: {error}"),
            );
        }
    }
}

async fn save_scripts(output: &Output, entries: Vec<JSCoverageEntry>, source_maps: &SourceMapUrls) {
    let mut scripts = Vec::with_capacity(entries.len());
    let mut records = Vec::with_capacity(entries.len());
    for entry in entries {
        if entry.url.is_empty() {
            continue;
        }
        // A previous visit may have saved the same script with a different map.
        // Check the parse event before consulting the shared source cache.
        let script = (entry.script_id, entry.url);
        let Some(map_url) = source_maps.get(&script) else {
            mark(
                output,
                &format!("V8 reported no source map URL for {}", script.1),
            );
            continue;
        };
        let url = script.1;
        let Some(source) = entry.source else {
            // TIA needs the generated text to convert V8 offsets to map positions.
            if !map_url.is_empty() {
                mark(
                    output,
                    &format!("V8 omitted the source of mapped script {url}"),
                );
            }
            continue;
        };
        let key = content_key(&url, &source, map_url);
        records.push(script_record(&url, entry.functions, &key));
        scripts.push((url, source, key, map_url));
    }
    if let Err(error) = write(&output.coverage, "v8", &Value::Array(records)) {
        mark(output, &format!("writing the V8 coverage failed: {error}"));
    }
    // Only external maps need an HTTP client. Share its connection pool for this page.
    let client = OnceLock::new();
    for (url, source, key, map_url) in scripts {
        let source_file = output.sources.join(format!("{key}.json"));
        if source_file.exists() {
            continue;
        }
        let map = match source_map(&url, map_url, &client).await {
            SourceMap::None => Value::Null,
            SourceMap::Fetched(map) => Value::String(map),
            SourceMap::Failed(reason) => {
                mark(
                    output,
                    &format!("the source map of {url} could not be read: {reason}"),
                );
                continue;
            }
        };
        let content = Value::Object(serde_json::Map::from_iter([
            ("url".into(), Value::String(url.clone())),
            ("source".into(), Value::String(source)),
            ("map".into(), map),
        ]));
        if let Err(error) = write_atomically(&source_file, &content) {
            mark(
                output,
                &format!("writing the source of {url} failed: {error}"),
            );
        }
    }
}

fn script_record(url: &str, coverage: Vec<JSFunctionCoverage>, key: &str) -> Value {
    // Move the function names and range arrays into the record. Passing the finished
    // functions back through json! would serialize the entire tree a second time.
    let functions = coverage
        .into_iter()
        .map(|function| {
            let ranges = function
                .ranges
                .into_iter()
                .map(|range| {
                    Value::Array(vec![
                        Value::from(range.start_offset as i64),
                        Value::from(range.end_offset as i64),
                        Value::from(range.count),
                    ])
                })
                .collect();
            Value::Object(serde_json::Map::from_iter([
                ("name".into(), Value::String(function.function_name)),
                ("ranges".into(), Value::Array(ranges)),
            ]))
        })
        .collect();
    Value::Object(serde_json::Map::from_iter([
        ("url".into(), Value::from(url)),
        ("source".into(), Value::from(key)),
        ("functions".into(), Value::Array(functions)),
    ]))
}

/// Resolves the source map URL V8 parsed for a script: none, an inline `data:` URL kept as is, or one fetched over HTTP.
async fn source_map(url: &str, reference: &str, client: &OnceLock<reqwest::Client>) -> SourceMap {
    if reference.is_empty() {
        return SourceMap::None;
    }
    if reference.starts_with("data:") {
        return SourceMap::Fetched(reference.to_string());
    }
    let Some(mut map_url) = reqwest::Url::parse(url)
        .ok()
        .filter(|base| matches!(base.scheme(), "http" | "https"))
        .and_then(|base| base.join(reference).ok())
    else {
        return SourceMap::Failed(format!("{reference} cannot be fetched from {url}"));
    };
    if map_url
        .host_str()
        .is_some_and(|host| host.ends_with(".localhost"))
        && map_url.set_host(Some("127.0.0.1")).is_err()
    {
        return SourceMap::Failed(format!("{map_url} has no loopback address"));
    }
    let response = match client
        .get_or_init(|| crate::loopback::client(Some(MAP_FETCH_TIMEOUT)))
        .get(map_url)
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => return SourceMap::Failed(error.to_string()),
    };
    if !response.status().is_success() {
        return SourceMap::Failed(format!("HTTP {}", response.status()));
    }
    match response.text().await {
        Ok(map) => SourceMap::Fetched(map),
        Err(error) => SourceMap::Failed(error.to_string()),
    }
}

fn content_key(url: &str, source: &str, map_url: &str) -> String {
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    source.hash(&mut hasher);
    map_url.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Records in the test's coverage directory that part of its coverage was lost, and why.
fn mark(output: &Output, reason: &str) -> Option<PathBuf> {
    match write(&output.coverage, "incomplete", &json!({ "reason": reason })) {
        Ok(file) => Some(file),
        Err(error) => {
            UNWRITTEN_MARKERS.fetch_add(1, Ordering::Relaxed);
            eprintln!(
                "laravel-browser: JavaScript coverage is incomplete ({reason}) and the marker could not be written: {error}"
            );
            None
        }
    }
}

fn write(directory: &Path, kind: &str, value: &Value) -> std::io::Result<PathBuf> {
    let file = directory.join(format!(
        "{kind}-{}-{}.json",
        std::process::id(),
        NEXT_FILE.fetch_add(1, Ordering::Relaxed)
    ));
    write_atomically(&file, value)?;
    Ok(file)
}

fn write_atomically(file: &Path, value: &Value) -> std::io::Result<()> {
    if let Some(directory) = file.parent() {
        std::fs::create_dir_all(directory)?;
    }
    let temporary = file.with_extension(format!(
        "{}.{}.tmp",
        std::process::id(),
        NEXT_FILE.fetch_add(1, Ordering::Relaxed)
    ));
    // Stream large bundles and maps without allocating a second JSON-sized string.
    let written = std::fs::File::create(&temporary)
        .and_then(|file| {
            let mut writer = BufWriter::new(file);
            serde_json::to_writer(&mut writer, value)?;
            writer.flush()
        })
        .and_then(|()| std::fs::rename(&temporary, file));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(dir: &Path) -> Output {
        Output {
            coverage: dir.join("coverage"),
            sources: dir.join("sources"),
        }
    }

    fn entry(url: &str, source: &str) -> JSCoverageEntry {
        serde_json::from_value(json!({
            "url": url,
            "scriptId": "1",
            "source": source,
            "functions": [{
                "functionName": "LoginPage",
                "isBlockCoverage": false,
                "ranges": [{ "startOffset": 0, "endOffset": 20, "count": 2 }]
            }]
        }))
        .unwrap()
    }

    fn files(dir: &Path, prefix: &str) -> Vec<Value> {
        let mut found: Vec<Value> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
                    .map(|e| {
                        serde_json::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap()
                    })
                    .collect()
            })
            .unwrap_or_default();
        found.sort_by_key(Value::to_string);
        found
    }

    fn parsed(entries: &[(&str, &str)]) -> SourceMapUrls {
        entries
            .iter()
            .map(|(url, map)| (("1".to_string(), url.to_string()), map.to_string()))
            .collect()
    }

    fn saved_source(output: &Output, url: &str, source: &str, map_url: &str) -> Option<Value> {
        let key = content_key(url, source, map_url);
        let text = std::fs::read_to_string(output.sources.join(format!("{key}.json"))).ok()?;
        Some(serde_json::from_str(&text).unwrap())
    }

    #[test]
    fn coverage_preserves_anonymous_functions_and_unexecuted_blocks() {
        let functions = serde_json::from_value(json!([
            {"functionName": "", "isBlockCoverage": true, "ranges": [
                {"startOffset": 0, "endOffset": 31, "count": 3},
                {"startOffset": 8, "endOffset": 17, "count": 0}
            ]},
            {"functionName": "λ", "isBlockCoverage": false, "ranges": []}
        ]))
        .unwrap();
        assert_eq!(
            script_record("app.js", functions, "key"),
            json!({
                "url":"app.js", "source":"key", "functions":[
                    {"name":"", "ranges":[[0,31,3],[8,17,0]]},
                    {"name":"λ", "ranges":[]}
                ]
            })
        );
    }

    #[tokio::test]
    async fn writes_the_files_laravel_tia_reads() {
        let dir = tempfile::tempdir().unwrap();
        let output = output(dir.path());
        let webpack = "webpack-internal:///./app/login/page.js";
        let inline = "data:application/json;base64,e30=";
        save_scripts(
            &output,
            vec![
                entry(webpack, "function LoginPage(){}"),
                entry("http://127.0.0.1:1/plain.js", "function a(){}"),
            ],
            &parsed(&[(webpack, inline), ("http://127.0.0.1:1/plain.js", "")]),
        )
        .await;
        let key = content_key(webpack, "function LoginPage(){}", inline);
        let v8 = files(&output.coverage, "v8-");
        assert_eq!(v8.len(), 1);
        assert!(v8[0].as_array().unwrap().contains(&json!({
            "url": webpack,
            "source": key,
            "functions": [{ "name": "LoginPage", "ranges": [[0, 20, 2]] }]
        })));
        assert_eq!(
            saved_source(&output, webpack, "function LoginPage(){}", inline),
            Some(json!({ "url": webpack, "source": "function LoginPage(){}", "map": inline }))
        );
        assert_eq!(
            saved_source(&output, "http://127.0.0.1:1/plain.js", "function a(){}", ""),
            Some(
                json!({ "url": "http://127.0.0.1:1/plain.js", "source": "function a(){}", "map": null })
            )
        );
        assert!(files(&output.coverage, "incomplete-").is_empty());
    }

    #[tokio::test]
    async fn changed_map_reference_keeps_both_versions_of_the_same_script() {
        let dir = tempfile::tempdir().unwrap();
        let output = output(dir.path());
        let url = "webpack-internal:///app.js";
        let source = "function a(){}";
        let inline = "data:application/json;base64,e30=";
        for reference in ["", inline] {
            save_scripts(
                &output,
                vec![entry(url, source)],
                &parsed(&[(url, reference)]),
            )
            .await;
        }
        let records = files(&output.coverage, "v8-");
        assert_eq!(records.len(), 2);
        assert_ne!(records[0][0]["source"], records[1][0]["source"]);
        let sources = files(&output.sources, "");
        assert_eq!(sources.len(), 2);
        assert!(sources.iter().any(|source| source["map"] == inline));
        assert!(sources.iter().any(|source| source["map"].is_null()));
    }

    #[tokio::test]
    async fn a_cached_script_does_not_hide_a_missing_parse_event() {
        let dir = tempfile::tempdir().unwrap();
        let output = output(dir.path());
        let url = "webpack-internal:///app.js";
        save_scripts(&output, vec![entry(url, "a()")], &parsed(&[(url, "")])).await;
        save_scripts(&output, vec![entry(url, "a()")], &SourceMapUrls::new()).await;
        assert_eq!(files(&output.coverage, "incomplete-").len(), 1);
    }

    #[tokio::test]
    async fn only_external_maps_open_a_connection_and_it_is_reused() {
        use axum::{Router, extract::ConnectInfo, routing::get};
        use std::net::SocketAddr;

        let client = OnceLock::new();
        assert!(matches!(
            source_map("app.js", "", &client).await,
            SourceMap::None
        ));
        assert!(matches!(
            source_map("app.js", "data:,{}", &client).await,
            SourceMap::Fetched(_)
        ));
        assert!(client.get().is_none());

        // The application installs the TLS provider used by the loopback client.
        let _app = laravel::Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .create();
        // The peer address includes the client's ephemeral port, unique to this connection.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/app.js", listener.local_addr().unwrap());
        let app = Router::new().fallback(get(
            |ConnectInfo(peer): ConnectInfo<SocketAddr>| async move { peer.to_string() },
        ));
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        let first = source_map(&base, "first.map", &client).await;
        let second = source_map(&base, "second.map", &client).await;
        server.abort();
        assert!(
            matches!((first, second), (SourceMap::Fetched(a), SourceMap::Fetched(b)) if a == b)
        );
    }

    #[tokio::test]
    async fn a_source_map_that_cannot_be_fetched_is_not_cached_and_marks_the_gap() {
        let dir = tempfile::tempdir().unwrap();
        let output = output(dir.path());
        let url = "webpack-internal:///./lib/a.js";
        save_scripts(
            &output,
            vec![entry(url, "function a(){}")],
            &parsed(&[(url, "a.js.map")]),
        )
        .await;
        assert_eq!(
            saved_source(&output, url, "function a(){}", "a.js.map"),
            None
        );
        let gaps = files(&output.coverage, "incomplete-");
        assert_eq!(gaps.len(), 1);
        assert!(gaps[0]["reason"].as_str().unwrap().contains("a.js"));
    }

    #[tokio::test]
    async fn missing_source_for_a_mapped_script_marks_a_gap() {
        let dir = tempfile::tempdir().unwrap();
        let output = output(dir.path());
        let url = "webpack-internal:///./lib/absent.js";
        let mut missing = entry(url, "ignored");
        missing.source = None;
        let mut plain = entry("plain.js", "ignored");
        plain.source = None;
        save_scripts(
            &output,
            vec![missing, plain],
            &parsed(&[(url, "data:,{}"), ("plain.js", "")]),
        )
        .await;
        let gaps = files(&output.coverage, "incomplete-");
        assert_eq!(gaps.len(), 1);
        assert!(gaps[0]["reason"].as_str().unwrap().contains("absent.js"));
    }

    #[tokio::test]
    async fn a_script_v8_reported_no_parse_for_marks_the_gap() {
        let dir = tempfile::tempdir().unwrap();
        let output = output(dir.path());
        save_scripts(
            &output,
            vec![entry("http://127.0.0.1:1/late.js", "function a(){}")],
            &SourceMapUrls::new(),
        )
        .await;
        let gaps = files(&output.coverage, "incomplete-");
        assert_eq!(gaps.len(), 1);
        assert!(gaps[0]["reason"].as_str().unwrap().contains("late.js"));
    }

    #[test]
    fn large_escaped_source_round_trips_and_failed_rename_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("source.json");
        let value = json!({"source": "Málaga 東京\n\"\\".repeat(8192)});
        write_atomically(&file, &value).unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved, value);
        let blocked = dir.path().join("blocked.json");
        std::fs::create_dir(&blocked).unwrap();
        assert!(write_atomically(&blocked, &value).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn concurrent_writes_of_one_file_publish_valid_json() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("shared.json");
        std::thread::scope(|scope| {
            for size in [1, 50_000] {
                let file = &file;
                scope.spawn(move || {
                    for _ in 0..50 {
                        write_atomically(file, &json!({ "map": "x".repeat(size) })).unwrap();
                    }
                });
            }
        });
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(serde_json::from_str::<Value>(&text).is_ok());
    }

    #[test]
    fn the_pending_marker_stays_when_a_later_marker_cannot_be_written() {
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, "a file, not a directory").unwrap();
        let unwritable = Output {
            coverage: blocked.join("coverage"),
            sources: blocked.join("sources"),
        };
        let pending = dir.path().join("incomplete-pending.json");
        std::fs::write(&pending, "{}").unwrap();
        assert!(mark(&unwritable, "lost").is_none());
        settle(Some(pending.clone()));
        assert!(pending.exists());
    }
}
