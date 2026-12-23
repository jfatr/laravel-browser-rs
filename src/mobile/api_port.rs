use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::{bridge, loopback};

const CASE_HEADER: HeaderName = HeaderName::from_static("x-laravel-test-case");
const BIND_INTERVAL: Duration = Duration::from_millis(20);
/// More than the test before this one has to let go of the port.
const BIND_TIMEOUT: Duration = Duration::from_secs(5);
/// How long closing waits for the requests of the app that are still running.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);

/// What a request holds while the backend answers it. It's gone once the port is closed, so
/// nothing is sent after that.
type Sending = Arc<Mutex<Option<mpsc::Sender<Infallible>>>>;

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
    sending: Sending,
    /// Ends when nothing is being sent.
    sent: mpsc::Receiver<Infallible>,
    pub(super) close_timeout: Duration,
    _serving: JoinSet<()>,
}

impl ApiPort {
    /// Send what arrives at `port`, or at a free one for 0, to `backend` until this drops.
    pub(super) async fn serve(port: u16, backend: Backend) -> Result<Self, String> {
        let listener = bind(Ipv4Addr::LOCALHOST.into(), port).await?;
        let bound = listener
            .local_addr()
            .map_err(|error| format!("couldn't read the port listened on: {error}"))?
            .port();
        let mut listeners = vec![listener];
        // An app that opens `localhost` tries both of its addresses. `adb` uses only the first.
        if port != 0 && has_ipv6().await {
            listeners.push(bind(Ipv6Addr::LOCALHOST.into(), port).await?);
        }

        let (sender, sent) = mpsc::channel(1);
        let sending = Arc::new(Mutex::new(Some(sender)));
        let client = loopback::client(None);
        let router = axum::Router::new().fallback({
            let sending = Arc::clone(&sending);
            move |request: Request| {
                forward(
                    client.clone(),
                    backend.clone(),
                    Arc::clone(&sending),
                    request,
                )
            }
        });
        let mut serving = JoinSet::new();
        for listener in listeners {
            let router = router.clone();
            serving.spawn(async move {
                let _ = axum::serve(listener, router).await;
            });
        }
        Ok(Self {
            port: bound,
            sending,
            sent,
            close_timeout: CLOSE_TIMEOUT,
            _serving: serving,
        })
    }

    /// Send nothing more to the backend, and wait until it begins to answer what it was sent.
    /// What it doesn't answer in time is cut.
    pub(super) fn close(&mut self) -> impl Future<Output = Result<(), String>> + Send + use<> {
        self.stop_sending();
        let mut sent = std::mem::replace(&mut self.sent, mpsc::channel(1).1);
        let timeout = self.close_timeout;
        async move {
            tokio::time::timeout(timeout, sent.recv())
                .await
                .map(drop)
                .map_err(|_| format!("requests of the app were still running after {timeout:?}"))
        }
    }

