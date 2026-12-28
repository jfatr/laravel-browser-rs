//! What the comparison in `tests/engines.rs` can't see of the direct engine: its limits when a page or
//! Chrome stops answering, what it leaves in a Chrome that goes on, and frames in a process of their own.
#![cfg(all(feature = "direct-chrome", unix))]

use std::io::{BufRead as _, BufReader, Write as _};
use std::process::Command;
use std::time::{Duration, Instant};

use futures_util::StreamExt as _;
use laravel_browser::direct::{Browser, Context, ContextOptions, Error, LaunchOptions, Ready};

/// The limit of each step, and the time after which one counts as hung.
const LIMIT: Duration = Duration::from_secs(1);
const HUNG: Duration = Duration::from_secs(10);

/// A page that never answers again once its field is there.
const FREEZES: &str = "data:text/html,<p>A</p><script>setTimeout(() => { \
    document.body.insertAdjacentHTML('beforeend', '<input id=f type=file>'); \
    setTimeout(() => { for (;;); }, 0) }, 300)</script>";

/// A Chrome of the test's own, with a switch that tells its processes from others.
fn launch(name: &str, args: &[&str]) -> (Browser, String) {
    let mark = format!("--direct-test={name}-{}", std::process::id());
    let mut options = LaunchOptions::default();
    options.args = args.iter().map(ToString::to_string).collect();
    options.args.push(mark.clone());
    (Browser::launch(&options).unwrap(), mark)
}

async fn open(browser: &Browser) -> Context {
    let mut options = ContextOptions::default();
    options.timeout = LIMIT;
    options.assertion_timeout = LIMIT;
    browser.context_with("", options).await.unwrap()
}

/// The identifier, the parent and the command of every process.
fn processes() -> Vec<(u32, u32, String)> {
    let listed = Command::new("ps")
        .args(["-axww", "-o", "pid=,ppid=,command="])
        .output()
        .unwrap();
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| {
            let (pid, rest) = line.trim().split_once(char::is_whitespace)?;
            let (parent, command) = rest.trim().split_once(char::is_whitespace)?;
            Some((pid.parse().ok()?, parent.parse().ok()?, command.to_owned()))
        })
        .collect()
}

/// The process of the browser that has `mark`, which its shell and its renderers aren't.
fn browser_process(mark: &str) -> u32 {
    let of_browser = |command: &str| {
        command.contains(mark) && !command.contains("--type=") && !command.starts_with("/bin/sh")
    };
    let found = processes().into_iter();
    let mut found = found.filter(|(.., command)| of_browser(command));
    found.next().expect("Chrome runs").0
}

/// How many processes of pages the browser has, directly or through another process.
fn renderers(browser: u32) -> usize {
    let all = processes();
    let mut family = vec![browser];
    let mut at = 0;
    while let Some(&parent) = family.get(at) {
        family.extend(
            all.iter()
                .filter(|(_, of, _)| *of == parent)
                .map(|(pid, ..)| pid),
        );
        at += 1;
    }
    all.iter()
        .filter(|(pid, _, command)| family.contains(pid) && command.contains("--type=renderer"))
        .count()
}

fn signal(name: &str, process: u32) {
    let sent = Command::new("kill")
        .args([name, &process.to_string()])
        .status();
    assert!(sent.unwrap().success());
}

