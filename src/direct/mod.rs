//! An experimental engine that drives Chrome over the DevTools protocol, without Playwright and
//! without Node: this process starts Chrome with `--remote-debugging-pipe` and writes the commands
//! to that pipe itself.
//!
//! It is opt-in (the `direct-chrome` feature), covers the operations a [`Page`] lists and nothing
//! else, and runs on Unix only. [`crate::Page`] keeps using Playwright.
//!
//! ```no_run
//! # async fn example() -> Result<(), laravel_browser::direct::Error> {
//! use laravel_browser::direct::Browser;
//!
//! let context = Browser::shared()?.context("http://127.0.0.1:8000").await?;
//! let page = context.visit("/login").await?;
//! page.fill("#email", "taylor@laravel.com").await?;
//! page.click("text=Sign in").await?;
//! page.assert_path("/dashboard").await?;
//! # Ok(())
//! # }
//! ```
//!
//! This module depends on nothing else in the crate, so `benches/engines/sizes.sh` can compile it alone.
//!
//! The pipe, waiting inside the page and answering once per step follow the ideas of the native
//! browser driver proposed for Laravel's Rust framework (MIT, Copyright (c) Laravel Holdings Inc.).

mod chrome;
mod contents;
mod context;
mod dialogs;
mod downloads;
mod files;
mod frames;
mod keyboard;
mod page;
mod popups;
mod steps;
mod tab;
mod transport;

pub use self::chrome::{Browser, LaunchOptions, find_chrome};
pub use self::contents::StyleTag;
pub use self::context::{Context, ContextOptions, Cookie, Device, HttpCredentials, StorageState};
pub use self::dialogs::{Answer, Dialog};
pub use self::downloads::Download;
pub use self::frames::Frame;
pub use self::page::{Button, Click, ConsoleMessage, Page, Ready, Rect, State};
pub use self::steps::Presence;

/// Why a step of a direct browser test failed.
#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    /// Chrome couldn't start, or stopped.
    #[error("{0}")]
    Chrome(String),
    /// The tab was closed or crashed.
    #[error("the page is closed: {0}")]
    Closed(String),
    /// Chrome refused a command.
    #[error("Chrome refused `{method}`: {message}")]
    Protocol {
        /// The command.
        method: &'static str,
        /// What Chrome answered.
        message: String,
    },
    /// An action's time ran out.
    #[error("timeout: {0}")]
    Timeout(String),
    /// What an assertion expected didn't happen in time.
    #[error("assertion failed: {0}")]
    Assertion(String),
    /// More than one element matches a selector that must name one.
    #[error("{0}")]
    Strict(String),
    /// The selector isn't valid, or uses syntax this engine doesn't have.
    #[error("{0}")]
    Selector(String),
    /// The element can't take the action, however long it waits.
    #[error("{0}")]
    Element(String),
    /// A page didn't load.
    #[error("{0}")]
    Navigation(String),
    /// A script of the test threw.
    #[error("the script failed: {0}")]
    Script(String),
}
