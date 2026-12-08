//! Install the browser builds this crate's Playwright driver expects: `cargo run --example install-browsers`.

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    playwright_rs::install_browsers(Some(&["chromium"])).await?;
    Ok(())
}