    fn stop_sending(&self) {
        self.sending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

/// Whether this machine has `::1`. Without it, Linux fails in more than one way.
async fn has_ipv6() -> bool {
    TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).await.is_ok()
}

async fn bind(address: IpAddr, port: u16) -> Result<TcpListener, String> {
    let deadline = Instant::now() + BIND_TIMEOUT;
    loop {
        match TcpListener::bind((address, port)).await {
            Ok(listener) => return Ok(listener),
            Err(error) if Instant::now() >= deadline => {
                return Err(format!(
                    "couldn't listen on {address} port {port}, where the app has its API: {error}; stop what uses it, or build the app with another port and give it to `api_port`"
                ));
            }
            Err(_) => tokio::time::sleep(BIND_INTERVAL).await,
        }
    }
}

impl Drop for ApiPort {
    fn drop(&mut self) {
        self.stop_sending();
    }
}

async fn forward(
    client: reqwest::Client,
    backend: Backend,
    sending: Sending,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let path = parts.uri.path_and_query().map_or("/", |path| path.as_str());
    let mut headers = parts.headers;
    // A server on this machine is told the host the app opened, so the URLs it makes lead back
    // to this port. Another one may need its own to find the site.
    if !is_local(&backend.url) {
        headers.remove(header::HOST);
    }
    if let Some(case) = backend.case {
        headers.insert(CASE_HEADER, case);
    }
    let url = format!("{}{path}", backend.url);
    let body = match bridge::read_body(body).await {
        Ok(body) => body,
        Err(refused) => return refused.into_response(),
    };
    let held = sending
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let Some(held) = held else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "laravel-browser: the test has closed the app",
        )
            .into_response();
    };
    // In a task of its own: an app that stops doesn't cut what it already sent. The port does,
    // when nobody waits for it any more.
    let answer = tokio::spawn(async move {
        tokio::select! {
            answer = bridge::relay(&client, parts.method, &url, headers, body) => {
                answer.map_err(|error| error.to_string())
            }
            () = held.closed() => Err("the test has ended".to_owned()),
        }
    });
    let error = match answer.await {
        Ok(Ok(response)) => return response,
        Ok(Err(error)) => error,
        Err(error) => error.to_string(),
    };
    (
        StatusCode::BAD_GATEWAY,
        format!("laravel-browser: the test's server didn't answer: {error}"),
    )
        .into_response()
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

    const ARRIVAL: Duration = Duration::from_secs(5);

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

    #[tokio::test(flavor = "multi_thread")]
    async fn both_addresses_of_localhost_lead_to_the_test() {
        let port = free_port().await;
        let backend = Backend {
            url: echo().await,
            case: None,
        };
        let held = ApiPort::serve(port, backend.clone()).await.unwrap();
        let ipv6 = has_ipv6().await;
        for address in ["127.0.0.1", "[::1]"]
            .into_iter()
            .take(1 + usize::from(ipv6))
        {
            let url = format!("http://{address}:{port}/");
            let response = loopback::client(None).get(url).send().await.unwrap();
            assert_eq!(response.status(), 200, "{address}");
        }
        drop(held);
        if !ipv6 {
            return;
        }

        let port = free_port().await;
        let _other = TcpListener::bind((Ipv6Addr::LOCALHOST, port))
            .await
            .unwrap();
        let error = ApiPort::serve(port, backend).await.unwrap_err();
        assert!(
            error.contains("::1") && error.contains("api_port"),
            "{error}"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn closing_waits_for_what_was_sent_and_sends_nothing_more() {
        let (arrived, mut arrivals) = mpsc::unbounded_channel();
        let answered = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let app = axum::Router::new().fallback({
            let answered = Arc::clone(&answered);
            move |request: Request| async move {
                arrived.send(request.uri().path().to_owned()).unwrap();
                tokio::time::sleep(Duration::from_millis(300)).await;
                answered.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut port = ApiPort::serve(0, Backend { url, case: None })
            .await
            .unwrap();
        let to = |path: &str| {
            let url = format!("http://127.0.0.1:{}{path}", port.port);
            loopback::client(None).post(url)
        };

        // One whose body is still arriving, and one the backend has. The app drops the second.
        let (mut rest, body) = tokio::io::duplex(64);
        let body = tokio_stream(body);
        let half = tokio::spawn(to("/half").body(reqwest::Body::wrap_stream(body)).send());
        let whole = tokio::spawn(to("/whole").send());
        let arrived = tokio::time::timeout(ARRIVAL, arrivals.recv()).await;
        assert_eq!(arrived.unwrap().as_deref(), Some("/whole"));
        whole.abort();

        port.close().await.unwrap();
        assert!(answered.load(std::sync::atomic::Ordering::SeqCst));
        tokio::io::AsyncWriteExt::write_all(&mut rest, b"end")
            .await
            .unwrap();
        drop(rest);
        assert_eq!(half.await.unwrap().unwrap().status(), 503);
        assert!(arrivals.try_recv().is_err());
    }

    /// A backend that never answers, and tells when it gets a request and when that is cut.
    async fn silent() -> (Backend, mpsc::UnboundedReceiver<&'static str>) {
        let (tell, told) = mpsc::unbounded_channel();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let (mut request, _) = listener.accept().await.unwrap();
                let tell = tell.clone();
                tokio::spawn(async move {
                    let mut read = [0; 1024];
                    tokio::io::AsyncReadExt::read(&mut request, &mut read)
                        .await
                        .unwrap();
                    tell.send("got").unwrap();
                    while let Ok(1..) = tokio::io::AsyncReadExt::read(&mut request, &mut read).await
                    {
                    }
                    tell.send("cut").unwrap();
                });
            }
        });
        (Backend { url, case: None }, told)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_is_never_answered_ends_with_the_port() {
        for closes in [true, false] {
            let (backend, mut told) = silent().await;
            let mut port = ApiPort::serve(0, backend).await.unwrap();
            port.close_timeout = Duration::from_millis(200);
            let url = format!("http://127.0.0.1:{}/", port.port);
            let request = tokio::spawn(loopback::client(None).get(url).send());
            let got = tokio::time::timeout(ARRIVAL, told.recv()).await;
            assert_eq!(got, Ok(Some("got")));

            if closes {
                assert!(port.close().await.unwrap_err().contains("still running"));
            } else {
                drop(port);
            }
            let cut = tokio::time::timeout(ARRIVAL, told.recv()).await;
            assert_eq!(cut, Ok(Some("cut")));
            request.abort();
        }
    }

    fn tokio_stream(
        reader: tokio::io::DuplexStream,
    ) -> impl futures_util::Stream<Item = std::io::Result<Vec<u8>>> {
        futures_util::stream::unfold(reader, |mut reader| async move {
            let mut read = vec![0; 16];
            match tokio::io::AsyncReadExt::read(&mut reader, &mut read).await {
                Ok(0) => None,
                Ok(length) => Some((Ok(read[..length].to_vec()), reader)),
                Err(error) => Some((Err(error), reader)),
            }
        })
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
