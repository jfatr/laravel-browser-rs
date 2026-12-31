//! An opt-in Chromium process scoped to one runner invocation.
use std::io::{self, BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) const KEY: &str = "LARAVEL_BROWSER_SHARED_WS";

// Uses the exact Playwright package shipped with the Rust driver.
const SERVER: &str = include_str!("shared.js");

/// A local Playwright server shared by test processes. Each test opens its
/// own browser context. Drop the owner after the last child has exited.
///
/// Processes that run one after another share one Chromium. When several are
/// connected at the same time it starts more, up to one per four cores and
/// four in total, since one Chromium can't keep up with all of them.
pub struct SharedChromium {
    child: Child,
    endpoint: String,
}

impl std::fmt::Debug for SharedChromium {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedChromium")
            .field("pid", &self.child.id())
            .finish()
    }
}

impl SharedChromium {
    /// Start Chromium on a dynamic loopback port using the configured driver.
    pub fn launch() -> io::Result<Self> {
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        Self::launch_up_to((cores / 4).clamp(1, 4))
    }

    fn launch_up_to(browsers: usize) -> io::Result<Self> {
        let (node, cli) =
            playwright_rs::server::driver::get_driver_executable().map_err(io::Error::other)?;
        let mut command = Command::new(node);
        crate::compile_cache::enable(&mut command);
        let mut child = command
            .arg("-e")
            .arg(SERVER)
            .arg(cli.canonicalize()?)
            .arg(browsers.to_string())
            .env_remove(KEY)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take().unwrap();
        let mut server = Self {
            child,
            endpoint: String::new(),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(BufReader::new(stdout).lines().next().transpose());
        });
        server.endpoint = rx
            .recv_timeout(Duration::from_secs(25))
            .map_err(|_| io::Error::other("Playwright server startup timed out"))??
            .filter(|s| local_endpoint(s))
            .ok_or_else(|| io::Error::other("missing or invalid Playwright endpoint"))?;
        Ok(server)
    }

    /// Configure a child test binary to use this server.
    pub fn attach(&mut self, command: &mut Command) -> io::Result<()> {
        if self.child.try_wait()?.is_some() {
            return Err(io::Error::other("shared Chromium stopped"));
        }
        command.env(KEY, &self.endpoint);
        Ok(())
    }
}