/// Playwright gives up on a picture of the whole page after its limit.
#[tokio::test]
async fn a_picture_of_a_frozen_page_has_a_limit() {
    let (browser, _) = launch("picture", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto(FREEZES).await.unwrap();
    tokio::time::sleep(LIMIT).await;
    let shot = tokio::time::timeout(HUNG, page.screenshot(true)).await;
    let shot = shot.expect("the picture never ends");
    assert!(matches!(shot, Err(Error::Timeout(_))), "{shot:?}");
}

/// The page freezes between finding the field and giving it the file, where Playwright has its limit too.
#[tokio::test]
async fn an_upload_to_a_page_that_freezes_has_a_limit() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("a.txt");
    std::fs::write(&file, "first").unwrap();
    let (browser, _) = launch("upload", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto(FREEZES).await.unwrap();
    let given = tokio::time::timeout(HUNG, page.set_input_files("#f", &[file])).await;
    let given = given.expect("the upload never ends");
    assert!(matches!(given, Err(Error::Timeout(_))), "{given:?}");
}

/// A command larger than the pipe waits for Chrome to read it, and its step still has a limit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_command_to_a_stopped_chrome_has_a_limit() {
    let (browser, mark) = launch("stopped", &[]);
    let context = open(&browser).await;
    context
        .page()
        .goto("data:text/html,<textarea id=f></textarea>")
        .await
        .unwrap();
    let process = browser_process(&mark);
    signal("-STOP", process);
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let filling = tokio::spawn(async move {
        let filled = context.page().fill("#f", &"x".repeat(4 << 20)).await;
        let _ = sender.send(filled);
    });
    let filled = tokio::time::timeout(HUNG, receiver).await;
    signal("-CONT", process);
    filling.await.unwrap();
    let filled = filled.expect("the step never ends").unwrap();
    assert!(filled.is_err());
}

/// A pipe is no file to upload, and opening one to read waits for somebody to write.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_pipe_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let pipe = folder.path().join("pipe");
    let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    let (browser, _) = launch("pipe", &[]);
    let context = open(&browser).await;
    let page = "data:text/html,<input id=f type=file>";
    context.page().goto(page).await.unwrap();
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let path = pipe.clone();
    let giving = tokio::spawn(async move {
        let _ = sender.send(context.page().set_input_files("#f", &[path]).await);
    });
    let given = tokio::time::timeout(HUNG, receiver).await;
    if given.is_err() {
        // Lets the reader go on, so the test can end.
        drop(std::fs::OpenOptions::new().write(true).open(&pipe));
    }
    giving.await.unwrap();
    let given = given.expect("the upload never ends").unwrap();
    assert!(matches!(given, Err(Error::Element(_))), "{given:?}");
}

/// A context that couldn't open leaves no tab in the browser that the other tests go on with.
#[tokio::test]
async fn a_context_that_fails_to_open_leaves_nothing() {
    let (browser, mark) = launch("contexts", &[]);
    drop(open(&browser).await);
    let process = browser_process(&mark);
    tokio::time::sleep(LIMIT).await;
    let before = renderers(process);
    for _ in 0..4 {
        let mut options = ContextOptions::default();
        options.viewport.0 = u32::MAX;
        assert!(browser.context_with("", options).await.is_err());
    }
    let started = Instant::now();
    let mut left = renderers(process);
    while left > before && started.elapsed() < HUNG {
        tokio::time::sleep(Duration::from_millis(200)).await;
        left = renderers(process);
    }
    assert!(left <= before, "{left} pages, and {before} before");
}

/// Nor does one that nobody waits for any more, wherever its opening was.
#[tokio::test]
async fn a_context_whose_opening_is_dropped_leaves_nothing() {
    let (browser, mark) = launch("dropped", &[]);
    drop(open(&browser).await);
    let process = browser_process(&mark);
    tokio::time::sleep(LIMIT).await;
    let before = renderers(process);
    for turn in 0..40 {
        let opening = browser.context("");
        let _ = tokio::time::timeout(Duration::from_millis(turn), opening).await;
    }
    let started = Instant::now();
    let mut left = renderers(process);
    while left > before && started.elapsed() < HUNG {
        tokio::time::sleep(Duration::from_millis(200)).await;
        left = renderers(process);
    }
    assert!(left <= before, "{left} pages, and {before} before");
}

