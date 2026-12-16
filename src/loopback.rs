use std::time::Duration;

/// A client builder for services on this machine: no system proxy, no redirects followed.
pub(crate) fn builder() -> reqwest::ClientBuilder {
    // reqwest is built without a crypto provider, and building a client without one panics,
    // even for plain HTTP. A process that never booted Laravel has none yet.
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
}

/// An HTTP client for services on this machine, with an optional timeout for the whole exchange.
pub(crate) fn client(timeout: Option<Duration>) -> reqwest::Client {
    let mut builder = builder();
    if let Some(timeout) = timeout {
        builder = builder.timeout(timeout);
    }
    builder.build().expect("a loopback client builds")
}
