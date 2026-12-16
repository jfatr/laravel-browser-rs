use std::time::Duration;

/// An HTTP client for services on this machine: no system proxy, no redirects followed.
pub(crate) fn client(timeout: Option<Duration>) -> reqwest::Client {
    // reqwest is built without a crypto provider, and building a client without one panics,
    // even for plain HTTP. A process that never booted Laravel has none yet.
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none());
    if let Some(timeout) = timeout {
        builder = builder.timeout(timeout);
    }
    builder.build().expect("a loopback client builds")
}
