use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;

use crate::{Error, driver, lane, loopback, machine};

const IDENTITY_PATH: &str = "/__laravel-browser/bridge";
const IDENTITY: &str = "laravel-browser";
const HOP_BY_HOP: [HeaderName; 4] = [
    header::CONNECTION,
    header::TRANSFER_ENCODING,
    header::UPGRADE,
    HeaderName::from_static("keep-alive"),
];
const X_FORWARDED_HOST: HeaderName = HeaderName::from_static("x-forwarded-host");
const X_FORWARDED_PROTO: HeaderName = HeaderName::from_static("x-forwarded-proto");
const KEEPER_INTERVAL: Duration = Duration::from_millis(200);
const READY_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(unix)]
const LISTEN_BACKLOG: u32 = 1024;

static KEPT: Mutex<BTreeMap<u16, Kept>> = Mutex::new(BTreeMap::new());

struct Kept {
    routing: Routing,
    keeper: tokio::task::AbortHandle,
    _record: File,
}

/// How the bridge finds the lane of a request that comes from the frontend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Routing {
    pub(crate) headers: Vec<HeaderName>,
    pub(crate) forward_lane_host: bool,
}

/// Join the bridge on `port` for as long as this process lives, and wait until one answers there.
///
/// Every process using the port listens on it at once, so none leaves a gap when it exits. They
/// agree on its routing through a record file each holds a shared lock on; a process routing
/// another way can't join.
pub(crate) async fn ensure(port: u16, routing: Routing) -> Result<(), Error> {
    driver::run(async move {
        let fingerprint = routing.fingerprint();
        join(port, &routing)?;

        let deadline = Instant::now() + READY_TIMEOUT;
        loop {
            match bridge_on(port).await {
                Some(answered) if answered == fingerprint => return Ok(()),
                Some(_) => {
                    leave(port);
                    return Err(Error::BridgeRoutingConflict { port });
                }
                None => {}
            }
            if Instant::now() >= deadline {
                return Err(Error::BridgePortTaken {
                    port,
                    reason: format!(
                        "no laravel-browser bridge answered on it within {READY_TIMEOUT:?}"
                    ),
                });
            }
            tokio::time::sleep(KEEPER_INTERVAL).await;
        }
    })
    .await
}

impl Routing {
    fn fingerprint(&self) -> String {
        let headers: Vec<&str> = self.headers.iter().map(HeaderName::as_str).collect();
        format!("{};lane-host={}", headers.join(","), self.forward_lane_host)
    }
}

fn join(port: u16, routing: &Routing) -> Result<(), Error> {
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(kept) = kept.get(&port) {
        return if kept.routing == *routing {
            Ok(())
        } else {
            Err(Error::BridgeRoutingConflict { port })
        };
    }

    let taken = |reason: String| Error::BridgePortTaken { port, reason };
    let record = agree_on_routing(port, &routing.fingerprint()).map_err(|error| match error {
        Agreement::Conflict => Error::BridgeRoutingConflict { port },
        Agreement::Io(error) => taken(format!("its routing record couldn't be used: {error}")),
    })?;
    let listener = listen(port).map_err(|error| taken(error.to_string()))?;
    let keeper = tokio::spawn(keep(port, routing.clone(), listener)).abort_handle();
    kept.insert(
        port,
        Kept {
            routing: routing.clone(),
            keeper,
            _record: record,
        },
    );
    Ok(())
}

fn leave(port: u16) {
    if let Some(kept) = KEPT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&port)
    {
        kept.keeper.abort();
    }
}

enum Agreement {
    Conflict,
    Io(std::io::Error),
}

/// Lock the port's routing record shared, writing `fingerprint` first when no live process holds it.
fn agree_on_routing(port: u16, fingerprint: &str) -> Result<File, Agreement> {
    let mut record = machine::open_shared(&format!("laravel-browser-bridge-{port}.routing"))
        .map_err(Agreement::Io)?;
    match record.try_lock() {
        Ok(()) => {
            record.set_len(0).map_err(Agreement::Io)?;
            record
                .write_all(fingerprint.as_bytes())
                .map_err(Agreement::Io)?;
            record.unlock().map_err(Agreement::Io)?;
        }
        Err(TryLockError::WouldBlock) => {}
        Err(TryLockError::Error(error)) => return Err(Agreement::Io(error)),
    }
    record.lock_shared().map_err(Agreement::Io)?;
    let mut agreed = String::new();
    record.seek(SeekFrom::Start(0)).map_err(Agreement::Io)?;
    record.read_to_string(&mut agreed).map_err(Agreement::Io)?;
    if agreed == fingerprint {
        Ok(record)
    } else {
        Err(Agreement::Conflict)
    }
}

#[cfg(unix)]
fn listen(port: u16) -> std::io::Result<Option<tokio::net::TcpListener>> {
    shared_listener(port).map(Some)
}

#[cfg(unix)]
fn shared_listener(port: u16) -> std::io::Result<tokio::net::TcpListener> {
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.set_reuseaddr(true)?;
    socket.set_reuseport(true)?;
    socket.bind((Ipv4Addr::LOCALHOST, port).into())?;
    socket.listen(LISTEN_BACKLOG)
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps)]
fn listen(_port: u16) -> std::io::Result<Option<tokio::net::TcpListener>> {
    Ok(None)
}

