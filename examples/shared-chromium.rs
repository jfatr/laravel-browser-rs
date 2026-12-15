//! Run a Cargo test command with one browser for all integration binaries.
use laravel_browser::SharedChromium;
use std::process::{Command, ExitCode};

fn main() -> std::io::Result<ExitCode> {
    let mut browser = SharedChromium::launch()?;
    let mut tests = Command::new("cargo");
    tests
        .args(["test", "--locked"])
        .args(std::env::args_os().skip(1));
    browser.attach(&mut tests)?;
    let status = tests.status()?;
    Ok(if status.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
