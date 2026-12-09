use std::fmt::Write as _;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use laravel::Application;
use laravel::Error;
use laravel::errors::{Handled, RecordReports};

/// The application served on a real port during a test, for the browser and the frontend.
///
/// Requests run in the test's application, so they see its fakes, its clock and the rows the test
/// wrote in its transaction, and the test sees what they write. Each request starts like a
/// separate client's: no cookies, session or user from the test.
///
/// The server stops when it's dropped: it accepts no new request, and closes each connection once
/// the request it's serving finishes. An error the application reported while serving fails the
/// test then, unless [`take_reports`](Self::take_reports) took it first. Dropping doesn't wait for
/// the requests still running: [`shutdown`](Self::shutdown) does, and checks their errors too.
#[derive(Debug)]
pub struct TestServer {
    address: SocketAddr,
    reports: RecordReports,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    serving: Option<tokio::task::JoinHandle<()>>,
    grace: Duration,
}

impl TestServer {
    /// Serve `app` on a free port of `127.0.0.1` until the returned server is dropped.
    ///
    /// # Panics
    ///
    /// Panics when the application fails to boot or no port can be bound.
    pub async fn start(app: &Application) -> Self {
        if let Err(error) = app.boot().await {
            panic!("the application failed to boot: {error}");
        }

        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap_or_else(|error| {
                panic!("couldn't bind a port to serve the application: {error}")
            });
        let address = listener
            .local_addr()
            .expect("a bound listener has an address");

        let reports = RecordReports::default();
        let router = recording(app.clone().into_router(), &reports);

        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let serving = tokio::spawn(async move {
            let server = axum::serve(listener, router).with_graceful_shutdown(async move {
                let _ = stopped.await;
            });
            if let Err(error) = server.await {
                panic!("the test server stopped: {error}");
            }
        });

        Self {
            address,
            reports,
            stop: Some(stop),
            serving: Some(serving),
            grace: *app.config().server.shutdown_timeout,
        }
    }

    /// The server's base URL, such as `http://127.0.0.1:52811`.
    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The address the server listens on.
    pub const fn address(&self) -> SocketAddr {
        self.address
    }

    /// The port the server listens on.
    pub const fn port(&self) -> u16 {
        self.address.port()
    }

    /// The errors the application reported while serving so far, which no longer fail the test.
    pub fn take_reports(&self) -> Vec<Arc<Error>> {
        std::mem::take(
            &mut *self
                .reports
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }

    /// Stop the server and wait, up to the `server.shutdown_timeout` setting, for the requests
    /// still running to finish.
    ///
    /// # Panics
    ///
    /// Panics when the application reported errors while serving, those requests' included, or
    /// when requests are still running after the timeout.
    pub async fn shutdown(mut self) {
        self.signal_stop();
        let grace = self.grace;
        let finished = match self.serving.take() {
            Some(serving) => match tokio::time::timeout(grace, serving).await {
                Ok(Err(error)) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
                Ok(_) => true,
                Err(_) => false,
            },
            None => true,
        };

        let reports = self.take_reports();
        assert!(
            finished,
            "the test server still had requests running after {grace:?}{}",
            describe(&reports)
        );
        fail_on(&reports);
    }

    fn signal_stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.signal_stop();

        if !std::thread::panicking() {
            fail_on(&self.take_reports());
        }
    }
}

/// Wraps `router` so each request records what the application reports into `reports`.
fn recording(router: axum::Router, reports: &RecordReports) -> axum::Router {
    let recorded = reports.clone();
    let handled = reports.clone();
    axum::Router::new()
        .fallback_service(router)
        .layer(axum::middleware::map_response(
            move |response: axum::response::Response| {
                let handled = handled.clone();
                async move {
                    if let Some(Handled {
                        error,
                        reported: true,
                    }) = response.extensions().get::<Handled>()
                    {
                        handled
                            .0
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(Arc::clone(error));
                    }
                    response
                }
            },
        ))
        .layer(axum::middleware::map_request(
            move |mut request: axum::extract::Request| {
                let recorded = recorded.clone();
                async move {
                    request.extensions_mut().insert(recorded);
                    request
                }
            },
        ))
}

fn fail_on(reports: &[Arc<Error>]) {
    assert!(
        reports.is_empty(),
        "the application reported errors while serving the test:{}",
        describe(reports)
    );
}

fn describe(reports: &[Arc<Error>]) -> String {
    reports.iter().fold(String::new(), |mut described, error| {
        let _ = write!(described, "\n\n{error} ({})", error.type_name());
        described
    })
}
