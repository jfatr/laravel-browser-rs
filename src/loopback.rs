use std::time::Duration;

/// An HTTP client for services on this machine: no system proxy, no redirects followed.
pub(crate) fn client(timeout: Option<Duration>) -> reqwest::Client {
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none());
    if let Some(timeout) = timeout {
        builder = builder.timeout(timeout);
    }
    builder.build().expect("a loopback client builds")
}