/// A step that waits ends when Chrome does, and so does each one after it.
#[tokio::test]
async fn a_step_ends_when_chrome_is_killed() {
    let (browser, mark) = launch("killed", &[]);
    let context = browser.context("").await.unwrap();
    let page = context.page();
    page.goto("data:text/html,<p>A</p>").await.unwrap();
    let process = browser_process(&mark);
    let started = Instant::now();
    let (waited, ()) = tokio::join!(page.click("#never"), async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        signal("-KILL", process);
    });
    let is_end = |error: &Error| matches!(error, Error::Chrome(_) | Error::Closed(_));
    assert!(waited.as_ref().is_err_and(is_end), "{waited:?}");
    let later = page.count("p").await;
    assert!(later.as_ref().is_err_and(is_end), "{later:?}");
    assert!(browser.context("").await.is_err());
    assert!(started.elapsed() < HUNG);
}

/// Two contexts of one browser at the same time are two people.
#[tokio::test]
async fn contexts_share_nothing() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in server.incoming() {
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                let lines = BufReader::new(&stream).lines().map_while(Result::ok);
                let asked: Vec<_> = lines.take_while(|line| !line.is_empty()).collect();
                let role = asked
                    .iter()
                    .any(|line| line.eq_ignore_ascii_case("x-role: admin"));
                let body = if role { "admin" } else { "nobody" };
                let head = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close";
                let length = body.len();
                let _ = write!(stream, "{head}\r\nContent-Length: {length}\r\n\r\n{body}");
            });
        }
    });
    let (browser, _) = launch("two", &[]);
    let (one, other) = (
        browser.context(&base).await.unwrap(),
        browser.context(&base).await.unwrap(),
    );
    let headers = [("x-role".to_owned(), "admin".to_owned())];
    one.page().set_extra_headers(&headers).await.unwrap();
    one.set_cookie("user", "ada").await.unwrap();
    other.visit("/").await.unwrap();
    one.visit("/").await.unwrap();
    let store = "localStorage.setItem('a', '1')";
    one.page().evaluate(store, None).await.unwrap();
    one.page().set_offline(true).await.unwrap();

    let read = "[document.body.innerText, document.cookie, localStorage.length, navigator.onLine]";
    let seen = one.page().evaluate(read, None).await.unwrap();
    assert_eq!(seen, serde_json::json!(["admin", "user=ada", 1, false]));
    other.visit("/again").await.unwrap();
    let seen = other.page().evaluate(read, None).await.unwrap();
    assert_eq!(seen, serde_json::json!(["nobody", "", 0, true]));
    assert!(other.cookies().await.unwrap().is_empty());

    drop(one);
    other.visit("/after").await.unwrap();
}

/// Playwright attaches to the frames of other sites too, so what they write and throw reaches the page.
/// The whole Chrome always gives them another process, and the headless shell with this switch.
#[tokio::test]
async fn a_frame_of_another_site_reaches_the_console_and_the_errors() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let lines = BufReader::new(&stream).lines().map_while(Result::ok);
            let asked: Vec<_> = lines.take_while(|line| !line.is_empty()).collect();
            let body = if asked[0].starts_with("GET /role") {
                let role = asked.iter().find(|line| line.starts_with("x-role"));
                role.cloned().unwrap_or_default()
            } else if asked[0].starts_with("GET /frame") {
                "<script>console.error('bad'); console.log(new Date(0).getHours(), window.init); \
                    fetch('/role').then(reply => reply.text()).then(role => console.log(role)); \
                    throw new Error('broken')</script>"
                    .to_owned()
            } else {
                format!("<iframe src='http://localhost:{port}/frame'></iframe>")
            };
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close";
            let length = body.len();
            let _ = write!(stream, "{head}\r\nContent-Length: {length}\r\n\r\n{body}");
        }
    });
    let (browser, _) = launch("frame", &["--site-per-process"]);
    let context = open(&browser).await;
    let page = context.page();
    page.set_timezone("Asia/Tokyo").await.unwrap();
    page.add_init_script("window.init = 'set'").await.unwrap();
    let headers = [("x-role".to_owned(), "admin".to_owned())];
    page.set_extra_headers(&headers).await.unwrap();
    page.goto(&format!("http://127.0.0.1:{port}/"))
        .await
        .unwrap();
    let started = Instant::now();
    while page.console_messages().len() < 3 && started.elapsed() < 3 * LIMIT {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let errors = page.page_errors();
    assert!(
        errors.iter().any(|error| error.contains("broken")),
        "{errors:?}"
    );
    let console = page.console_messages();
    assert!(
        console.iter().any(|entry| entry.text == "bad"),
        "{console:?}"
    );
    // What the test sets in the tab reaches the frame too.
    for wanted in ["9 set", "x-role: admin"] {
        assert!(
            console.iter().any(|entry| entry.text == wanted),
            "{wanted}: {console:?}"
        );
    }
}

