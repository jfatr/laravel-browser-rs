use std::borrow::Cow;

/// The header a frontend may forward to name the lane explicitly, as the port of the test's server.
pub const HEADER: &str = "x-laravel-lane";

/// The host that routes the frontend's requests back to the test serving on `port`, such as
/// `app-w52811.localhost`.
pub(crate) fn host(subdomain: &str, port: u16) -> String {
    format!("{subdomain}-w{port}.localhost")
}

/// The lane's port in a host, `Host` value or URL such as `http://app-w52811.localhost:3101/x`.
pub(crate) fn port_in(value: &str) -> Option<u16> {
    let host = host_in(value)?;
    let label = host.split('.').next()?;
    let (_, port) = label.rsplit_once("-w")?;
    port.parse().ok()
}

/// The lane host in a host, `Host` value or URL, without scheme, port or path.
pub(crate) fn host_in(value: &str) -> Option<String> {
    let rest = value.split_once("://").map_or(value, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority
        .rsplit_once(':')
        .map_or(authority, |(host, port)| {
            if port.chars().all(|character| character.is_ascii_digit()) {
                host
            } else {
                authority
            }
        });
    let host = host.to_ascii_lowercase();
    let label = host.split('.').next()?;
    let (_, port) = label.rsplit_once("-w")?;
    (!port.is_empty() && port.chars().all(|character| character.is_ascii_digit())).then_some(host)
}

/// The URL without the lane its host names, the same for every test: `http://app.localhost:3101/x`
/// for `http://app-w52811.localhost:3101/x`. Any other URL comes back as it is.
pub(crate) fn without_lane(url: &str) -> Cow<'_, str> {
    let lane = || {
        let start = url.find("://")? + 3;
        let host = url[start..].split(['/', '?', '#', ':']).next()?;
        let (subdomain, port) = host.strip_suffix(".localhost")?.rsplit_once("-w")?;
        port.parse::<u16>().ok()?;
        Some((start + subdomain.len(), "-w".len() + port.len()))
    };
    match lane() {
        Some((at, length)) => Cow::Owned(format!("{}{}", &url[..at], &url[at + length..])),
        None => Cow::Borrowed(url),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_port_is_read_from_hosts_and_urls() {
        assert_eq!(port_in("app-w52811.localhost"), Some(52811));
        assert_eq!(port_in("app-w52811.localhost:3101"), Some(52811));
        assert_eq!(
            port_in("http://app-w52811.localhost:3101/users?x=1"),
            Some(52811)
        );
        assert_eq!(port_in("http://my-app-w7.localhost/"), Some(7));
    }

    #[test]
    fn only_the_lane_of_a_frontend_url_is_left_out() {
        assert_eq!(
            without_lane("http://my-app-w52811.localhost:3101/a-w1.js?x=1"),
            "http://my-app.localhost:3101/a-w1.js?x=1"
        );
        for url in [
            "http://127.0.0.1:3101/app-w1.localhost/a.js",
            "http://app-w1.example.com/a.js",
            "http://app-w99999.localhost/a.js",
            "webpack-internal:///./app-w1.localhost/a.js",
        ] {
            assert_eq!(without_lane(url), url);
        }
    }

    #[test]
    fn hosts_without_a_lane_have_no_port() {
        assert_eq!(port_in("localhost:3101"), None);
        assert_eq!(port_in("http://127.0.0.1:9899/api"), None);
        assert_eq!(port_in("app-wx.localhost"), None);
        assert_eq!(port_in("app-w.localhost"), None);
        assert_eq!(port_in("app-w99999.localhost"), None);
    }

    #[test]
    fn the_lane_host_drops_scheme_port_and_path() {
        assert_eq!(
            host_in("http://App-W12.localhost:3101/x").as_deref(),
            Some("app-w12.localhost")
        );
        assert_eq!(host("app", 12), "app-w12.localhost");
    }
}
