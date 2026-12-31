//! Browser tests for Laravel for Rust that drive a separate frontend, such as a Next.js app,
//! against the test's own application: its transaction, its fakes and its clock.
//!
//! Each test serves its application on a port of its own, its lane. The browser opens the
//! frontend on `<subdomain>-w<port>.localhost`, and the frontend reaches the backend through one
//! bridge, which sends each request to the lane it came from. One frontend serves every test,
//! including tests that run at the same time.
//!
//! A [`MobileApp`] in the iOS simulator or the Android emulator is driven against the same applications.

mod bridge;
mod browse;
mod compile_cache;
mod coverage;
#[cfg(all(feature = "direct-chrome", unix))]
pub mod direct;
mod driver;
mod error;
mod fake_disk;
mod frontend;
mod idle;
mod lane;
mod loopback;
mod machine;
mod mobile;
mod page;
mod server;
mod shared;
mod warm;
pub use shared::SharedChromium;

pub use self::browse::{Browse, BrowsesFrontend, CaseProxy};
pub use self::error::Error;
pub use self::frontend::Frontend;
pub use self::lane::HEADER as LANE_HEADER;
pub use self::mobile::locator::MobileLocator;
pub use self::mobile::pattern::TextPattern;
pub use self::mobile::screen::Frame;
pub use self::mobile::{Direction, Mobile, MobileApp, OpensMobileApp};
pub use self::page::{ConsoleMessage, Page};
pub use self::server::{BrowserServiceProvider, MarkServedRequests, TestServer};
pub use playwright_rs;
pub use regex::Regex;

/// Run `future` where the browser runs, for Playwright calls made through
/// [`Page::playwright`].
pub async fn run<F>(future: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    driver::run(future).await
}