pub(crate) fn local_endpoint(s: &str) -> bool {
    reqwest::Url::parse(s).is_ok_and(|url| {
        url.scheme() == "ws"
            && url.host_str() == Some("127.0.0.1")
            && url.port().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path().len() > 1
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

impl Drop for SharedChromium {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_owner_releases_the_listener() {
        let browser = SharedChromium::launch().unwrap();
        let endpoint = reqwest::Url::parse(&browser.endpoint).unwrap();
        let addr = ("127.0.0.1", endpoint.port().unwrap());
        assert!(std::net::TcpStream::connect(addr).is_ok());
        drop(browser);
        assert!(std::net::TcpStream::connect(addr).is_err());
    }

    #[cfg(unix)]
    mod pool {
        use super::*;
        use std::io::{ErrorKind, Read, Write};
        use std::net::TcpStream;
        use std::sync::{Mutex, MutexGuard, PoisonError};

        /// Each test here runs two Chromium processes. On a small machine, all of them at once
        /// would slow the crate's other tests past their time limits.
        fn one_at_a_time() -> MutexGuard<'static, ()> {
            static TURN: Mutex<()> = Mutex::new(());
            TURN.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn ps(columns: &str) -> String {
            let output = Command::new("ps").args(["-axo", columns]).output().unwrap();
            assert!(output.status.success(), "ps failed");
            String::from_utf8_lossy(&output.stdout).into_owned()
        }

        /// The Node processes serving each further Chromium.
        fn workers(browser: &SharedChromium) -> Vec<String> {
            let server = browser.child.id().to_string();
            ps("pid=,ppid=,args=")
                .lines()
                .filter(|line| line.trim_end().ends_with(" worker"))
                .filter_map(|line| {
                    let mut fields = line.split_whitespace();
                    let pid = fields.next()?;
                    (fields.next()? == server).then(|| pid.to_owned())
                })
                .collect()
        }

        fn signal(name: &str, pid: &str) {
            let kill = Command::new("kill").args([name, pid]).status();
            assert!(kill.unwrap().success());
        }

        /// A process that stays suspended until this drops, also when the test fails: a suspended
        /// worker wouldn't notice that its owner is gone.
        struct Suspended<'a>(&'a str);

        impl<'a> Suspended<'a> {
            fn new(pid: &'a str) -> Self {
                signal("-STOP", pid);
                Self(pid)
            }
        }

        impl Drop for Suspended<'_> {
            fn drop(&mut self) {
                // The test may have killed it.
                let _ = Command::new("kill")
                    .args(["-CONT", self.0])
                    .stderr(Stdio::null())
                    .status();
            }
        }

        /// Wait for something the server does on its own.
        fn eventually<T>(what: &str, check: impl Fn() -> Option<T>) -> T {
            let until = Instant::now() + Duration::from_secs(20);
            loop {
                if let Some(found) = check() {
                    return found;
                }
                assert!(Instant::now() < until, "{what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        /// Ask for a WebSocket, without waiting for the answer.
        fn request(browser: &SharedChromium) -> TcpStream {
            let endpoint = reqwest::Url::parse(&browser.endpoint).unwrap();
            let mut client = TcpStream::connect(("127.0.0.1", endpoint.port().unwrap())).unwrap();
            // What a test process allows for the whole connection, in `driver::shared_browser`.
            client
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            write!(
                client,
                "GET {} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
                 Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
                endpoint.path()
            )
            .unwrap();
            client
        }

        fn connected(mut client: TcpStream) -> TcpStream {
            let mut status = [0; 12];
            client.read_exact(&mut status).unwrap();
            assert_eq!(&status, b"HTTP/1.1 101");
            client
        }

        /// Whether the server closed this client's connection.
        fn closed(client: &mut TcpStream) -> bool {
            client
                .set_read_timeout(Some(Duration::from_millis(500)))
                .unwrap();
            match client.read_to_end(&mut Vec::new()) {
                Err(error) => !matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
                Ok(_) => true,
            }
        }

        #[test]
        fn only_simultaneous_clients_start_another_chromium() {
            let _turn = one_at_a_time();
            let browser = SharedChromium::launch_up_to(2).unwrap();
            for _ in 0..2 {
                drop(connected(request(&browser)));
                std::thread::sleep(Duration::from_millis(200));
            }
            assert!(workers(&browser).is_empty(), "one after another");

            let mut clients = [(); 4].map(|()| connected(request(&browser)));
            let started = workers(&browser);
            assert_eq!(started.len(), 1, "never more than the limit");

            // Only the clients of the Chromium that stops lose their connection.
            signal("-KILL", &started[0]);
            let lost = clients.each_mut().map(closed);
            assert_eq!(lost, [false, true, false, true], "spread over both");
        }

        #[test]
        fn a_chromium_slow_to_start_leaves_its_client_to_the_first_and_serves_later_ones() {
            let _turn = one_at_a_time();
            let browser = SharedChromium::launch_up_to(2).unwrap();
            let _first = connected(request(&browser));
            let second = request(&browser);
            let starting = eventually("no other Chromium", || workers(&browser).pop());
            let suspended = Suspended::new(&starting);
            let _second = connected(second);

            // Once it does start it takes clients again, which end with it.
            drop(suspended);
            eventually("it never launched Chromium", || {
                let parents = ps("ppid=");
                parents.lines().find(|pid| pid.trim() == starting).map(drop)
            });
            let mut later: Vec<_> = (0..30)
                .map(|_| {
                    std::thread::sleep(Duration::from_millis(100));
                    connected(request(&browser))
                })
                .collect();
            assert_eq!(workers(&browser), std::slice::from_ref(&starting));
            signal("-KILL", &starting);
            assert!(later.iter_mut().rev().any(closed));
        }

        #[test]
        fn a_client_is_not_left_waiting_when_its_chromium_stops() {
            let _turn = one_at_a_time();
            let browser = SharedChromium::launch_up_to(2).unwrap();
            let _first = connected(request(&browser));
            drop(connected(request(&browser)));
            std::thread::sleep(Duration::from_millis(200));
            let worker = workers(&browser).pop().unwrap();

            let _suspended = Suspended::new(&worker);
            let mut client = request(&browser);
            std::thread::sleep(Duration::from_millis(200));
            signal("-KILL", &worker);
            assert!(closed(&mut client));

            connected(request(&browser));
        }

        #[test]
        fn the_process_list_never_shows_the_endpoint() {
            let _turn = one_at_a_time();
            let browser = SharedChromium::launch_up_to(2).unwrap();
            let _clients = [(); 2].map(|()| connected(request(&browser)));
            assert_eq!(workers(&browser).len(), 1);

            let endpoint = reqwest::Url::parse(&browser.endpoint).unwrap();
            assert!(!ps("args=").contains(endpoint.path()));
        }

        #[test]
        fn every_chromium_stops_with_the_owner() {
            let _turn = one_at_a_time();
            let browser = SharedChromium::launch_up_to(2).unwrap();
            let _clients = [(); 2].map(|()| connected(request(&browser)));
            let worker = workers(&browser).pop().unwrap();
            drop(browser);
            let alive = Command::new("ps").args(["-p", &worker]).output().unwrap();
            assert!(!alive.status.success());
        }
    }
}
