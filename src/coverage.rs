use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use playwright_rs::protocol::{JSCoverageEntry, Page, StartJSCoverageOptions};
use serde_json::{Value, json};

pub(crate) const COVERAGE_DIR_ENV: &str = "LARAVEL_TIA_JS_COVERAGE_DIR";
pub(crate) const SOURCES_DIR_ENV: &str = "LARAVEL_TIA_JS_SOURCES_DIR";
const SOURCE_MAP_MARKER: &str = "sourceMappingURL=";

struct Output {
    coverage: PathBuf,
    sources: PathBuf,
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

/// Starts collecting the JavaScript `page` runs, across its navigations.
pub(crate) async fn start(page: &Page) -> Result<(), playwright_rs::Error> {
    page.coverage()
        .start_js_coverage(StartJSCoverageOptions::default().reset_on_navigation(false))
        .await
}

/// Stops collecting on `pages` and writes what they ran, with each script's source and source map.
pub(crate) async fn finish(pages: Vec<Page>) {
    let Some(output) = output() else {
        return;
    };
    for page in pages {
        let istanbul = page
            .evaluate_value("JSON.stringify(globalThis.__coverage__ ?? null)")
            .await
            .ok();
        let Ok(entries) = page.coverage().stop_js_coverage().await else {
            continue;
        };
        let scripts = write_scripts(output, entries).await;
        write(&output.coverage, "v8", &Value::Array(scripts));
        if let Some(istanbul) = istanbul.filter(|text| text != "null")
            && let Ok(value) = serde_json::from_str::<Value>(&istanbul)
        {
            write(&output.coverage, "istanbul", &value);
        }
    }
}

async fn write_scripts(output: &Output, entries: Vec<JSCoverageEntry>) -> Vec<Value> {
    let mut scripts = Vec::new();
    for entry in entries {
        let Some(source) = entry.source else {
            continue;
        };
        if !entry.url.starts_with("http") {
            continue;
        }
        let key = content_key(&entry.url, &source);
        let source_file = output.sources.join(format!("{key}.json"));
        if !source_file.exists() {
            let map = source_map(&entry.url, &source).await;
            write_atomically(
                &source_file,
                &json!({ "url": entry.url, "source": source, "map": map }),
            );
        }
        let functions: Vec<Value> = entry
            .functions
            .iter()
            .map(|function| {
                let ranges: Vec<[i64; 3]> = function
                    .ranges
                    .iter()
                    .map(|range| {
                        [
                            range.start_offset as i64,
                            range.end_offset as i64,
                            range.count,
                        ]
                    })
                    .collect();
                json!({ "name": function.function_name, "ranges": ranges })
            })
            .collect();
        scripts.push(json!({ "url": entry.url, "source": key, "functions": functions }));
    }
    scripts
}

/// Fetches the external source map a script names, or `None` when it has none or it is inline.
async fn source_map(url: &str, source: &str) -> Option<String> {
    let reference = source
        .rsplit_once(SOURCE_MAP_MARKER)?
        .1
        .lines()
        .next()?
        .trim();
    if reference.starts_with("data:") {
        return None;
    }
    let base = reqwest::Url::parse(url).ok()?;
    let mut map_url = base.join(reference).ok()?;
    if map_url
        .host_str()
        .is_some_and(|host| host.ends_with(".localhost"))
    {
        map_url.set_host(Some("127.0.0.1")).ok()?;
    }
    let response = crate::loopback::client(Some(std::time::Duration::from_secs(30)))
        .get(map_url)
        .send()
        .await
        .ok()?;
    response
        .status()
        .is_success()
        .then_some(response)?
        .text()
        .await
        .ok()
}

fn content_key(url: &str, source: &str) -> String {
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    source.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn write(directory: &Path, kind: &str, value: &Value) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let file = directory.join(format!(
        "{kind}-{}-{}.json",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    write_atomically(&file, value);
}

fn write_atomically(file: &Path, value: &Value) {
    let Some(directory) = file.parent() else {
        return;
    };
    if std::fs::create_dir_all(directory).is_err() {
        return;
    }
    let temporary = file.with_extension(format!("{}.tmp", std::process::id()));
    if std::fs::write(&temporary, value.to_string()).is_ok() {
        let _ = std::fs::rename(&temporary, file);
    }
}