/// The page goes to `/a` by itself about when the test goes to `/b`. Playwright compares the document that
/// comes with the one it asked for, so its `goto` never ends well on `/a`.
#[tokio::test]
async fn going_to_a_page_never_ends_well_on_another() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in server.incoming() {
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                let mut asked = String::new();
                let _ = BufReader::new(&stream).read_line(&mut asked);
                let body = if asked.starts_with("GET /start") {
                    "<script>setTimeout(() => location.href = '/a', 5)</script>"
                } else {
                    "<p>A</p>"
                };
                if asked.starts_with("GET /b") {
                    std::thread::sleep(Duration::from_millis(100));
                }
                let head = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close";
                let length = body.len();
                let _ = write!(stream, "{head}\r\nContent-Length: {length}\r\n\r\n{body}");
            });
        }
    });
    let (browser, _) = launch("goto", &[]);
    let (start, wanted) = (format!("{base}/start"), format!("{base}/b"));
    let ends_wrong = async |turn: u64| {
        let context = browser.context(&base).await.unwrap();
        let page = context.page();
        page.goto_until(&start, Ready::Commit, HUNG).await.unwrap();
        tokio::time::sleep(Duration::from_micros(turn * 200)).await;
        page.goto(&wanted).await.is_ok() && page.url() != wanted
    };
    let ends: Vec<_> = futures_util::stream::iter(0..200)
        .map(ends_wrong)
        .buffer_unordered(4)
        .collect()
        .await;
    let wrong = ends.into_iter().filter(|wrong| *wrong).count();
    assert_eq!(wrong, 0, "of 200 times on another page");
}

/// The page's own `/a` shows after the test asked for `/b` and before `/b` does. Playwright looks at the
/// first document that came since it asked, so its `goto` fails: also when both came before anybody looked.
#[tokio::test]
async fn going_to_a_page_fails_when_another_came_first() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in server.incoming() {
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                let mut asked = String::new();
                let _ = BufReader::new(&stream).read_line(&mut asked);
                // It is busy when `/a` answers, so `/a` shows only after that, about 700 ms from the start.
                let body = if asked.starts_with("GET /start") {
                    "<script>setTimeout(() => { location.href = '/a'; setTimeout(() => { \
                     const end = Date.now() + 600; while (Date.now() < end); }, 30) }, 50)</script>"
                } else {
                    "<p>A</p>"
                };
                if asked.starts_with("GET /a") {
                    std::thread::sleep(Duration::from_millis(100));
                }
                let head = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close";
                let length = body.len();
                let _ = write!(stream, "{head}\r\nContent-Length: {length}\r\n\r\n{body}");
            });
        }
    });
    let (browser, _) = launch("first", &[]);
    let context = browser.context(&base).await.unwrap();
    let page = context.page();
    let start = format!("{base}/start");
    page.goto_until(&start, Ready::Commit, HUNG).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let wanted = format!("{base}/b");
    // The test's only thread is busy until both came, as on a loaded machine.
    let (gone, ()) = tokio::join!(page.goto(&wanted), async {
        std::thread::sleep(Duration::from_millis(1500));
    });
    assert!(matches!(gone, Err(Error::Navigation(_))), "{gone:?}");
}

