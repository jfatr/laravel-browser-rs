#!/usr/bin/env bash
# The size and the clean build time of the smallest program that clicks a link on each engine, and of
# this crate with and without the feature: benches/engines/sizes.sh. Needs the crates to be downloaded.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
export PLAYWRIGHT_SKIP_DRIVER_DOWNLOAD=1 CARGO_INCREMENTAL=0
mkdir -p "$work"/{playwright,direct}/src
for engine in playwright direct; do
    cp "$root/Cargo.lock" "$work/$engine/"
    printf '[package]\nname = "%s"\nversion = "0.0.0"\nedition = "2024"\n[workspace]\n[dependencies]\ntokio = { version = "1", features = ["rt-multi-thread", "macros", "sync", "time"] }\n' "$engine" > "$work/$engine/Cargo.toml"
done
printf 'playwright-rs = { version = "0.21", default-features = false, features = ["ring", "native-tls"] }\n' >> "$work/playwright/Cargo.toml"
printf 'base64 = "0.23"\nserde_json = "1"\nthiserror = "2"\n' >> "$work/direct/Cargo.toml"
cat > "$work/playwright/src/main.rs" <<'RS'
use playwright_rs::protocol::Playwright;
#[tokio::main]
async fn main() -> Result<(), playwright_rs::Error> {
    let playwright = Playwright::launch().await?;
    let browser = playwright.chromium().launch().await?;
    let context = browser.new_context().await?;
    let page = context.new_page().await?;
    page.goto("data:text/html,<a href='%23x'>Go</a>", None).await?;
    page.locator("a").click(None).await?;
    println!("{}", page.locator("a").inner_text().await?);
    browser.close().await
}
RS
cat > "$work/direct/src/main.rs" <<RS
#[allow(dead_code, unused_imports)]
#[path = "$root/src/direct/mod.rs"]
mod direct;
#[tokio::main]
async fn main() -> Result<(), direct::Error> {
    let context = direct::Browser::shared()?.context("").await?;
    let page = context.page();
    page.goto("data:text/html,<a href='%23x'>Go</a>").await?;
    page.click("a").await?;
    println!("{}", page.text("a").await?);
    Ok(())
}
RS
build() { # a name, the folder and the arguments
    local name=$1 folder=$2 start end
    shift 2
    start=$(date +%s.%N)
    (cd "$folder" && CARGO_TARGET_DIR="$work/target-$name" cargo build --release --offline --quiet "$@")
    end=$(date +%s.%N)
    printf '%s: clean release build %.1f s' "$name" "$(echo "$end - $start" | bc)"
}
for engine in playwright direct; do
    build "$engine" "$work/$engine"
    binary="$work/target-$engine/release/$engine"
    whole=$(wc -c < "$binary")
    strip "$binary"
    stripped=$(wc -c < "$binary")
    # Each on a line of its own, so that one that fails ends the script.
    crates=$(cd "$work/$engine" && cargo tree --offline --prefix none --no-dedupe -e normal,build | sort -u | wc -l)
    printed=$("$binary")
    [[ $printed == Go ]] || { echo ", but it printed: $printed" >&2; exit 1; }
    echo ", $((crates)) crates, binary $((whole / 1024)) KiB, stripped $((stripped / 1024)) KiB"
done
if [[ ${1:-} != --small ]]; then
    build crate "$root"; echo
    build crate-with-direct "$root" --features direct-chrome; echo
fi
