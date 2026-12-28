//! Runs the scenarios of `tests/engines` on one engine and prints what they took as JSON.
//! `benches/engines/measure.py` runs it for every engine in turns.
//!
//! `engine-bench <engine> <workers> <repeats> <base URL> [prewarm]`. With 0 repeats it only opens the
//! browser and one page. Each worker is a thread with a runtime of its own, as `cargo test` gives them.

#[cfg(unix)]
mod unix;

fn main() {
    #[cfg(unix)]
    unix::main();
    #[cfg(not(unix))]
    panic!("the direct engine runs on Unix only");
}
