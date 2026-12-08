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

    /// Two frontends share a bridge port but find the test lane in different ways.
    #[error(
        "the laravel-browser bridge on port {port} routes requests by other headers or lane-host setting than this frontend; give this frontend its own `bridge_port`"
    )]
    BridgeRoutingConflict {
        /// The bridge port.
        port: u16,
    },

    /// Something this crate didn't start for this frontend already answers on its port.
    #[error(
        "port {port} is already served by {holder}; stop it, or drop the frontend's `command` to use a server you run yourself"
    )]
    FrontendPortTaken {
        /// The frontend's port.
        port: u16,
        /// What holds the port.
        holder: String,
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
