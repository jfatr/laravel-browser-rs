/// Why a browser test couldn't set up its frontend, bridge or browser.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The bridge port is taken by something that isn't a laravel-browser bridge.
    #[error(
        "port {port} is taken by something that isn't a laravel-browser bridge ({reason}); pick another with `bridge_port`"
    )]
    BridgePortTaken {
        /// The bridge port.
        port: u16,
        /// Why binding failed.
        reason: String,
    },

    /// The frontend's command couldn't start or never answered.
    #[error("the frontend at {url} isn't ready: {reason}\n\nlast lines of {log}:\n{tail}")]
    FrontendUnavailable {
        /// The URL the readiness probe requested.
        url: String,
        /// What went wrong.
        reason: String,
        /// The frontend's log file.
        log: String,
        /// The end of that log.
        tail: String,
    },

    /// Playwright couldn't launch the browser or run an action.
    #[error(transparent)]
    Browser(#[from] playwright_rs::Error),
}