async fn keep(port: u16, routing: Routing, mut listener: Option<tokio::net::TcpListener>) {
    let identity = format!("{IDENTITY} {}", routing.fingerprint());
    let state = Arc::new((loopback::client(None), routing));
    loop {
        let bound = match listener.take() {
            Some(bound) => Some(bound),
            None => rebind(port).await,
        };
        if let Some(bound) = bound {
            let router = axum::Router::new()
                .route(IDENTITY_PATH, {
                    let identity = identity.clone();
                    axum::routing::get(|| async move { identity })
                })
                .fallback(forward)
                .with_state(Arc::clone(&state));
            let _ = axum::serve(
                bound,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        }
        tokio::time::sleep(KEEPER_INTERVAL).await;
    }
}

#[cfg(unix)]
async fn rebind(port: u16) -> Option<tokio::net::TcpListener> {
    shared_listener(port).ok()
}

#[cfg(not(unix))]
async fn rebind(port: u16) -> Option<tokio::net::TcpListener> {
    tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .ok()
}

/// The routing fingerprint of the bridge answering on `port`, if one does.
async fn bridge_on(port: u16) -> Option<String> {
    static PROBE: LazyLock<reqwest::Client> = LazyLock::new(|| {
        // Each probe must make a fresh connection to the port, which may have several listeners.
        loopback::builder()
            .timeout(PROBE_TIMEOUT)
            .pool_max_idle_per_host(0)
            .build()
            .expect("a loopback client builds")
    });
    let response = PROBE
        .get(format!("http://127.0.0.1:{port}{IDENTITY_PATH}"))
        .send()
        .await
        .ok()?;
    let body = response.text().await.ok()?;
    body.strip_prefix(IDENTITY)?
        .strip_prefix(' ')
        .map(str::to_owned)
}

async fn forward(
    State(state): State<Arc<(reqwest::Client, Routing)>>,
    request: Request,
) -> Response {
    let (client, routing) = &*state;
    let Some(port) = lane_of(request.headers(), routing) else {
        return (
            StatusCode::BAD_GATEWAY,
            format!(
                "laravel-browser: the request names no test lane; forward the `{}` header or the lane host to the backend",
                lane::HEADER
            ),
        )
            .into_response();
    };

    let (parts, body) = request.into_parts();
    let path = parts.uri.path_and_query().map_or("/", |path| path.as_str());

    let mut headers = parts.headers.clone();
    headers.remove(header::HOST);
    // A browser that opened the lane host on the bridge itself (an application that serves its
    // own pages) is told to the application as a proxy would, port included, so the URLs and
    // redirects it builds lead back to the browser's origin.
    if !headers.contains_key(X_FORWARDED_HOST)
        && let Some(host) = parts.headers.get(header::HOST)
        && host
            .to_str()
            .is_ok_and(|host| lane::port_in(host).is_some())
    {
        headers.insert(X_FORWARDED_HOST, host.clone());
        headers.insert(X_FORWARDED_PROTO, HeaderValue::from_static("http"));
    }
    if routing.forward_lane_host
        && let Some(host) = lane_host(&parts.headers, routing)
        && let Ok(value) = HeaderValue::from_str(&host)
    {
        headers.insert(header::HOST, value);
    }

    let body = match read_body(body).await {
        Ok(body) => body,
        Err(refused) => return refused.into_response(),
    };
    let url = format!("http://127.0.0.1:{port}{path}");
    relay(client, parts.method, &url, headers, body)
        .await
        .unwrap_or_else(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("laravel-browser: the test on lane {port} didn't answer: {error}"),
            )
                .into_response()
        })
}

/// The whole body of a request, or the answer when it can't be read.
pub(crate) async fn read_body(body: Body) -> Result<Bytes, (StatusCode, &'static str)> {
    axum::body::to_bytes(body, usize::MAX).await.map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "laravel-browser: the request body couldn't be read",
        )
    })
}

/// Send a request on to `url` and stream back its response. Without `Host` in `headers`, the
/// request carries the one of `url`.
pub(crate) async fn relay(
    client: &reqwest::Client,
    method: Method,
    url: &str,
    mut headers: HeaderMap,
    body: Bytes,
) -> Result<Response, reqwest::Error> {
    strip_hop_by_hop(&mut headers);
    headers.remove(header::CONTENT_LENGTH);

    let upstream = client
        .request(method, url)
        .headers(headers)
        .body(body)
        .send()
        .await?;
    let status = upstream.status();
    let mut headers = upstream.headers().clone();
    strip_hop_by_hop(&mut headers);
    let mut response = Response::new(Body::from_stream(upstream.bytes_stream()));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    Ok(response)
}

fn lane_of(headers: &HeaderMap, routing: &Routing) -> Option<u16> {
    headers
        .get(lane::HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok())
        .or_else(|| {
            routing
                .headers
                .iter()
                .filter_map(|name| headers.get(name)?.to_str().ok())
                .find_map(lane::port_in)
        })
}

fn lane_host(headers: &HeaderMap, routing: &Routing) -> Option<String> {
    routing
        .headers
        .iter()
        .filter_map(|name| headers.get(name)?.to_str().ok())
        .find_map(lane::host_in)
}

fn strip_hop_by_hop(headers: &mut HeaderMap) {
    for name in &HOP_BY_HOP {
        headers.remove(name);
    }
}
