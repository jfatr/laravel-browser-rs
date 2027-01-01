//! What the comparison in `tests/engines.rs` can't see of the direct engine: its limits when a page or
//! Chrome stops answering, what it leaves in a Chrome that goes on, and frames in a process of their own.
#![cfg(all(feature = "direct-chrome", unix))]

use std::io::{BufRead as _, BufReader, Write as _};
use std::process::Command;
use std::time::{Duration, Instant};

use futures_util::StreamExt as _;
use laravel_browser::direct::{
    Answer, Browser, Context, ContextOptions, Device, Error, HttpCredentials, LaunchOptions, Ready,
    State, StyleTag,
};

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
fn renderers(browser: u32) -> Vec<u32> {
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
        .map(|(pid, ..)| *pid)
        .collect()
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
    let before = renderers(process).len();
    for _ in 0..4 {
        let mut options = ContextOptions::default();
        options.viewport.0 = u32::MAX;
        assert!(browser.context_with("", options).await.is_err());
    }
    let started = Instant::now();
    let mut left = renderers(process).len();
    while left > before && started.elapsed() < HUNG {
        tokio::time::sleep(Duration::from_millis(200)).await;
        left = renderers(process).len();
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
    let before = renderers(process).len();
    for turn in 0..40 {
        let opening = browser.context("");
        let _ = tokio::time::timeout(Duration::from_millis(turn), opening).await;
    }
    let started = Instant::now();
    let mut left = renderers(process).len();
    while left > before && started.elapsed() < HUNG {
        tokio::time::sleep(Duration::from_millis(200)).await;
        left = renderers(process).len();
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

/// The size is of the window, and the device stays: a phone still reads the page's `viewport`.
#[tokio::test]
async fn a_phone_that_changes_its_size_is_still_a_phone() {
    let (browser, _) = launch("phone", &[]);
    let mut options = ContextOptions::default();
    options.viewport = (375, 812);
    options.device = Some(Device {
        scale: 3.0,
        is_mobile: true,
        has_touch: true,
    });
    let context = browser.context_with("", options).await.unwrap();
    let page = context.page();
    page.goto("data:text/html,<meta name=viewport content='width=500'><p>A</p>")
        .await
        .unwrap();
    let width = "document.documentElement.clientWidth";
    assert_eq!(page.evaluate(width, None).await.unwrap(), 500);
    page.resize(812, 375, 3.0).await.unwrap();
    assert_eq!(page.evaluate(width, None).await.unwrap(), 500);
}

/// Playwright aborts the function in the page when its wait ends.
#[tokio::test]
async fn a_function_runs_no_more_once_its_wait_is_over() {
    let (browser, _) = launch("function", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto("data:text/html,<p>A</p>").await.unwrap();
    let asked = "() => { window.asked = (window.asked ?? 0) + 1; return false }";
    let waited = page.wait_for_function(asked).await;
    assert!(matches!(waited, Err(Error::Timeout(_))), "{waited:?}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let before = page.evaluate("window.asked", None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let after = page.evaluate("window.asked", None).await.unwrap();
    assert_eq!(before, after);
}

/// The page takes the wait only once it is over, and has to hear that nobody waits any more.
#[tokio::test]
async fn a_function_that_a_busy_page_gets_late_runs_no_more() {
    let (browser, _) = launch("function-late", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto("data:text/html,<p>A</p>").await.unwrap();
    let busy = "setTimeout(() => { for (const end = performance.now() + 1500; performance.now() < end;); }, 0)";
    page.evaluate(busy, None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    // Its own clock begins when the page takes it, so that alone would go on for another second.
    let asked = "() => { window.asked = (window.asked ?? 0) + 1; return false }";
    let waited = page.wait_for_function(asked).await;
    assert!(matches!(waited, Err(Error::Timeout(_))), "{waited:?}");
    tokio::time::sleep(Duration::from_millis(700)).await;
    let before = page.evaluate("window.asked ?? 0", None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let after = page.evaluate("window.asked ?? 0", None).await.unwrap();
    assert_eq!(before, after);
}

/// A picture has one limit with the wait for its element, which comes late in a page that then takes long for
/// each of its drawings. The page moves again after it.
#[tokio::test]
async fn a_picture_has_one_limit_for_all_its_parts() {
    let (browser, _) = launch("picture", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto(
        "data:text/html,<p id=a hidden>A</p><script>setTimeout(() => { a.hidden = false; \
         const slow = () => { for (const end = performance.now() + 120; performance.now() < end;); requestAnimationFrame(slow) }; \
         requestAnimationFrame(slow) }, 600)</script>",
    )
    .await
    .unwrap();
    let started = Instant::now();
    let shot = page.screenshot_element("#a").await;
    let took = started.elapsed();
    let shot = shot.map(|picture| picture.len());
    assert!(matches!(shot, Err(Error::Timeout(_))), "{shot:?}");
    assert!(took < 2 * LIMIT, "{took:?}");
    let caret = "getComputedStyle(document.body).caretColor";
    let caret = page.evaluate(caret, None).await.unwrap();
    assert_ne!(caret, "rgba(0, 0, 0, 0)");
}

/// What says whether it is the URL may ask the page for more. In a thread of its own, which a lock would stop.
#[test]
fn the_page_can_be_read_while_it_waits_for_a_url() {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let (browser, _) = launch("url", &[]);
            let context = open(&browser).await;
            let page = context.page();
            page.goto("data:text/html,<p>A</p>").await.unwrap();
            let waited = page.wait_for_url(|url| page.url() == url).await;
            let _ = sender.send(waited);
        });
    });
    let waited = receiver.recv_timeout(HUNG);
    waited.expect("the wait never ends").unwrap();
}

/// Also once the browser ended the session, when it no longer knows the tab.
#[tokio::test]
async fn a_step_long_after_its_context_closed_says_so() {
    let (browser, _) = launch("closed", &[]);
    let context = open(&browser).await;
    context.close();
    tokio::time::sleep(LIMIT).await;
    let page = context.page();
    let went = page.goto("about:blank").await;
    assert!(matches!(went, Err(Error::Closed(_))), "{went:?}");
    let held = page.hold_key("Shift").await;
    assert!(matches!(held, Err(Error::Closed(_))), "{held:?}");
}

/// Every caller waits for the browser, also when another one asked it to close the context.
#[tokio::test]
async fn waiting_for_a_context_that_is_closing_waits_for_the_browser() {
    let (browser, mark) = launch("closing", &[]);
    let context = open(&browser).await;
    let process = browser_process(&mark);
    signal("-STOP", process);
    context.close();
    let closed = tokio::time::timeout(LIMIT, context.close_and_wait()).await;
    signal("-CONT", process);
    assert!(closed.is_err(), "{closed:?} from a browser that is stopped");
}

/// A server whose pages `answer` gives, from the path and with the time it takes. Gives its port.
fn serve(answer: impl Fn(&str) -> String + Send + Sync + 'static) -> u16 {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let answer = std::sync::Arc::new(answer);
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let answer = std::sync::Arc::clone(&answer);
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                let mut asked = String::new();
                let _ = BufReader::new(&stream).read_line(&mut asked);
                let body = answer(asked.split(' ').nth(1).unwrap_or_default());
                let head = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close";
                let length = body.len();
                let _ = write!(stream, "{head}\r\nContent-Length: {length}\r\n\r\n{body}");
            });
        }
    });
    port
}

/// The page was quiet for long enough before its frame was, and asks for something meanwhile. Playwright
/// forgets that quiet time, so its wait goes on until the page has what it asked for.
#[tokio::test]
async fn a_quiet_network_is_quiet_in_every_frame_at_once() {
    let is_answered = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let answered = std::sync::Arc::clone(&is_answered);
    let port = serve(move |path| {
        match path {
        "/" => "<iframe src=/frame></iframe><script>setTimeout(() => fetch('/slow'), 700)</script>".into(),
        "/frame" => "<script>(async () => { for (let at = 0; at < 3; at++) await (await fetch('/short')).text() })()</script>".into(),
        "/short" => {
            std::thread::sleep(Duration::from_millis(300));
            String::new()
        }
        "/slow" => {
            std::thread::sleep(Duration::from_secs(3));
            answered.store(true, std::sync::atomic::Ordering::Relaxed);
            String::new()
        }
        _ => String::new(),
    }
    });
    let (browser, _) = launch("quiet", &[]);
    let mut options = ContextOptions::default();
    options.follows_network = true;
    let base = format!("http://127.0.0.1:{port}");
    let context = browser.context_with(&base, options).await.unwrap();
    let page = context.visit("/").await.unwrap();
    page.wait_until(Ready::NetworkIdle).await.unwrap();
    let is_answered = is_answered.load(std::sync::atomic::Ordering::Relaxed);
    assert!(is_answered, "the page still waits for an answer");
}

