//! A frontend outlives the test process that started it, and stops once nobody uses it.
#![cfg(unix)]

use std::net::TcpStream;
use std::process::{Child, Command};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use laravel::Application;
use laravel_browser::{BrowserServiceProvider, BrowsesFrontend, Frontend};

const IDLE: Duration = Duration::from_secs(2);
const FRONTEND: &str = "FRONTEND_IDLE_FRONTEND";
const HOLD: &str = "FRONTEND_IDLE_HOLD";

/// Where a test runs its frontend.
struct Site {
    port: u16,
    bridge_port: u16,
}

const SHARED: Site = Site {
    port: 3186,
    bridge_port: 9885,
};
const FAILING: Site = Site {
    port: 3185,
    bridge_port: 9884,
};

impl Site {
    fn frontend(&self) -> Frontend {
        Frontend::new("tests/fixtures/frontend", self.port)
            .backend_url_env("BACKEND_URL")
            .ready_path("/health")
            .bridge_port(self.bridge_port)
            .idle_timeout(IDLE)
            .log(self.log_path())
    }

    fn log_path(&self) -> String {
        format!(
            "{}/target/laravel-browser/frontend-idle-{}.log",
            env!("CARGO_MANIFEST_DIR"),
            self.port
        )
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.log_path()).unwrap_or_default()
    }

    /// The process that the last command started, if it did.
    fn started(&self) -> Option<String> {
        let log = self.log();
        let (first, _) = log.split_once('\n')?;
        first.strip_prefix("started ").map(str::to_owned)
    }

    fn answers(&self) -> bool {
        TcpStream::connect(("127.0.0.1", self.port)).is_ok()
    }

    /// Start a run and kill it as soon as its frontend has started, long before it answers.
    fn cut_short(&self, frontend: &str) {
        let last = self.started();
        let mut run = run(frontend, false);
        eventually("no frontend started", || {
            self.started().is_some() && self.started() != last
        });
        run.kill().unwrap();
        run.wait().unwrap();
        assert!(!self.answers());
    }
}

static SLOW: LazyLock<Frontend> =
    LazyLock::new(|| SHARED.frontend().command("node", ["slow.mjs", "{port}"]));
static RUNNING: LazyLock<Frontend> = LazyLock::new(|| SHARED.frontend());
static NEVER_ANSWERS: LazyLock<Frontend> = LazyLock::new(|| {
    FAILING
        .frontend()
        .command(
            "node",
            [
                "-e",
                "console.log(`started ${process.pid}`); setInterval(() => {}, 1000)",
            ],
        )
        .timeout(Duration::from_secs(1))
});
static CORRECTED: LazyLock<Frontend> =
    LazyLock::new(|| FAILING.frontend().command("node", ["slow.mjs", "{port}"]));

fn application() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(BrowserServiceProvider);
        })
        .create()
}

#[laravel::test(app = application)]
#[ignore = "the other tests run it in processes of its own"]
async fn a_run(app: Application) {
    let (site, frontend) = match std::env::var(FRONTEND).unwrap().as_str() {
        "slow" => (SHARED, &SLOW),
        "running" => (SHARED, &RUNNING),
        "never answers" => (FAILING, &NEVER_ANSWERS),
        "corrected" => (FAILING, &CORRECTED),
        other => panic!("{other}"),
    };
    let _web = app.browse(frontend).await;
    if std::env::var_os(HOLD).is_some() {
        tokio::time::sleep(IDLE + Duration::from_secs(1)).await;
    }
    assert!(site.answers(), "the frontend stopped while a test used it");
    assert!(!site.log().contains("stopping"), "it was asked to stop");
}

fn run(frontend: &str, hold: bool) -> Child {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--ignored", "--exact", "a_run"])
        .env(FRONTEND, frontend);
    if hold {
        command.env(HOLD, "1");
    }
    command.spawn().unwrap()
}

fn passes(mut run: Child) -> bool {
    run.wait().unwrap().success()
}

fn eventually(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !check() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_frontend_stops_only_when_nobody_uses_it() {
    assert!(!SHARED.answers(), "port {} is free", SHARED.port);
    let _ = std::fs::remove_file(SHARED.log_path());

    // The first one uses the frontend for longer than the idle timeout after the others end.
    // They find it starting, and nobody left who started it.
    SHARED.cut_short("slow");
    let together = [run("slow", true), run("slow", false), run("slow", false)];
    assert_eq!(together.map(passes), [true; 3]);
    let first = SHARED.started();

    // So do later runs, one after another, whether or not they could have started it.
    assert!(passes(run("slow", true)));
    assert!(passes(run("running", true)));
    assert_eq!(SHARED.started(), first, "the runs shared a frontend");

    // It still answers while it stops, but a run starting then gets one that stays.
    eventually("the frontend still runs with nobody using it", || {
        SHARED.log().contains("stopping")
    });
    assert!(SHARED.answers());
    assert!(passes(run("slow", false)));
    assert_ne!(SHARED.started(), first, "it used a frontend being stopped");

    eventually("the frontend still runs with nobody using it", || {
        !SHARED.answers()
    });
}

#[test]
fn a_frontend_that_never_answers_does_not_get_in_the_way() {
    assert!(!FAILING.answers(), "port {} is free", FAILING.port);
    let _ = std::fs::remove_file(FAILING.log_path());

    assert!(!passes(run("never answers", false)));
    FAILING.cut_short("never answers");
    let together = [run("corrected", false), run("corrected", false)];
    assert_eq!(together.map(passes), [true; 2]);
    eventually("the frontend still runs with nobody using it", || {
        !FAILING.answers()
    });
}
