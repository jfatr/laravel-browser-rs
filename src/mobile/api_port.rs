use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::{bridge, loopback};

const CASE_HEADER: HeaderName = HeaderName::from_static("x-laravel-test-case");
const BIND_INTERVAL: Duration = Duration::from_millis(20);
/// More than the test before this one has to let go of the port.
const BIND_TIMEOUT: Duration = Duration::from_secs(5);

/// The server a test gives the app, wherever its application runs.
#[derive(Debug, Clone)]
pub(super) struct Backend {
    pub(super) url: String,
    /// The case a pool of servers knows the test by.
    pub(super) case: Option<HeaderValue>,
}

/// The port the app has its API on, for as long as one test holds it.
#[derive(Debug)]
pub(super) struct ApiPort {
    /// The port of this machine it listens on.
    pub(super) port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl ApiPort {
    /// Send what arrives at `port`, or at a free one for 0, to `backend` until this drops.
    pub(super) async fn serve(port: u16, backend: Backend) -> Result<Self, String> {
        let deadline = Instant::now() + BIND_TIMEOUT;
        let listener = loop {
            match tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
                Ok(listener) => break listener,
                Err(error) if Instant::now() >= deadline => {
                    return Err(format!(
                        "couldn't listen on port {port}, where the app has its API: {error}"
                    ));
                }
                Err(_) => tokio::time::sleep(BIND_INTERVAL).await,
            }
        };
        let port = listener
            .local_addr()
            .map_err(|error| format!("couldn't read the port listened on: {error}"))?
            .port();
        let client = loopback::client(None);
        let router = axum::Router::new().fallback(move |request: Request| {
            let (client, backend) = (client.clone(), backend.clone());
            async move { forward(&client, &backend, request).await }
        });
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Self { port, task })
    }
}

impl Drop for ApiPort {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn forward(client: &reqwest::Client, backend: &Backend, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let path = parts.uri.path_and_query().map_or("/", |path| path.as_str());
    let mut headers = parts.headers;
    // A server on this machine is told the host the app opened, so the URLs it makes lead back
    // to this port. Another one may need its own to find the site.
    if !is_local(&backend.url) {
        headers.remove(header::HOST);
    }
    if let Some(case) = &backend.case {
        headers.insert(CASE_HEADER, case.clone());
    }
    let url = format!("{}{path}", backend.url);
    bridge::relay(client, parts.method, &url, headers, body)
        .await
        .unwrap_or_else(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("laravel-browser: the test's server didn't answer: {error}"),
            )
                .into_response()
        })
}

fn is_local(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|url| {
        url.host_str().is_some_and(|host| {
            host == "localhost"
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|address| address.is_loopback())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderMap;

    /// A server that answers with the headers it got.
    async fn echo() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new().fallback(|headers: HeaderMap, body: String| async move {
            let read = |name: &str| {
                headers
                    .get(name)
                    .map_or("-", |value| value.to_str().unwrap())
                    .to_owned()
            };
            format!("{} {} {body}", read("host"), read("x-laravel-test-case"))
        });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        url
    }

    async fn free_port() -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap().port()
    }

    async fn post(port: u16) -> String {
        let response = loopback::client(None)
            .post(format!("http://localhost:{port}/files"))
            .header("x-laravel-test-case", "from-the-app")
            .body("hello")
            .send()
            .await
            .unwrap();
        response.text().await.unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn each_test_gets_the_port_with_its_own_backend_and_case() {
        let port = free_port().await;
        let first = Backend {
            url: echo().await,
            case: Some(HeaderValue::from_static("case-1")),
        };
        let held = ApiPort::serve(port, first).await.unwrap();
        assert_eq!(post(port).await, format!("localhost:{port} case-1 hello"));
        drop(held);

        let second = Backend {
            url: echo().await,
            case: None,
        };
        let _held = ApiPort::serve(port, second).await.unwrap();
        assert_eq!(
            post(port).await,
            format!("localhost:{port} from-the-app hello")
        );
    }

    #[test]
    fn only_addresses_of_this_machine_are_local() {
        for url in ["http://127.0.0.1:1", "http://localhost", "http://[::1]:80"] {
            assert!(is_local(url), "{url}");
        }
        for url in ["https://shop.test", "http://10.0.0.1"] {
            assert!(!is_local(url), "{url}");
        }
    }
}
