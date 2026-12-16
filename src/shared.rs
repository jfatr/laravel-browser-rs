//! An opt-in Chromium process scoped to one runner invocation.
use std::io::{self, BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) const KEY: &str = "LARAVEL_BROWSER_SHARED_WS";

// Use the exact Playwright package shipped with the Rust driver. Closing
// stdin requests shutdown, including when the runner exits unexpectedly.
const SERVER: &str = r#"
const { chromium } = require(require('node:path').dirname(process.argv[1]));
(async () => {
    const done = new Promise(resolve => process.stdin.once('end', resolve));
    process.stdin.resume();
    const browser = await chromium.launchServer({ host: '127.0.0.1', port: 0, timeout: 20000 });
    browser.once('close', () => process.stdin.destroy());
    console.log(browser.wsEndpoint());
    await done;
    await browser.close();
})().catch(err => { console.error(err); process.exit(1); });
"#;

/// A local Playwright server shared by test processes. Each test opens its
/// own browser context. Drop the owner after the last child has exited.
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
        let (node, cli) =
            playwright_rs::server::driver::get_driver_executable().map_err(io::Error::other)?;
        let mut child = Command::new(node)
            .arg("-e")
            .arg(SERVER)
            .arg(cli.canonicalize()?)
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
}