/// Playwright counts the requests of a frame of another site too, which has a process of its own.
#[tokio::test]
async fn a_quiet_network_is_quiet_in_a_frame_of_another_site() {
    let is_answered = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let answered = std::sync::Arc::clone(&is_answered);
    let port = serve(move |path| match path.split_once('?') {
        Some(("/", port)) => format!("<iframe src='http://localhost:{port}/frame'></iframe>"),
        None if path == "/frame" => "<script>fetch('/slow')</script>".into(),
        None if path == "/slow" => {
            std::thread::sleep(Duration::from_secs(3));
            answered.store(true, std::sync::atomic::Ordering::Relaxed);
            String::new()
        }
        _ => String::new(),
    });
    let (browser, _) = launch("far", &["--site-per-process"]);
    let mut options = ContextOptions::default();
    options.follows_network = true;
    let base = format!("http://127.0.0.1:{port}");
    let context = browser.context_with(&base, options).await.unwrap();
    let page = context.visit(&format!("/?{port}")).await.unwrap();
    page.wait_until(Ready::NetworkIdle).await.unwrap();
    let is_answered = is_answered.load(std::sync::atomic::Ordering::Relaxed);
    assert!(is_answered, "the frame still waits for an answer");
}

/// As Playwright's `evaluate` in each frame, which awaits what the script gives.
#[tokio::test]
async fn a_script_for_every_frame_that_rejects_later_is_an_error() {
    let (browser, _) = launch("everywhere", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto("data:text/html,<p>A</p>").await.unwrap();
    let late = "new Promise((_, reject) => setTimeout(() => reject(new Error('broken')), 50))";
    let ran = page.evaluate_everywhere(late).await;
    assert!(matches!(ran, Err(Error::Script(_))), "{ran:?}");
}

/// Playwright writes the flags of an expression and the bytes of a buffer.
#[tokio::test]
async fn values_that_differ_are_written_differently() {
    let (browser, _) = launch("typed", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto("data:text/html,<p>A</p>").await.unwrap();
    for (one, other) in [
        ("/x/i", "/x/g"),
        ("new Uint8Array([1]).buffer", "new Uint8Array([2]).buffer"),
    ] {
        let written = page.evaluate_typed(one).await.unwrap();
        let different = page.evaluate_typed(other).await.unwrap();
        assert_ne!(written, different, "{one} and {other}");
    }
}

/// The context outlives its tab, as in Playwright.
#[tokio::test]
async fn a_context_whose_tab_is_gone_still_has_its_cookies() {
    let (browser, mark) = launch("tabless", &[]);
    let port = serve(|_| "<p>A</p>".into());
    let base = format!("http://127.0.0.1:{port}");
    let context = browser.context(&base).await.unwrap();
    context.visit("/").await.unwrap();
    context.set_cookie("a", "b").await.unwrap();
    let page = context.page();
    for process in renderers(browser_process(&mark)) {
        signal("-KILL", process);
    }
    let gone = page.wait_for_function("false").await;
    assert!(matches!(gone, Err(Error::Closed(_))), "{gone:?}");
    assert_eq!(context.cookies().await.unwrap().len(), 1);
    context.close();
    let read = context.cookies().await;
    assert!(matches!(read, Err(Error::Closed(_))), "{read:?}");
    let state = context.storage_state().await;
    assert!(matches!(state, Err(Error::Closed(_))), "{state:?}");
}

/// Open a page that counts its requests.
async fn counted(browser: &Browser, port: u16, path: &str) -> (Context, Result<(), Error>) {
    let mut options = ContextOptions::default();
    options.follows_network = true;
    let base = format!("http://127.0.0.1:{port}");
    let context = browser.context_with(&base, options).await.unwrap();
    let page = context.visit(path).await.unwrap();
    page.set_timeout(Duration::from_secs(5));
    let waited = page.wait_until(Ready::NetworkIdle).await;
    (context, waited)
}

/// A worker's requests are of the frame that it is in.
#[tokio::test]
async fn a_quiet_network_is_quiet_in_the_workers() {
    let is_answered = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let answered = std::sync::Arc::clone(&is_answered);
    let port = serve(move |path| match path {
        "/" => {
            let script = "URL.createObjectURL(new Blob([`fetch('${location.origin}/slow')`]))";
            format!("<script>new Worker({script})</script>")
        }
        "/slow" => {
            std::thread::sleep(Duration::from_secs(2));
            answered.store(true, std::sync::atomic::Ordering::Relaxed);
            String::new()
        }
        _ => String::new(),
    });
    let (browser, _) = launch("worker", &[]);
    let (_context, waited) = counted(&browser, port, "/").await;
    waited.unwrap();
    let is_answered = is_answered.load(std::sync::atomic::Ordering::Relaxed);
    assert!(is_answered, "the worker still waits for an answer");
}

/// What one session began and another one ended, and what went with its frame, is waited for no more.
#[tokio::test]
async fn a_network_gets_quiet_whoever_ends_a_request() {
    let is_answered = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let answered = std::sync::Arc::clone(&is_answered);
    let port = serve(move |path| match path.split_once('?') {
        // A frame of another site whose document takes its time.
        Some(("/late", port)) => format!("<iframe src='http://localhost:{port}/frame'></iframe>"),
        None if path == "/frame" => {
            std::thread::sleep(Duration::from_millis(700));
            "<p>B</p>".into()
        }
        // The same, which goes away while it still waits.
        Some(("/gone", port)) => format!(
            "<iframe id=a src='http://localhost:{port}/busy'></iframe><script>setTimeout(() => a.remove(), 700)</script>"
        ),
        None if path == "/busy" => "<script>fetch('/never')</script>".into(),
        None if path == "/never" => {
            std::thread::sleep(Duration::from_secs(20));
            String::new()
        }
        // A frame that comes back from the other site.
        Some(("/back", port)) => format!(
            "<iframe id=a src='http://localhost:{port}/frame'></iframe><script>a.onload = () => {{ a.onload = null; a.src = '/frame' }}</script>"
        ),
        // The same, with a document that asks for more once it is back.
        Some(("/still", port)) => format!(
            "<iframe id=a src='http://localhost:{port}/frame'></iframe><script>a.onload = () => {{ a.onload = null; a.src = '/asks' }}</script>"
        ),
        None if path == "/asks" => "<script>fetch('/slow')</script>".into(),
        None if path == "/slow" => {
            std::thread::sleep(Duration::from_secs(2));
            answered.store(true, std::sync::atomic::Ordering::Relaxed);
            String::new()
        }
        None if path == "/worker" => "<script>new Worker('/script.js')</script>".into(),
        _ => String::new(),
    });
    let (browser, _) = launch("ends", &["--site-per-process"]);
    let late = format!("/late?{port}");
    let gone = format!("/gone?{port}");
    let back = format!("/back?{port}");
    let still = format!("/still?{port}");
    let ((_a, late), (_b, gone), (_c, back), (_d, worker), (_e, still)) = tokio::join!(
        counted(&browser, port, &late),
        counted(&browser, port, &gone),
        counted(&browser, port, &back),
        counted(&browser, port, "/worker"),
        counted(&browser, port, &still),
    );
    late.expect("a frame with a slow document");
    gone.expect("a frame that is gone");
    back.expect("a frame that came back");
    worker.expect("a worker with a script of its own");
    still.expect("a frame that asks for more when it is back");
    let is_answered = is_answered.load(std::sync::atomic::Ordering::Relaxed);
    assert!(is_answered, "the frame that is back still waits");
}

/// In the frames too, and in the document that each shows now.
#[tokio::test]
async fn a_script_for_every_frame_runs_in_each() {
    let (browser, _) = launch("frames", &[]);
    let port = serve(|path| match path {
        "/" => "<iframe src=/frame></iframe>".into(),
        _ => "<p>A</p>".into(),
    });
    let base = format!("http://127.0.0.1:{port}");
    let context = browser.context(&base).await.unwrap();
    let page = context.visit("/").await.unwrap();
    let mark = "document.body.dataset.ran = (document.body.dataset.ran ?? '') + 'x'";
    let read = "document.body.dataset.ran + frames[0].document.body.dataset.ran + frames[0].location.pathname";
    page.evaluate_everywhere(mark).await.unwrap();
    assert_eq!(page.evaluate(read, None).await.unwrap(), "xx/frame");
    let go = "new Promise((done) => { const frame = document.querySelector('iframe'); frame.onload = () => done(1); frame.src = '/other' })";
    page.evaluate(go, None).await.unwrap();
    page.evaluate_everywhere(mark).await.unwrap();
    assert_eq!(page.evaluate(read, None).await.unwrap(), "xxx/other");
}

/// Each frame waits for what the script does in the other one, so it has to run in both before either ends.
#[tokio::test]
async fn a_script_for_every_frame_waits_for_none_before_the_others() {
    let (browser, _) = launch("together", &[]);
    let port = serve(|path| match path {
        "/" => "<iframe src=/frame></iframe>".into(),
        _ => "<p>A</p>".into(),
    });
    let base = format!("http://127.0.0.1:{port}");
    let mut options = ContextOptions::default();
    options.timeout = LIMIT;
    let context = browser.context_with(&base, options).await.unwrap();
    let page = context.visit("/").await.unwrap();
    let both = "new Promise(done => { top.ran = (top.ran ?? 0) + 1; \
        const look = () => top.ran === 2 ? done() : setTimeout(look, 10); look() })";
    page.evaluate_everywhere(both).await.unwrap();
}

/// Also when the page has a frame that no script can reach.
#[tokio::test]
async fn a_script_for_every_frame_of_a_closed_context_says_so() {
    let (browser, _) = launch("closed-frames", &["--site-per-process"]);
    let port = serve(|path| match path.split_once('?') {
        Some(("/", port)) => format!("<iframe src='http://localhost:{port}/frame'></iframe>"),
        _ => "<p>A</p>".into(),
    });
    let base = format!("http://127.0.0.1:{port}");
    let context = browser.context(&base).await.unwrap();
    let page = context.visit(&format!("/?{port}")).await.unwrap();
    assert!(page.has_far_frames());
    context.close();
    let ran = page.evaluate_everywhere("1").await;
    assert!(matches!(ran, Err(Error::Closed(_))), "{ran:?}");
}

/// What the page still does once the time is over is no success, also when its answer comes a moment later.
#[tokio::test]
async fn a_fill_that_the_page_ends_after_its_limit_is_late() {
    let (browser, _) = launch("fill", &[]);
    let context = open(&browser).await;
    let page = context.page();
    let busy = "const end = Date.now() + 1250; while (Date.now() < end);";
    page.goto(&format!(
        "data:text/html,<input id=f type=date onchange='{busy}'>"
    ))
    .await
    .unwrap();
    let filled = page.fill("#f", "2026-12-28").await;
    assert!(matches!(filled, Err(Error::Timeout(_))), "{filled:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_step_answered_after_its_limit_is_late_and_a_look_is_not() {
    let (browser, _) = launch("looks", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto("data:text/html,<input id=f value=here>")
        .await
        .unwrap();
    // The page is busy before each of them asks.
    let busy = "setTimeout(() => { const end = Date.now() + 1300; while (Date.now() < end); }, 20)";
    let begin = async || {
        page.evaluate(&format!("() => {{ {busy}; }}"), None)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
    };
    begin().await;
    assert_eq!(page.count("#f").await.unwrap(), 1);
    begin().await;
    let read = page.value("#f").await;
    assert!(matches!(read, Err(Error::Timeout(_))), "{read:?}");
}

/// A click that ran out of time leaves nothing in the page that stops what comes next.
#[tokio::test]
async fn a_click_that_is_late_leaves_the_next_step_alone() {
    let (browser, _) = launch("guard", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto("data:text/html,<p>A</p><button id=a>A</button><button id=b onclick='window.pressed = 1'>B</button>")
        .await
        .unwrap();
    let busy =
        "setTimeout(() => { const end = Date.now() + 1200; while (Date.now() < end); }, 0) && 1";
    page.evaluate(busy, None).await.unwrap();
    let clicked = page.click("#a").await;
    assert!(matches!(clicked, Err(Error::Timeout(_))), "{clicked:?}");
    page.press_key("#b", "Enter").await.unwrap();
    assert_eq!(page.evaluate("window.pressed", None).await.unwrap(), 1);
}

/// The limit that a step began with is its own, whatever is set while it runs.
#[tokio::test]
async fn a_limit_set_during_a_step_is_for_the_next_ones() {
    let (browser, _) = launch("limit", &[]);
    let context = open(&browser).await;
    let page = context.page();
    let busy = "const end = Date.now() + 1250; while (Date.now() < end);";
    page.goto(&format!(
        "data:text/html,<input id=f type=date onchange='{busy}'>"
    ))
    .await
    .unwrap();
    let (filled, ()) = tokio::join!(page.fill("#f", "2026-12-28"), async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        page.set_timeout(Duration::ZERO);
    });
    assert!(matches!(filled, Err(Error::Timeout(_))), "{filled:?}");
}

/// A picture that is taken isn't lost because the page doesn't answer to what comes after it.
#[tokio::test]
async fn a_picture_comes_from_a_page_that_is_busy_after_it() {
    let (browser, _) = launch("after", &[]);
    let context = open(&browser).await;
    let page = context.page();
    // Busy once the style that a picture needs goes away.
    let busy = "new MutationObserver((all) => { if (!all.some((one) => one.removedNodes.length)) return; \
                const end = Date.now() + 2500; while (Date.now() < end); }).observe(document.documentElement, { childList: true })";
    page.goto(&format!(
        "data:text/html,<p>A</p><script>onload = () => {{ {busy} }}</script>"
    ))
    .await
    .unwrap();
    let picture = page.still_screenshot(false).await.unwrap();
    assert!(picture.starts_with(b"\x89PNG"));
}

/// A click that waits still looks at where it lands when another one, begun after it, ended without its element.
#[tokio::test]
async fn a_click_that_ends_leaves_the_guard_of_another() {
    let (browser, _) = launch("two-clicks", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto("data:text/html,<style>*{margin:0}button,div{width:60px;height:60px}</style><button id=a hidden>A</button><script>\
        setTimeout(() => a.hidden = false, 600);\
        a.addEventListener('mousemove', () => a.insertAdjacentHTML('afterend', '<div style=\"margin-top:-60px;position:relative\">C</div>'), { once: true })</script>")
        .await
        .unwrap();
    page.set_timeout(Duration::from_millis(1800));
    let (first, second) = tokio::join!(page.click("#a"), async {
        page.set_timeout(Duration::from_millis(300));
        page.click("#absent").await
    });
    assert!(matches!(second, Err(Error::Timeout(_))), "{second:?}");
    assert!(matches!(first, Err(Error::Timeout(_))), "{first:?}");
}

/// Two clicks at once each look at where their own events land, so one that says it clicked did.
#[tokio::test]
async fn two_clicks_at_once_click_both_buttons() {
    let (browser, _) = launch("clicks-at-once", &[]);
    let context = open(&browser).await;
    let page = context.page();
    // Which one the page hears first varies.
    for round in 0..150 {
        page.goto("data:text/html,<button id=a>A</button><button id=b>B</button><script>\
            let clicked = new Set(); addEventListener('click', event => clicked.add(event.target.id), true)</script>")
            .await
            .unwrap();
        let (first, second) = tokio::join!(page.click("#a"), page.click("#b"));
        first.unwrap();
        second.unwrap();
        let clicked = page.evaluate("[...clicked].sort().join()", None).await;
        assert_eq!(clicked.unwrap(), "a,b", "round {round}");
    }
}

/// Blood Browser is asked for by the path of its executable, and what is there has to say that it is it.
#[tokio::test]
async fn no_other_browser_is_taken_for_blood() {
    let mut options = LaunchOptions::default();
    let failure = Browser::launch_blood(&options).await.unwrap_err();
    assert!(failure.to_string().contains("needs the path"), "{failure}");

    options.executable = Some("/nonexistent/blood-browser".into());
    let failure = Browser::launch_blood(&options).await.unwrap_err();
    let wanted = "couldn't start Blood Browser at /nonexistent/blood-browser";
    assert!(failure.to_string().contains(wanted), "{failure}");

    options.executable = Some(laravel_browser::direct::find_chrome().unwrap());
    let failure = Browser::launch_blood(&options).await.unwrap_err();
    let failure = failure.to_string();
    assert!(failure.contains("Chrome/"), "{failure}");
    assert!(failure.contains("not Blood Browser"), "{failure}");
}

#[tokio::test]
async fn a_download_gives_its_name_and_its_content() {
    let browser = Browser::shared().unwrap();
    let context = open(&browser).await;
    let page = context.page();
    let address = answering(
        "HTTP/1.1 200 OK\r\ncontent-type: text/csv\r\ncontent-disposition: attachment; filename=\"served.csv\"\r\n\
         content-length: 5\r\nconnection: close\r\n\r\na,b,c",
    );
    let html = format!(
        "data:text/html,<a id=text href='data:text/plain,report' download=..%252Freport.txt>Text</a>\
         <a id=served href='{address}'>Served</a><a id=tab target=_blank href='{address}'>Tab</a><b>None</b>"
    );
    page.goto(&html).await.unwrap();
    let text = page.download(page.click("#text")).await.unwrap();
    assert_eq!(text.content, b"report");
    assert!(!text.name.contains('/'), "{}", text.name);
    for link in ["#served", "#tab"] {
        let served = page.download(page.click(link)).await.unwrap();
        assert_eq!(
            (served.name.as_str(), served.content.as_slice()),
            ("served.csv", &b"a,b,c"[..])
        );
    }
    // The page stays, and a step without a download says so in its time.
    assert_eq!(page.text("b").await.unwrap(), "None");
    let none = page.download(page.click("b")).await;
    assert!(matches!(none, Err(Error::Timeout(_))), "{none:?}");
    let missing = page.download(page.click("#missing")).await;
    assert!(matches!(missing, Err(Error::Timeout(_))), "{missing:?}");
    let left = std::fs::read_dir(std::env::temp_dir()).unwrap().flatten();
    let mark = format!("laravel-direct-files-{}-", std::process::id());
    let left: Vec<_> = left
        .filter(|one| one.file_name().to_string_lossy().starts_with(&mark))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// The address of a server that gives this answer to every request.
fn answering(answer: &'static str) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/file", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut lines = BufReader::new(&stream).lines();
            while lines
                .next()
                .is_some_and(|line| line.is_ok_and(|line| !line.is_empty()))
            {}
            let _ = (&stream).write_all(answer.as_bytes());
        }
    });
    address
}

#[tokio::test]
async fn downloads_of_several_contexts_at_once_stay_apart() {
    let browser = Browser::shared().unwrap();
    let one = async |number: usize| {
        let mut options = ContextOptions::default();
        options.timeout = HUNG;
        let context = browser.context_with("", options).await.unwrap();
        let page = context.page();
        let html = format!(
            "data:text/html,<a href='data:text/plain,{number}' download={number}.txt>A</a>"
        );
        page.goto(&html).await.unwrap();
        for _ in 0..3 {
            let file = page.download(page.click("a")).await.unwrap();
            assert_eq!(file.name, format!("{number}.txt"));
            assert_eq!(file.content, number.to_string().into_bytes());
        }
    };
    futures_util::future::join_all((0..6).map(one)).await;
}

const ASKS: &str = "data:text/html,<button id=b>A</button><p id=p></p><script>b.onclick = () => { \
    p.textContent = confirm('One?') + ' ' + prompt('Two?', 'x') }</script>";

/// A step that opens two dialogs has an answer for each, in their order.
#[tokio::test]
async fn a_step_answers_two_dialogs() {
    let (browser, _) = launch("dialogs", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto(ASKS).await.unwrap();
    let mut second = None;
    let text = Answer::Text("Ada".into());
    let first = page
        .answer_dialog(Answer::Accept, async {
            second = Some(page.answer_dialog(text, page.click("#b")).await?);
            Ok(())
        })
        .await
        .unwrap();
    let second = second.unwrap();
    assert_eq!((&*first.kind, &*first.message), ("confirm", "One?"));
    assert_eq!((&*second.kind, &*second.message), ("prompt", "Two?"));
    assert_eq!(second.default_value, "x");
    assert_eq!(page.text("#p").await.unwrap(), "true Ada");
    assert_eq!(page.dialogs(), [first, second]);
}

/// An answer is for the dialog of its own step. When none comes, or nobody waits any more, the next dialog is
/// dismissed as if the answer had never been given.
#[tokio::test]
async fn an_answer_without_its_dialog_goes_with_its_step() {
    let (browser, _) = launch("answers", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto(ASKS).await.unwrap();
    let none = page.answer_dialog(Answer::Accept, page.count("p")).await;
    assert!(matches!(none, Err(Error::Timeout(_))), "{none:?}");
    let failed = page
        .answer_dialog(Answer::Accept, page.click("button >> nth=3"))
        .await;
    assert!(matches!(failed, Err(Error::Timeout(_))), "{failed:?}");
    let waiting = page.answer_dialog(Answer::Accept, page.click("#absent"));
    let dropped = tokio::time::timeout(LIMIT / 10, waiting).await;
    assert!(dropped.is_err());
    page.click("#b").await.unwrap();
    assert_eq!(page.text("#p").await.unwrap(), "false null");
    // One before the step isn't the one it waits for.
    let late = page.answer_dialog(Answer::Accept, page.count("p")).await;
    assert!(matches!(late, Err(Error::Timeout(_))), "{late:?}");
}

/// The dialog of a frame in another process stops the page as its own does.
#[tokio::test]
async fn a_dialog_of_a_frame_of_another_site_gets_its_answer() {
    let port = serve(|path| match path.split_once('?') {
        Some((_, port)) => format!("<iframe src='http://localhost:{port}/frame'></iframe>"),
        None => "<script>console.log(`said ${prompt('Frame?')}`)</script>".into(),
    });
    let (browser, _) = launch("far-dialog", &["--site-per-process"]);
    let context = open(&browser).await;
    let page = context.page();
    let url = format!("http://127.0.0.1:{port}/?{port}");
    let answer = Answer::Text("yes".into());
    let dialog = page.answer_dialog(answer, page.goto(&url)).await.unwrap();
    assert_eq!(dialog.message, "Frame?");
    // Nobody answers this one.
    page.goto(&url).await.unwrap();
    let said: Vec<_> = (page.console_messages().into_iter())
        .map(|entry| entry.text)
        .collect();
    assert_eq!(said, ["said yes", "said null"]);
}

/// A server that asks for `ada:secret`, says what it got, and has a frame of the other name of this machine.
fn private() -> u16 {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in server.incoming() {
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                let lines = BufReader::new(&stream).lines().map_while(Result::ok);
                let asked: Vec<_> = lines.take_while(|line| !line.is_empty()).collect();
                let of = |name: &str| {
                    let lines = asked.iter().filter_map(|line| line.split_once(": "));
                    let mut of = lines.filter(|(given, _)| given.eq_ignore_ascii_case(name));
                    of.next().map(|(_, value)| value.to_owned())
                };
                let is_right = of("authorization").as_deref() == Some("Basic YWRhOnNlY3JldA==");
                let host = of("host").unwrap_or_default();
                let (status, said) = if is_right {
                    ("200 OK", "in")
                } else {
                    ("401 Unauthorized\r\nWWW-Authenticate: Basic realm=x", "out")
                };
                let mut body = format!("<script>console.log('{host} {said}')</script>");
                if host.starts_with("127") {
                    body.push_str(&format!("<iframe src='http://localhost:{port}/'></iframe>"));
                }
                let head =
                    format!("HTTP/1.1 {status}\r\nContent-Type: text/html\r\nConnection: close");
                let length = body.len();
                let _ = write!(stream, "{head}\r\nContent-Length: {length}\r\n\r\n{body}");
            });
        }
    });
    port
}

/// A frame in another process is asked for in the name of its own origin.
#[tokio::test]
async fn a_frame_of_another_site_has_its_own_credentials() {
    let port = private();
    let (browser, _) = launch("credentials", &["--site-per-process"]);
    let (page, frame) = (format!("127.0.0.1:{port}"), format!("localhost:{port}"));
    for (origin, wanted) in [
        (None, [format!("{page} in"), format!("{frame} in")]),
        (Some(&page), [format!("{page} in"), format!("{frame} out")]),
        (Some(&frame), [format!("{page} out"), format!("{frame} in")]),
    ] {
        let mut credentials = HttpCredentials::new("ada", "secret");
        credentials.origin = origin.map(|host| format!("http://{}/", host.to_uppercase()));
        assert!(!format!("{credentials:?}").contains("secret"));
        let mut options = ContextOptions::default();
        options.http_credentials = vec![credentials];
        let context = browser.context_with("", options).await.unwrap();
        context
            .page()
            .goto(&format!("http://{page}/"))
            .await
            .unwrap();
        let said = context.page().console_messages().into_iter();
        let said: Vec<_> = said
            .filter(|entry| entry.kind == "log")
            .map(|entry| entry.text)
            .collect();
        assert_eq!(said, wanted, "{origin:?}");
        // The storage of an origin is read in a tab that asks nobody.
        assert!(
            context
                .storage_state()
                .await
                .unwrap()
                .local_storage
                .is_empty()
        );
    }
}

/// Credentials for what is no origin would never be given, and the test would read a refusal.
#[tokio::test]
async fn credentials_for_no_origin_are_refused() {
    let (browser, _) = launch("no-origin", &[]);
    for origin in [
        "example.org",
        "http://example.org/login",
        "",
        "ftp://example.org",
        "http://",
        "http://:80",
        "https://:443",
        "http://:8080",
        "http://example.org:port",
        "http://ada@example.org",
    ] {
        let mut credentials = HttpCredentials::new("ada", "secret");
        credentials.origin = Some(origin.into());
        let mut options = ContextOptions::default();
        options.http_credentials = vec![credentials];
        let opened = browser.context_with("", options).await;
        assert!(
            matches!(opened, Err(Error::Navigation(_))),
            "{origin}: {opened:?}"
        );
    }
}

/// Writing a document has the limit of a navigation, and leaves nothing for the next document when it is over.
#[tokio::test]
async fn a_document_that_never_loads_has_a_limit() {
    let port = serve(|path| {
        if path == "/never" {
            std::thread::sleep(3 * LIMIT);
        }
        String::new()
    });
    let (browser, _) = launch("content", &[]);
    let context = open(&browser).await;
    let page = context.page();
    let never = format!("<p>A</p><img src='http://127.0.0.1:{port}/never'>");
    let written = page.set_content(&never).await;
    assert!(matches!(written, Err(Error::Timeout(_))), "{written:?}");
    assert_eq!(page.text("p").await.unwrap(), "A");
    page.set_content("<p>B</p>").await.unwrap();
    assert_eq!(page.text("p").await.unwrap(), "B");
    // One that a script of the page writes isn't waited for, as before.
    let open = "document.open(); document.write('<p>C</p>')";
    page.evaluate(open, None).await.unwrap();
    page.wait_until(Ready::Load).await.unwrap();
    page.goto(FREEZES).await.unwrap();
    tokio::time::sleep(LIMIT).await;
    let written = tokio::time::timeout(HUNG, page.set_content("<p>D</p>")).await;
    let written = written.expect("the writing never ends");
    assert!(matches!(written, Err(Error::Timeout(_))), "{written:?}");
}

/// Pages of two sites, which have processes of their own with `--site-per-process`: `/?PORT` has a frame of the other
/// site, with one of the first site in it.
fn sites() -> u16 {
    let form = "<title>Form</title><style>body{margin:5px}</style><p id=p>Fill it</p><input id=a><select id=s><option>One<option>Two</select>\
        <input id=c type=checkbox><input id=u type=file><button id=b>Save</button><p id=out></p>\
        <div id=d draggable=true style='width:40px;height:30px;background:red'></div><div id=t style='width:80px;height:40px;background:blue'></div>\
        <script>const out = document.getElementById('out'); const log = text => out.append(text + ' '); \
        for (const type of ['keydown', 'change', 'mouseover']) addEventListener(type, event => log(type + ':' + event.target.id + event.isTrusted)); \
        b.onclick = event => log(`saved ${a.value} ${s.value} ${c.checked} ${event.isTrusted}`); \
        d.ondragstart = event => event.dataTransfer.setData('text/plain', 'x'); t.ondragover = event => event.preventDefault(); \
        t.ondrop = event => { event.preventDefault(); log('dropped ' + event.dataTransfer.getData('text/plain')) }</script>";
    serve(move |path| match path.split_once('?') {
        Some(("/", port)) => format!(
            "<p>Page</p><button id=b>Outside</button><p id=out></p>\
            <iframe id=f style='width:500px;height:400px;border:3px solid;margin:20px' src='http://localhost:{port}/form?{port}'></iframe>\
            <script>b.onclick = () => out.append('outside')</script>"
        ),
        Some(("/form", port)) => {
            format!("{form}<iframe id=g src='http://127.0.0.1:{port}/deep'></iframe>")
        }
        _ if path == "/deep" => {
            "<title>Deep</title><button id=b onclick=\"this.textContent = 'Clicked'\">Deep</button>"
                .into()
        }
        _ => form.into(),
    })
}

async fn open_sites(browser: &Browser, port: u16) -> Context {
    let context = open(browser).await;
    let url = format!("http://127.0.0.1:{port}/?{port}");
    context.page().goto(&url).await.unwrap();
    assert!(context.page().has_far_frames());
    context
}

/// A frame in another process has a session of its own, where everything that a step does has to go.
#[tokio::test]
async fn steps_work_in_a_frame_of_another_process() {
    let port = sites();
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("a.txt");
    std::fs::write(&file, "first").unwrap();
    let (browser, _) = launch("far-steps", &["--site-per-process"]);
    let context = open_sites(&browser, port).await;
    let page = context.page();
    let frame = page.frame("#f");
    assert_eq!(frame.text("#p").await.unwrap(), "Fill it");
    frame.fill("#a", "Ad").await.unwrap();
    frame.press_key("#a", "End").await.unwrap();
    frame.type_text("#a", "x").await.unwrap();
    assert_eq!(frame.value("#a").await.unwrap(), "Adx");
    assert!(frame.is_focused("#a").await.unwrap());
    assert_eq!(
        frame.evaluate("document.hasFocus()", None).await.unwrap(),
        true
    );
    assert_eq!(frame.select("#s", &["Two"]).await.unwrap(), ["Two"]);
    frame.check("#c").await.unwrap();
    frame.assert_checked("#c", true).await.unwrap();
    frame.press("Save").await.unwrap();
    frame.assert_see("saved Adx Two true true").await.unwrap();
    frame.set_input_files("#u", &[file]).await.unwrap();
    let read = "document.getElementById('u').files[0].text()";
    assert_eq!(frame.evaluate(read, None).await.unwrap(), "first");
    frame.hover("#t").await.unwrap();
    frame.assert_text("#out", "mouseover:ttrue").await.unwrap();
    frame.drag("#d", "#t").await.unwrap();
    frame.assert_text("#out", "dropped x").await.unwrap();
    assert_eq!(frame.title().await.unwrap(), "Form");
    assert!(frame.url().await.unwrap().starts_with("http://localhost:"));
    assert!(frame.content().await.unwrap().contains("Fill it"));
    assert_eq!(frame.field("a").await.unwrap(), "[id=\"a\"]");

    let (own, whole) = (
        page.bounding_box("#f").await.unwrap().unwrap(),
        frame.bounding_box("#p").await.unwrap().unwrap(),
    );
    assert_eq!((whole.x, whole.width), (own.x + 3.0 + 5.0, 490.0));

    // Back in a process of the first site, two frames down.
    let deep = frame.frame("#g");
    deep.click("#b").await.unwrap();
    deep.assert_text("#b", "Clicked").await.unwrap();
    assert_eq!(deep.title().await.unwrap(), "Deep");
    // None of it was for the page.
    assert_eq!(page.text("#out").await.unwrap(), "");
    page.click("#b").await.unwrap();
    assert_eq!(page.text("#out").await.unwrap(), "outside");
}

/// What must fail in such a frame fails, and says why.
#[tokio::test]
async fn steps_fail_in_a_frame_of_another_process() {
    let (browser, _) = launch("far-failures", &["--site-per-process"]);
    let context = open_sites(&browser, sites()).await;
    let page = context.page();
    let frame = page.frame("#f");
    let started = Instant::now();
    let seen = frame.assert_see("Outside").await;
    assert!(
        matches!(&seen, Err(Error::Assertion(why)) if why.contains("1000 ms")),
        "{seen:?}"
    );
    let seen = frame.assert_dont_see("Fill it").await;
    assert!(matches!(seen, Err(Error::Assertion(_))), "{seen:?}");
    let seen = page.frame("#absent").assert_dont_see("Fill it").await;
    assert!(
        matches!(&seen, Err(Error::Assertion(why)) if why.contains("#absent")),
        "{seen:?}"
    );
    let clicked = frame.click("#absent").await;
    assert!(matches!(clicked, Err(Error::Timeout(_))), "{clicked:?}");
    let clicked = frame.click("button, input").await;
    assert!(matches!(clicked, Err(Error::Strict(_))), "{clicked:?}");
    let picture = page
        .screenshot_element("#f >> internal:control=enter-frame >> #b")
        .await;
    assert!(matches!(picture, Err(Error::Selector(_))), "{picture:?}");
    let script = frame.evaluate("absent()", None).await;
    assert!(matches!(script, Err(Error::Script(_))), "{script:?}");
    let script = page.frame("#absent").evaluate("1", None).await;
    assert!(matches!(script, Err(Error::Timeout(_))), "{script:?}");

    let cover = "document.body.insertAdjacentHTML('beforeend', '<div id=cover style=\"position:fixed;inset:0\" onclick=\"out.append(1)\"></div>')";
    page.evaluate(cover, None).await.unwrap();
    let clicked = frame.click("#b").await;
    assert!(
        matches!(&clicked, Err(Error::Timeout(why)) if why.contains("cover")),
        "{clicked:?}"
    );
    // The cover comes with the pointer. Whether the frame still gets the click is up to Chrome: the step says so.
    let comes =
        "cover.style.display = 'none'; f.onmouseenter = () => cover.style.display = 'block'; 1";
    page.evaluate(comes, None).await.unwrap();
    let clicked = frame.click("#b").await;
    let has_saved = async || frame.text("#out").await.unwrap().contains("saved");
    assert_eq!(clicked.is_ok(), has_saved().await, "{clicked:?}");
    frame.evaluate("out.textContent = ''", None).await.unwrap();
    let turned = "cover.remove(); f.onmouseenter = null; f.style.transform = 'rotate(20deg)'; 1";
    page.evaluate(turned, None).await.unwrap();
    let clicked = frame.click("#b").await;
    assert!(
        matches!(&clicked, Err(Error::Element(why)) if why.contains("turned")),
        "{clicked:?}"
    );
    page.evaluate("f.style.transform = ''", None).await.unwrap();
    assert!(!has_saved().await);
    assert_eq!(page.text("#out").await.unwrap(), "");
    // Nothing of those steps is left to stop this one.
    frame.click("#b").await.unwrap();
    frame.assert_see("saved").await.unwrap();
    assert!(started.elapsed() < HUNG);
}

/// The frame changes its process while a step waits inside of it, and goes away during another.
#[tokio::test]
async fn a_step_follows_a_frame_to_another_process() {
    let port = sites();
    let (browser, _) = launch("far-moves", &["--site-per-process"]);
    let context = open_sites(&browser, port).await;
    let page = context.page();
    let frame = page.frame("#f");
    for turn in 0..10 {
        let to = if turn % 2 == 0 {
            "127.0.0.1"
        } else {
            "localhost"
        };
        let go = format!(
            "setTimeout(() => f.src = 'http://{to}:{port}/other{turn}', {}); 1",
            turn * 7
        );
        page.evaluate(&go, None).await.unwrap();
        let url = format!(
            "({{ value }}) => new Promise(done => done(location.href.endsWith('/other{turn}')))"
        );
        let arrived = async {
            // The document before it may go at any moment of this.
            while !matches!(frame.evaluate(&url, Some(&serde_json::json!({}))).await, Ok(seen) if seen == true)
            {
                frame.count("p").await.unwrap();
            }
        };
        tokio::time::timeout(HUNG, arrived).await.unwrap();
        frame.fill("#a", "x").await.unwrap();
        frame.click("#b").await.unwrap();
        frame.assert_text("#out", "saved x").await.unwrap();
    }
    let gone = "setTimeout(() => f.remove(), 200); 1";
    page.evaluate(gone, None).await.unwrap();
    frame.assert_visibility("#p", false).await.unwrap();
    let read = frame.text("#p").await;
    assert!(matches!(read, Err(Error::Timeout(_))), "{read:?}");
    assert!(!frame.is_visible("#p").await.unwrap());
    page.click("#b").await.unwrap();
}

/// One pointer is for the page and all its frames: clicks at once wait for each other, and one that nobody waits
/// for any more lets the next one go on.
#[tokio::test]
async fn clicks_at_once_inside_and_outside_of_a_frame() {
    let (browser, _) = launch("far-clicks", &["--site-per-process"]);
    let context = open_sites(&browser, sites()).await;
    let page = context.page();
    let frame = page.frame("#f");
    for turn in 0..8 {
        let deep = frame.frame("#g");
        let clicks = tokio::join!(frame.click("#b"), page.click("#b"), deep.click("#b"));
        assert!(
            matches!(clicks, (Ok(()), Ok(()), Ok(()))),
            "{turn}: {clicks:?}"
        );
        let saved = frame.text("#out").await.unwrap().matches("saved").count();
        let outside = page.text("#out").await.unwrap().matches("outside").count();
        assert_eq!((saved, outside), (turn + 1, turn + 1));
    }
    for turn in 0..20 {
        let click = frame.click("#c");
        let _ = tokio::time::timeout(Duration::from_millis(turn * 4), click).await;
    }
    page.click("#b").await.unwrap();
    frame.click("#b").await.unwrap();
}

/// A page that opens tabs: `a` without an opener, `o` with one, `x` of another site, and `w` with a script.
fn opens() -> u16 {
    serve(move |path| {
        match path.split_once('?') {
        Some((_, port)) => format!(
            "<a id=a href=/tab target=_blank>A</a><a id=o href=/tab rel=opener target=_blank>O</a>\
            <a id=x href='http://localhost:{port}/tab' rel=opener target=_blank>X</a>\
            <button id=w onclick=\"out.append('before '); window.open('/tab'); out.append('after')\">W</button><p id=out></p>"
        ),
        None => "<title>Tab</title><p id=p></p><button id=b onclick=\"p.textContent = confirm('Sure?')\">B</button>\
            <script>const seen = [window.init, new Date(0).getHours(), innerWidth]; console.log('hello')</script>"
            .into(),
    }
    })
}

/// The first document of a tab has all that was set, however the page opens it.
#[tokio::test]
async fn a_tab_begins_with_what_the_page_has() {
    let port = opens();
    for args in [&[][..], &["--site-per-process"]] {
        let (browser, _) = launch("tabs", args);
        let context = open(&browser).await;
        let page = context.page();
        page.set_timezone("Asia/Tokyo").await.unwrap();
        page.add_init_script("window.init = (window.init ?? 0) + 1")
            .await
            .unwrap();
        page.goto(&format!("http://127.0.0.1:{port}/?{port}"))
            .await
            .unwrap();
        for link in ["#a", "#o", "#x", "#w"].repeat(5) {
            let tab = page.popup(page.click(link)).await.unwrap();
            assert!(tab.url().ends_with("/tab"), "{link}: {}", tab.url());
            tab.wait_until(Ready::Load).await.unwrap();
            let seen = tab.evaluate("seen", None).await.unwrap();
            assert_eq!(seen, serde_json::json!([1, 9, 1280]), "{link} {args:?}");
            assert_eq!(tab.console_messages().len(), 1);
            // Its dialogs are its own.
            tab.answer_dialog(Answer::Accept, tab.click("#b"))
                .await
                .unwrap();
            assert_eq!(tab.text("#p").await.unwrap(), "true");
            assert!(page.dialogs().is_empty());
            // So is the next document.
            tab.reload().await.unwrap();
            let seen = tab.evaluate("seen", None).await.unwrap();
            assert_eq!(seen, serde_json::json!([1, 9, 1280]), "{link} {args:?}");
            tab.close().await.unwrap();
            assert!(tab.is_closed() && !page.is_closed());
            let read = tab.title().await;
            assert!(matches!(read, Err(Error::Closed(_))), "{read:?}");
        }
        assert!(page.text("#out").await.unwrap().ends_with("before after"));
    }
}

/// A server that asks who it is gets the credentials in a tab too.
#[tokio::test]
async fn a_tab_has_the_credentials_of_its_context() {
    let port = private();
    let (browser, _) = launch("tab-credentials", &[]);
    let mut options = ContextOptions::default();
    options.http_credentials = vec![HttpCredentials::new("ada", "secret")];
    let context = browser.context_with("", options).await.unwrap();
    let page = context.page();
    for how in ["", "noopener"] {
        let open = format!("window.open('http://127.0.0.1:{port}/', '', '{how}') === 1");
        let opens = async { page.evaluate(&open, None).await };
        let tab = page.popup(opens).await.unwrap();
        tab.wait_until(Ready::Load).await.unwrap();
        let said = tab.console_messages().into_iter().map(|entry| entry.text);
        let said: Vec<_> = said.collect();
        assert_eq!(
            said,
            [
                format!("127.0.0.1:{port} in"),
                format!("localhost:{port} in")
            ]
        );
    }
}

/// While a step waits for a tab, Chrome holds every new one. The others go on: those of other contexts, those that
/// their pages open, and what a step that ended left.
#[tokio::test]
async fn tabs_that_nobody_waits_for_go_on() {
    let port = opens();
    let url = format!("http://127.0.0.1:{port}/?{port}");
    let (browser, _) = launch("held", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto(&url).await.unwrap();
    let kept = page.popup(page.click("#w")).await.unwrap();

    let others = async |turn: usize| {
        let other = open(&browser).await;
        let page = other.page();
        page.goto(&url).await.unwrap();
        for _ in 0..3 {
            page.click("#w").await.unwrap();
        }
        let out = page.text("#out").await.unwrap();
        assert_eq!(out.matches("after").count(), 3, "{turn}: {out}");
        let tab = page.popup(page.click("#a")).await.unwrap();
        assert_eq!(tab.title().await.unwrap(), "Tab");
    };
    futures_util::future::join_all((0..6).map(others)).await;

    // One that failed, one that waited in vain and those that nobody waits for any more.
    let failed = page.popup(page.click("#absent")).await;
    assert!(matches!(failed, Err(Error::Timeout(_))), "{failed:?}");
    let none = page.popup(page.count("p")).await;
    assert!(matches!(none, Err(Error::Timeout(_))), "{none:?}");
    for turn in 0..20 {
        let opening = page.popup(page.click("#w"));
        let _ = tokio::time::timeout(Duration::from_millis(turn * 6), opening).await;
    }
    page.click("#w").await.unwrap();
    page.assert_text("#out", "before after").await.unwrap();
    // And after the last one that somebody has.
    assert_eq!(kept.title().await.unwrap(), "Tab");
    drop(kept);
    let before = page.text("#out").await.unwrap().matches("after").count();
    page.click("#w").await.unwrap();
    let after = page.text("#out").await.unwrap().matches("after").count();
    assert_eq!(after, before + 1);
    drop(open(&browser).await);
}

/// A step that opens two tabs gives them in their order, and a tab goes with its context.
#[tokio::test]
async fn two_tabs_of_a_step_and_of_a_closed_context() {
    let port = opens();
    let (browser, _) = launch("two-tabs", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto(&format!("http://127.0.0.1:{port}/?{port}"))
        .await
        .unwrap();
    let mut second = None;
    let open = "window.open('/tab#one'); window.open('/tab#two'); 1";
    let first = page
        .popup(async {
            second = Some(page.popup(page.evaluate(open, None)).await?);
            Ok(())
        })
        .await
        .unwrap();
    let second = second.unwrap();
    assert!(first.url().ends_with("#one") && second.url().ends_with("#two"));
    second
        .evaluate("localStorage.setItem('a', '1')", None)
        .await
        .unwrap();
    let third = second
        .popup(second.evaluate("window.open('about:blank') && 1", None))
        .await
        .unwrap();
    let state = context.storage_state().await.unwrap();
    assert_eq!(state.local_storage.len(), 1);
    // A context stays without the tab that it began with.
    page.close().await.unwrap();
    assert_eq!(first.title().await.unwrap(), "Tab");
    context.close();
    for tab in [&first, &second, &third] {
        let read = tab.title().await;
        assert!(
            tab.is_closed() && matches!(read, Err(Error::Closed(_))),
            "{read:?}"
        );
    }
}

/// A drag inside of a frame looks at what covers its end, too: whoever is over the frame would get the drop.
#[tokio::test]
async fn a_drag_to_a_covered_place_of_a_frame_fails() {
    let (browser, _) = launch("covered-drag", &[]);
    for draggable in ["true", "false"] {
        let context = open(&browser).await;
        let page = context.page();
        let inside = format!(
            "<body style='margin:0'><div id=d draggable={draggable} style='width:40px;height:40px;background:red'></div>\
            <div id=t style='width:80px;height:60px;background:blue'></div>"
        );
        page.set_content(&format!(
            "<body style='margin:0'><iframe id=f style='border:0;width:300px;height:200px' srcdoc=\"{inside}\"></iframe>\
            <div id=cover style='position:fixed;top:40px;left:0;width:300px;height:160px'></div>"
        ))
        .await
        .unwrap();
        let dragged = page.frame("#f").drag("#d", "#t").await;
        assert!(
            matches!(&dragged, Err(Error::Timeout(why)) if why.contains("cover")),
            "draggable={draggable}: {dragged:?}"
        );
    }
}

/// A step that ends while it goes into a frame of another process leaves nothing half done for the next one.
#[tokio::test]
async fn a_step_that_was_dropped_on_its_way_into_a_frame_leaves_it_usable() {
    let (browser, _) = launch("dropped-entry", &["--site-per-process"]);
    let port = sites();
    // It goes on once for each answer of Chrome, so this drops it between any two of them.
    for turns in 1..16 {
        let context = open_sites(&browser, port).await;
        let frame = context.page().frame("#f");
        {
            let mut step = std::pin::pin!(frame.text("#p"));
            let mut left = turns;
            std::future::poll_fn(|context| {
                left -= 1;
                let is_over = step.as_mut().poll(context).is_ready() || left == 0;
                if is_over {
                    std::task::Poll::Ready(())
                } else {
                    std::task::Poll::Pending
                }
            })
            .await;
        }
        // What it had sent is answered by then.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let read = frame.text("#p").await;
        assert_eq!(read.unwrap(), "Fill it", "dropped after {turns} turns");
    }
}

/// A step that waits in a frame of another process ends with its context, and not with its own limit.
#[tokio::test]
async fn a_step_in_a_frame_of_another_process_ends_with_its_context() {
    let (browser, _) = launch("closed-far-step", &["--site-per-process"]);
    let port = sites();
    for _ in 0..3 {
        let context = open_sites(&browser, port).await;
        let frame = context.page().frame("#f");
        assert_eq!(frame.text("#p").await.unwrap(), "Fill it");
        let close = async {
            tokio::time::sleep(LIMIT / 3).await;
            context.close();
        };
        let (waited, ()) = tokio::join!(frame.click("#absent"), close);
        assert!(matches!(waited, Err(Error::Closed(_))), "{waited:?}");
    }
}

/// A context stays without the tab that it began with, and takes a state then too.
#[tokio::test]
async fn a_context_without_its_first_tab_takes_a_storage_state() {
    let (browser, _) = launch("state-without-tab", &[]);
    let context = open(&browser).await;
    let state = context.storage_state().await.unwrap();
    context.page().close().await.unwrap();
    context.storage_state().await.unwrap();
    context.set_storage_state(&state).await.unwrap();
}

/// The size that a page asks for is of that tab, and not of those that it opens.
#[tokio::test]
async fn a_tab_of_a_sized_tab_has_the_size_of_the_context() {
    let port = opens();
    let (browser, _) = launch("nested-size", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto(&format!("http://127.0.0.1:{port}/?{port}"))
        .await
        .unwrap();
    let sized = "window.open('/tab', '', 'width=400,height=300') && 1";
    let sized = page.popup(page.evaluate(sized, None)).await.unwrap();
    assert_eq!(sized.evaluate("innerWidth", None).await.unwrap(), 400);
    let nested = sized.popup(sized.evaluate("window.open('/tab') && 1", None));
    let nested = nested.await.unwrap();
    assert_eq!(nested.evaluate("innerWidth", None).await.unwrap(), 1280);
}

/// A policy that only reports refuses nothing.
#[tokio::test]
async fn a_style_goes_into_a_page_whose_policy_only_reports() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in server.incoming() {
            std::thread::spawn(move || {
                let mut stream = stream.unwrap();
                let _ = BufReader::new(&stream).read_line(&mut String::new());
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\
                    Content-Security-Policy-Report-Only: style-src 'none'\r\nContent-Length: 8\r\n\r\n<p>A</p>"
                );
            });
        }
    });
    let (browser, _) = launch("report-only", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto(&format!("http://127.0.0.1:{port}/"))
        .await
        .unwrap();
    let style = StyleTag::Content("p { display: none }".into());
    let added = page.add_style_tag(&style).await;
    assert!(!page.is_visible("p").await.unwrap());
    added.unwrap();
}

/// A frame that never answers again, once a step went into it, holds no step of the pointer beyond its limit.
#[tokio::test]
async fn a_frozen_page_does_not_hang_the_pointer_in_a_frame() {
    let (browser, _) = launch("frozen-frame", &[]);
    let one = async |step: &str| {
        let context = open(&browser).await;
        let page = context.page();
        page.set_content(
            "<iframe id=f srcdoc=\"<button id=b>B</button><p id=p>P</p>\"></iframe>\
            <script>onmessage = () => { for (;;); }</script>",
        )
        .await
        .unwrap();
        let frame = page.frame("#f");
        assert_eq!(frame.text("#p").await.unwrap(), "P");
        page.evaluate("setTimeout(() => { for (;;); }, 50) && 1", None)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let step = async {
            match step {
                "click" => frame.click("#b").await,
                "hover" => frame.hover("#b").await,
                _ => frame.drag("#b", "#p").await,
            }
        };
        tokio::time::timeout(HUNG, step).await
    };
    for (step, ended) in [
        ("click", one("click").await),
        ("hover", one("hover").await),
        ("drag", one("drag").await),
    ] {
        assert!(
            matches!(ended, Ok(Err(Error::Timeout(_)))),
            "{step}: {ended:?}"
        );
    }
}

/// Looking where something of a frame is, while the frame goes to other documents, gives a box or none.
#[tokio::test]
async fn the_box_in_a_frame_that_goes_elsewhere_is_no_error() {
    let (browser, _) = launch("box-leaving", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.set_content(
        "<iframe id=f srcdoc='<p id=p>P</p>'></iframe>\
        <script>setInterval(() => { f.srcdoc = '<p id=p>' + Math.random() + '</p>' }, 7)</script>",
    )
    .await
    .unwrap();
    for _ in 0..200 {
        page.frame("#f").bounding_box("#p").await.unwrap();
    }
}

/// A script of the context is for each of its tabs, once, whoever opened them and also when that one is closed.
#[tokio::test]
async fn a_script_of_the_context_reaches_every_tab_once() {
    let port = opens();
    let (browser, _) = launch("context-script", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto(&format!("http://127.0.0.1:{port}/?{port}"))
        .await
        .unwrap();
    let count = "window.times = (window.times ?? 0) + 1";
    let open = "window.open('/tab') && 1";
    let first = page.popup(page.evaluate(open, None)).await.unwrap();
    let nested = first.popup(first.evaluate(open, None)).await.unwrap();
    context.add_init_script(count).await.unwrap();
    let later = nested.popup(nested.evaluate(open, None)).await.unwrap();
    for tab in [page, &first, &nested, &later] {
        tab.reload().await.unwrap();
        assert_eq!(tab.evaluate("times", None).await.unwrap(), 1);
    }
    page.close().await.unwrap();
    first.close().await.unwrap();
    context.add_init_script(count).await.unwrap();
    let last = later.popup(later.evaluate(open, None)).await.unwrap();
    for tab in [&nested, &later, &last] {
        tab.reload().await.unwrap();
        assert_eq!(tab.evaluate("times", None).await.unwrap(), 2);
    }
    for tab in [&nested, &later, &last] {
        tab.close().await.unwrap();
    }
    let added = context.add_init_script(count).await;
    assert!(matches!(added, Err(Error::Closed(_))), "{added:?}");
}

/// What a tab that closed showed is still of its context, and so are the tabs that it opened.
#[tokio::test]
async fn a_closed_tab_leaves_its_origins_and_its_tabs_to_the_context() {
    let port = opens();
    let (browser, _) = launch("closed-opener", &[]);
    let context = open(&browser).await;
    let page = context.page();
    page.goto(&format!("http://127.0.0.1:{port}/?{port}"))
        .await
        .unwrap();
    let first = page.popup(page.click("#x")).await.unwrap();
    let keep = "localStorage.setItem('a', '1')";
    first.evaluate(keep, None).await.unwrap();
    let open = "window.open('/tab') && 1";
    let nested = first.popup(first.evaluate(open, None)).await.unwrap();
    first.close().await.unwrap();
    drop(first);
    let other = page.popup(page.evaluate(open, None)).await.unwrap();
    drop(other);
    let state = context.storage_state().await.unwrap();
    let origins: Vec<_> = state.local_storage.iter().map(|(one, _)| one).collect();
    assert_eq!(origins, [&format!("http://localhost:{port}")]);
    assert_eq!(nested.title().await.unwrap(), "Tab");
    context.close();
    assert!(nested.is_closed());
}

/// A wait in a frame is for the element that it found, also when another one matches by the time that it goes, and
/// when the whole frame goes, however soon.
#[tokio::test]
async fn an_element_that_leaves_a_frame_is_hidden() {
    let (browser, _) = launch("leaves-frame", &[]);
    for after in [100, 600] {
        for leave in [
            "f.contentDocument.body.innerHTML = '<p>New</p>'",
            "f.remove()",
        ] {
            let context = open(&browser).await;
            let page = context.page();
            page.set_content("<iframe id=f srcdoc='<p>Old</p>'></iframe>")
                .await
                .unwrap();
            let frame = page.frame("#f");
            assert_eq!(frame.text("p").await.unwrap(), "Old");
            let leaving = format!("setTimeout(() => {{ {leave} }}, {after}) && 1");
            page.evaluate(&leaving, None).await.unwrap();
            let hidden = frame.wait_for_state("p", State::Hidden).await;
            assert!(hidden.is_ok(), "{leave} after {after}: {hidden:?}");
        }
    }
}

/// An upload begins again when the document goes on to another one with the same input, in a page and in a frame.
#[tokio::test]
async fn an_upload_follows_its_input_to_the_next_document() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("a.txt");
    std::fs::write(&file, "first").unwrap();
    let (browser, _) = launch("upload-leaves", &[]);
    let port = serve(|path| {
        match path {
        "/framed" => "<iframe id=f src=/></iframe>".into(),
        _ => {
            "<input id=u type=file><script>setTimeout(() => location.reload(), Math.random() * 12)</script>".into()
        }
    }
    });
    let mut wrong = Vec::new();
    for (path, selector) in [
        ("/", "#u"),
        ("/framed", "#f >> internal:control=enter-frame >> #u"),
    ] {
        let context = open(&browser).await;
        let page = context.page();
        let _ = page.goto(&format!("http://127.0.0.1:{port}{path}")).await;
        let started = Instant::now();
        while started.elapsed() < 4 * LIMIT {
            let given = page.set_input_files(selector, &[&file]).await;
            // One that never finds the time for it is late, which is no concern here.
            if !matches!(given, Ok(()) | Err(Error::Timeout(_))) {
                wrong.push(format!("{path}: {given:?}"));
                break;
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Opening a named pipe would wait for somebody to write to it, with no limit, and hold back all that runs beside.
#[tokio::test]
async fn a_style_from_a_named_pipe_is_refused_at_once() {
    let folder = tempfile::tempdir().unwrap();
    let pipe = folder.path().join("style.css");
    let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    let (browser, _) = launch("style-pipe", &[]);
    let context = open(&browser).await;
    let writer = pipe.clone();
    // Lets a step that waits for it go on, so that this test ends.
    std::thread::spawn(move || {
        std::thread::sleep(3 * LIMIT);
        let _ = std::fs::write(writer, "p { color: red }");
    });
    let started = Instant::now();
    let added = context.page().add_style_tag(&StyleTag::Path(pipe)).await;
    let took = started.elapsed();
    assert!(
        matches!(added, Err(Error::Element(_))) && took < 2 * LIMIT,
        "{added:?} after {took:?}"
    );
}
