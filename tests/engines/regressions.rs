//! Pages on which the direct engine once ended otherwise than Playwright, or never.
use super::{Engine, Server, differences};

/// A name, the page, the steps as in [`differences::CASES`], how Playwright ends and how the direct
/// engine must end.
pub type Case = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

/// Cases that share the browser of each engine.
pub const CASES: &[Case] = &[
    (
        "lone surrogate in the console",
        "<p>A</p>",
        "script console.error('\u{1f600} failed'.slice(0, 1) + 'x')\nscript 1\nconsole",
        "null 1 1 []",
        "null 1 1 []",
    ),
    (
        "lone surrogate in an error",
        "<p>A</p>",
        "script setTimeout(() => { throw new Error('\u{1f600}'.slice(0, 1) + 'x') }) && 1\nscript new Promise(done => setTimeout(done, 100))\nerrors",
        "1 null \u{fffd}x []",
        "1 null \u{fffd}x []",
    ),
    (
        "lone surrogate in a text",
        "<p id=p>A</p><script>p.textContent = '\u{1f600}'.slice(0, 1) + 'x'</script>",
        "read-text #p",
        "\u{fffd}x []",
        "\u{fffd}x []",
    ),
    (
        "keys that end in nothing",
        "<input id=f>",
        "keys #f|Control+",
        "Element []",
        "Element []",
    ),
    (
        "value of a button",
        "<button id=b value=x>A</button>",
        "assert-value #b|x",
        "Element []",
        "Element []",
    ),
    (
        "read the value of a button",
        "<button id=b value=x>A</button>",
        "read-value #b",
        "Element []",
        "Element []",
    ),
    (
        "fill an inert date",
        "<div inert><input id=f type=date></div>",
        "fill #f|2026-12-27",
        "Timeout []",
        "Timeout []",
    ),
    (
        "select in an inert part",
        "<div inert><select id=s onchange='log(this.value)'><option>A<option>B</select></div>",
        "select #s|B",
        "Timeout []",
        "Timeout []",
    ),
    (
        "label of an earlier option",
        "<select id=s onchange='log(this.value)'><option value=first>First<option value=old>target<option value=target disabled>Actual</select>",
        "select #s|target",
        "[old]",
        "[old]",
    ),
    (
        "option disabled by ARIA",
        "<select id=s onchange='log(this.value)'><option>A<option aria-disabled=true>B</select>",
        "select #s|B",
        "Timeout []",
        "Timeout []",
    ),
    (
        "text with a zero-width space",
        "<p id=p>Not&#8203;Found</p>",
        "see NotFound",
        "Assertion []",
        "Assertion []",
    ),
    (
        "no text with a soft hyphen",
        "<p id=p>Sa&shy;ved</p>",
        "dont-see Saved",
        "[]",
        "[]",
    ),
    (
        "no text with a next line",
        "<p id=p></p><script>p.textContent = 'A\\u0085B'</script>",
        "dont-see A B",
        "Assertion []",
        "Assertion []",
    ),
    (
        "text of an SVG",
        "<svg id=status><title>Ready</title></svg>",
        "see-in #status|Ready",
        "Element []",
        "Element []",
    ),
    (
        "fragment of a page that still loads",
        "<p>A</p>",
        "go-commit /html?body=%3Cimg%20src=/slow?ms=3000%3E\ngo /html?body=%3Cimg%20src=/slow?ms=3000%3E#x",
        "Timeout []",
        "Timeout []",
    ),
    (
        "address of a fragment",
        "<p id=x>A</p>",
        "go /about\ngo /about#x\nurl",
        "/about#x []",
        "/about#x []",
    ),
    (
        "page that forbids eval",
        "",
        "go /no-eval\nscript 1 + 1",
        "2 [forbidden]",
        "2 [forbidden]",
    ),
    (
        "half of a pair that a script gives",
        "<p>A</p>",
        "script '\u{1f600}'.slice(0, 1) + 'x'",
        "\"\u{fffd}x\" []",
        "\"\u{fffd}x\" []",
    ),
    (
        "what a worker writes and throws",
        "<script>new Worker(URL.createObjectURL(new Blob([\"console.log('hi'); throw new Error('broken')\"])))</script>",
        "script new Promise(done => setTimeout(done, 500))\nconsole\nerrors",
        "null 1 broken []",
        "null 1 broken []",
    ),
    (
        "quoted index of :nth-match()",
        "<button id=a>A</button><button id=b>B</button>",
        "click :nth-match(button, \"2\")",
        "Selector []",
        "Selector []",
    ),
    (
        "state with a cookie that is refused",
        "",
        "add-cookies [{\"name\":\"user\",\"value\":\"ada\",\"domain\":\"127.0.0.1\"}]\nrefused restore {\"cookies\":[{\"name\":\"user\",\"value\":\"eva\",\"domain\":\"127.0.0.1\",\"sameSite\":\"Bogus\"}],\"origins\":[]}\ncookies",
        r#"refused [[{"name":"user","value":"ada","domain":"127.0.0.1","path":"/","expires":-1.0,"httpOnly":false,"secure":false,"sameSite":"Lax"}],[]] []"#,
        r#"refused [[{"name":"user","value":"ada","domain":"127.0.0.1","path":"/","expires":-1.0,"httpOnly":false,"secure":false,"sameSite":"Lax"}],[]] []"#,
    ),
    (
        "headers of a worker",
        "<p>A</p>",
        "headers x-role=admin\nscript new Promise(done => { const url = JSON.stringify(location.origin + '/headers'); new Worker(URL.createObjectURL(new Blob([`fetch(${url}).then(r => r.text()).then(t => postMessage(t.includes('admin')))`]))).onmessage = event => done(event.data) })",
        "true []",
        "true []",
    ),
    (
        "worker that is offline",
        "<p>A</p>",
        "script new Promise(done => { const url = JSON.stringify(location.origin + '/headers'); window.w = new Worker(URL.createObjectURL(new Blob([`onmessage = () => fetch(${url}).then(() => postMessage('sent'), () => postMessage('failed')); postMessage('up')`]))); w.onmessage = event => done(event.data) })\noffline true\nscript new Promise(done => { w.onmessage = event => done(event.data); w.postMessage(1) })\noffline false\nscript new Promise(done => { w.onmessage = event => done(event.data); w.postMessage(1) })",
        "\"up\" \"failed\" \"sent\" []",
        "\"up\" \"failed\" \"sent\" []",
    ),
    (
        "fractional index of :nth-match()",
        "<button id=a onclick=\"log('a')\">A</button><button id=b onclick=\"log('b')\">B</button>",
        "click :nth-match(button, 1.5)",
        "Script []",
        "Selector []",
    ),
    (
        "value of a field in XHTML",
        "",
        "script setTimeout(() => location.href = URL.createObjectURL(new Blob([`<html xmlns='http://www.w3.org/1999/xhtml'><body><input id='f' value='ready'/></body></html>`], { type: 'application/xhtml+xml' })), 0) && 1\nvisible #f\nassert-value #f|ready",
        "1 Element []",
        "1 Element []",
    ),
    (
        "reload answered with no page at all",
        "<p>A</p>",
        "script history.replaceState(null, '', '/nothing')\nreload",
        "null Navigation []",
        "null Navigation []",
    ),
    (
        "reload that turns into a download",
        "<p>A</p>",
        "script history.replaceState(null, '', '/file')\nreload",
        "null Navigation []",
        "null Navigation []",
    ),
    (
        "download while the page reloads",
        "<a id=a download=f.txt href=data:,x>file</a>",
        "navigation-limit 10000\nscript history.replaceState(null, '', '/slow?ms=2000'); setTimeout(() => a.click(), 300); 1\nreload\nscript location.pathname",
        "1 \"/slow\" []",
        "1 \"/slow\" []",
    ),
    // Playwright reads nothing of Chrome's own page about the failure, the log of these cases included.
    (
        "reload without a network",
        "<p>A</p>",
        "offline true\nreload",
        "Navigation",
        "Navigation []",
    ),
    (
        "back without a network",
        "",
        "go /slow?ms=1\ngo /about\noffline true\nback",
        "Navigation",
        "Navigation []",
    ),
    (
        "page that leaves while it reloads",
        "",
        "script history.replaceState(null, '', '/slow?ms=2000'); setTimeout(() => location.href = '/about', 300); 1\nreload\nscript location.pathname",
        "1 \"/about\" []",
        "1 \"/about\" []",
    ),
    (
        "reload that comes to nothing",
        "",
        "script history.replaceState(null, '', '/nothing'); setTimeout(() => location.href = '/about', 700); 1\nreload",
        "1 Navigation []",
        "1 Navigation []",
    ),
    (
        "back within a page that still loads",
        "",
        "go-commit /html?body=%3Cimg%20src=/slow?ms=3000%3E\nscript history.pushState(null, '', '#x')\nnavigation-limit 500\nback",
        "null Timeout []",
        "null Timeout []",
    ),
];

/// The cases that end otherwise than they must.
pub async fn failures(server: &Server) -> Vec<String> {
    let only = std::env::var("ENGINES_ONLY").unwrap_or_default();
    let mut failures = Vec::new();
    for (name, page, steps, playwright, direct) in CASES {
        if !name.contains(&only) {
            continue;
        }
        for (engine, wanted) in [(Engine::Playwright, playwright), (Engine::Direct, direct)] {
            let ended = differences::run(engine, server, &(name, page, steps)).await;
            if ended != *wanted {
                failures.push(format!(
                    "{name}, {}: must end in {wanted:?}, not in {ended:?}",
                    engine.name()
                ));
            }
        }
    }
    failures
}
