use std::collections::BTreeSet;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use tokio::sync::OnceCell;

use crate::{Error, driver, lane};

const IDENTITY_PATH: &str = "/__laravel-browser/bridge";
const IDENTITY: &str = "laravel-browser";
const HOP_BY_HOP: [HeaderName; 4] = [
    header::CONNECTION,
    header::TRANSFER_ENCODING,
    header::UPGRADE,
    HeaderName::from_static("keep-alive"),
];

static LANES: Mutex<BTreeSet<u16>> = Mutex::new(BTreeSet::new());
static STARTED: OnceCell<()> = OnceCell::const_new();

/// How the bridge finds the lane of a request that comes from the frontend.
#[derive(Debug, Clone)]
pub(crate) struct Routing {
    pub(crate) headers: Vec<HeaderName>,
    pub(crate) forward_lane_host: bool,
}

/// The lane `port` serves until the returned guard drops.
pub(crate) fn register(port: u16) -> LaneGuard {
    LANES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(port);
    LaneGuard(port)
}

#[derive(Debug)]
pub(crate) struct LaneGuard(u16);

impl Drop for LaneGuard {
    fn drop(&mut self) {
        LANES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

/// Serve the bridge on `port` from this process, or use the one another process serves there.
pub(crate) async fn ensure(port: u16, routing: Routing) -> Result<(), Error> {
    driver::run(async move {
        STARTED
            .get_or_try_init(|| async move {
                match tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
                    Ok(listener) => {
                        serve(listener, routing);
                        Ok(())
                    }
                    Err(_) if is_bridge(port).await => Ok(()),
                    Err(error) => Err(Error::BridgePortTaken {
                        port,
                        reason: error.to_string(),
                    }),
                }
            })
            .await?;
        Ok(())
    })
    .await
}

async fn is_bridge(port: u16) -> bool {
    let probe = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build();
    let Ok(probe) = probe else { return false };
    match probe
        .get(format!("http://127.0.0.1:{port}{IDENTITY_PATH}"))
        .send()
        .await
    {
        Ok(response) => response.text().await.is_ok_and(|body| body == IDENTITY),
        Err(_) => false,
    }
}

fn serve(listener: tokio::net::TcpListener, routing: Routing) {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("the bridge's client builds");
    let state = Arc::new((client, routing));
    let router = axum::Router::new()
        .route(IDENTITY_PATH, axum::routing::get(|| async { IDENTITY }))
        .fallback(forward)
        .with_state(state);
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
}

async fn forward(
    State(state): State<Arc<(reqwest::Client, Routing)>>,
    request: Request,
) -> Response {
    let (client, routing) = &*state;
    let Some(port) = lane_of(request.headers(), routing) else {
        return (
            StatusCode::BAD_GATEWAY,
            "laravel-browser: the request names no test lane, and more than one test is running",
        )
            .into_response();
    };

    let (parts, body) = request.into_parts();
    let Ok(body) = axum::body::to_bytes(body, usize::MAX).await else {
        return (
            StatusCode::BAD_REQUEST,
            "laravel-browser: the request body couldn't be read",
        )
            .into_response();
    };
    let path = parts.uri.path_and_query().map_or("/", |path| path.as_str());

    let mut headers = parts.headers.clone();
    strip_hop_by_hop(&mut headers);
    headers.remove(header::HOST);
    if routing.forward_lane_host
        && let Some(host) = lane_host(&parts.headers, routing)
        && let Ok(value) = HeaderValue::from_str(&host)
    {
        headers.insert(header::HOST, value);
    }

    let upstream = client
        .request(parts.method, format!("http://127.0.0.1:{port}{path}"))
        .headers(headers)
        .body(body)
        .send()
        .await;

    match upstream {
        Ok(upstream) => {
            let status = upstream.status();
            let mut headers = upstream.headers().clone();
            strip_hop_by_hop(&mut headers);
            let body = upstream.bytes().await.unwrap_or_default();
            let mut response = Response::new(Body::from(body));
            *response.status_mut() = status;
            *response.headers_mut() = headers;
            response
        }
        Err(error) => (
            StatusCode::BAD_GATEWAY,
            format!("laravel-browser: the test on lane {port} didn't answer: {error}"),
        )
            .into_response(),
    }
}

fn lane_of(headers: &HeaderMap, routing: &Routing) -> Option<u16> {
    if let Some(port) = headers
        .get(lane::HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok())
    {
        return Some(port);
    }

    if let Some(port) = routing
        .headers
        .iter()
        .filter_map(|name| headers.get(name)?.to_str().ok())
        .find_map(lane::port_in)
    {
        return Some(port);
    }

    let lanes = LANES.lock().unwrap_or_else(PoisonError::into_inner);
    (lanes.len() == 1).then(|| *lanes.first().expect("one lane"))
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
    headers.remove(header::CONTENT_LENGTH);
}