/// Playwright kills a Chrome that doesn't quit in the 30 seconds after it was asked to.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_chrome_goes_with_its_last_handle() {
    let (browser, mark) = launch("left", &[]);
    let context = open(&browser).await;
    let page = "data:text/html,<textarea id=f></textarea>";
    context.page().goto(page).await.unwrap();
    let process = browser_process(&mark);
    signal("-STOP", process);
    // More than the pipe holds, so that its writer waits.
    let filled = context.page().fill("#f", &"x".repeat(4 << 20)).await;
    drop((context, browser));
    let started = Instant::now();
    let runs = || processes().iter().any(|(pid, ..)| *pid == process);
    while runs() && started.elapsed() < Duration::from_secs(35) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let is_left = runs();
    if is_left {
        signal("-CONT", process);
    }
    assert!(filled.is_err());
    assert!(!is_left, "Chrome still runs {:?} later", started.elapsed());
}

/// Two calls at once end in the headers of one of them, for the page, its workers and those to come.
/// Playwright keeps the headers and sends them to all in one go.
#[tokio::test]
async fn headers_set_twice_at_once_are_the_same_everywhere() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in server.incoming() {
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                let lines = BufReader::new(&stream).lines().map_while(Result::ok);
                let asked: Vec<_> = lines.take_while(|line| !line.is_empty()).collect();
                let role = asked.iter().find(|line| line.starts_with("x-role"));
                let body = role.cloned().unwrap_or_default();
                let head = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close";
                let length = body.len();
                let _ = write!(stream, "{head}\r\nContent-Length: {length}\r\n\r\n{body}");
            });
        }
    });
    let (browser, _) = launch("headers", &[]);
    let context = browser.context(&base).await.unwrap();
    let page = context.visit("/").await.unwrap();
    let worker = "window.start = () => new Worker(URL.createObjectURL(new Blob([
        'onmessage = event => fetch(event.data).then(reply => reply.text()).then(postMessage)'])));
        window.ask = worker => new Promise(done => {
            worker.onmessage = event => done(event.data);
            worker.postMessage(location.origin + '/role');
        });
        window.old = start();
        ask(old)";
    page.evaluate(worker, None).await.unwrap();

    let headers = |role: &str| [("x-role".to_owned(), role.to_owned())];
    let (admin, guest) = (headers("admin"), headers("guest"));
    let mut admin = std::pin::pin!(page.set_extra_headers(&admin));
    let mut guest = std::pin::pin!(page.set_extra_headers(&guest));
    let answers = || tokio::time::sleep(Duration::from_millis(100));
    // Each goes on when it is polled: the first asks for its headers, then the second does, and the
    // second hears the answer before the first, as threads may do.
    let mut is_done = [false; 2];
    for turn in [0, 0, 0, 1, 1, 1, 1, 0, 1, 0, 1, 0] {
        if !is_done[turn] {
            is_done[turn] = if turn == 0 {
                futures_util::poll!(admin.as_mut()).is_ready()
            } else {
                futures_util::poll!(guest.as_mut()).is_ready()
            };
        }
        answers().await;
    }
    // Together, because one may wait for the other.
    let rest = tokio::join!(
        async { if is_done[0] { Ok(()) } else { admin.await } },
        async { if is_done[1] { Ok(()) } else { guest.await } },
    );
    assert!(matches!(rest, (Ok(()), Ok(()))), "{rest:?}");
    let read = "Promise.all([fetch('/role').then(reply => reply.text()), ask(old), ask(start())])";
    let seen = page.evaluate(read, None).await.unwrap();
    assert!(seen[0] == seen[1] && seen[0] == seen[2], "{seen}");
}

/// The page that took too long is stopped without waiting for it, which is no end of what comes next.
#[tokio::test]
async fn a_reload_after_a_page_that_took_too_long_loads() {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", silent.local_addr().unwrap());
    let (browser, _) = launch("late", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto("data:text/html,<p>A</p>").await.unwrap();
    let limit = page.navigation_timeout();
    for _ in 0..10 {
        page.set_navigation_timeout(Duration::from_millis(50));
        let late = page.goto(&url).await;
        assert!(matches!(late, Err(Error::Timeout(_))), "{late:?}");
        page.set_navigation_timeout(limit);
        page.reload().await.unwrap();
    }
}
