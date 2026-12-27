//! Pages that make a step wait, fail or land elsewhere, and what each engine does with them.
use std::time::Duration;

use super::{Engine, Limits, Server, Step, Tab};

pub const LIMITS: Limits = Limits {
    action: Duration::from_millis(1000),
    assertion: Duration::from_millis(500),
};

/// Writes down the events that reach the page, in `#log`.
const LOG: &str = "<p id=log></p><script>const log = text => document.getElementById('log').textContent += text + ' ';\
    addEventListener('click', event => log('click:' + (event.target.id || event.target.localName)), true)</script>";

pub type Case = (&'static str, &'static str, &'static str);

/// A name, the page, and the steps: one a line, and the first that fails ends the case.
pub const CASES: &[Case] = &[
    ("missing element", "<p>Nothing</p>", "click #absent"),
    (
        "two matches",
        "<button>A</button><button>B</button>",
        "click button",
    ),
    (
        "two matches of a text assertion",
        "<b>A</b><b>B</b>",
        "see-in b|A",
    ),
    (
        "two matches that become one",
        "<p class=toast>Saved</p><p class=toast>Saved</p><script>setTimeout(() => document.querySelector('.toast').remove(), 150)</script>",
        "visible .toast",
    ),
    (
        "two visible matches",
        "<p class=toast>Saved</p><p class=toast>Saved</p>",
        "visible .toast",
    ),
    (
        "hidden element",
        "<button id=b hidden>A</button>",
        "click #b",
    ),
    (
        "element without size",
        "<button id=b style='width:0;height:0;padding:0;border:0;overflow:hidden'></button>",
        "click #b",
    ),
    (
        "transparent element",
        "<button id=b style='opacity:0'>A</button>",
        "visible #b\nclick #b",
    ),
    (
        "visibility hidden",
        "<button id=b style='visibility:hidden'>A</button>",
        "hidden #b\nclick #b",
    ),
    (
        "closed details",
        "<details><summary>More</summary><button id=b>A</button></details>",
        "hidden #b\nclick summary\nclick #b",
    ),
    (
        "covered element",
        "<button id=b>A</button><div id=cover style='position:fixed;inset:0'></div>",
        "click #b",
    ),
    (
        "covered for a while",
        "<button id=b>A</button><div id=cover style='position:fixed;inset:0'></div><script>setTimeout(() => cover.remove(), 300)</script>",
        "click #b",
    ),
    (
        "covered when the pointer comes",
        "<button id=b>A</button><div id=cover style='position:fixed;inset:0;display:none'></div><script>b.onmousemove = () => cover.style.display = 'block'</script>",
        "click #b",
    ),
    (
        "no pointer events",
        "<button id=b style='pointer-events:none'>A</button>",
        "click #b",
    ),
    (
        "disabled button",
        "<button id=b disabled>A</button>",
        "click #b",
    ),
    (
        "button in a disabled fieldset",
        "<fieldset disabled><button id=b>A</button></fieldset>",
        "click #b",
    ),
    (
        "aria-disabled button",
        "<button id=b aria-disabled=true>A</button>",
        "click #b",
    ),
    (
        "inert button",
        "<div inert><button id=b>A</button></div>",
        "click #b",
    ),
    (
        "enabled later",
        "<button id=b disabled>A</button><script>setTimeout(() => b.disabled = false, 200)</script>",
        "click #b",
    ),
    (
        "appears later",
        "<div id=root></div><script>setTimeout(() => root.innerHTML = '<button id=b>A</button>', 200)</script>",
        "click #b",
    ),
    (
        "moves for a while",
        "<button id=b style='position:absolute;left:0'>A</button><script>let x = 0; const move = setInterval(() => { b.style.left = (x += 9) + 'px'; if (x > 200) { clearInterval(move); log('still') } }, 10)</script>",
        "click #b",
    ),
    (
        "moves for ever",
        "<button id=b style='position:absolute;left:0'>A</button><script>let x = 0; const move = () => { b.style.left = (x += 3) + 'px'; requestAnimationFrame(move) }; move()</script>",
        "click #b",
    ),
    (
        "replaced while it waits",
        "<div id=root><button id=b disabled>A</button></div><script>setTimeout(() => root.innerHTML = '<button id=b>B</button>', 200)</script>",
        "click #b",
    ),
    (
        "replaced all the time",
        "<div id=root></div><script>const draw = () => root.innerHTML = '<button id=b>A</button>'; draw(); setInterval(draw, 40)</script>",
        "click #b",
    ),
    (
        "below the fold",
        "<div style='height:3000px'></div><button id=b>A</button>",
        "click #b",
    ),
    (
        "in a scrolled box",
        "<div style='height:100px;overflow:auto'><div style='height:900px'></div><button id=b>A</button></div>",
        "click #b",
    ),
    (
        "under a fixed header",
        "<header style='position:fixed;top:0;left:0;right:0;height:400px;background:red'></header><div style='height:1500px'></div><button id=b>A</button><div style='height:1500px'></div><script>scrollTo(0, 1500)</script>",
        "click #b",
    ),
    (
        "outside of the page",
        "<button id=b style='position:fixed;left:-500px'>A</button>",
        "click #b",
    ),
    (
        "label of a hidden checkbox",
        "<label id=l><input id=c type=checkbox style='display:none'>Agree</label>",
        "click #l\nread-checked #c",
    ),
    (
        "check a label",
        "<label id=l><input id=c type=checkbox>Agree</label>",
        "check #l\nread-checked #c",
    ),
    (
        "check that changes nothing",
        "<input id=c type=checkbox onclick='return false'>",
        "check #c",
    ),
    ("check a text field", "<input id=c>", "check #c"),
    (
        "role checkbox",
        "<div id=c role=checkbox aria-checked=false onclick='this.setAttribute(\"aria-checked\", true)'>A</div>",
        "check #c\nread-checked #c",
    ),
    ("fill a paragraph", "<p id=f>A</p>", "fill #f|x"),
    (
        "fill a label",
        "<label id=l>Name <input id=f></label>",
        "fill #l|x\nread-value #f",
    ),
    (
        "fill a read-only field",
        "<input id=f readonly>",
        "fill #f|x",
    ),
    ("fill a checkbox", "<input id=f type=checkbox>", "fill #f|x"),
    (
        "fill a number",
        "<input id=f type=number>",
        "fill #f|12\nread-value #f\nfill #f|abc",
    ),
    (
        "fill a date",
        "<input id=f type=date onchange='log(this.value)'>",
        "fill #f|2026-12-27\nread-value #f\nfill #f|tomorrow",
    ),
    (
        "fill rich text",
        "<div id=f contenteditable>Old</div>",
        "fill #f|New\nread-text #f",
    ),
    (
        "fill to nothing",
        "<input id=f value=old oninput='log(\"input\")' onchange='log(\"change\")'>",
        "fill #f|\nread-value #f",
    ),
    (
        "fill past the maximum length",
        "<input id=f maxlength=3>",
        "fill #f|abcdef\nread-value #f",
    ),
    (
        "events of filling",
        "<input id=f value=old><input id=g><script>for (const type of ['keydown','beforeinput','input','change','blur']) f.addEventListener(type, event => log(type + event.isTrusted))</script>",
        "fill #f|new\nclick #g",
    ),
    (
        "events of typing",
        "<input id=f><script>for (const type of ['keydown','keypress','input','keyup']) f.addEventListener(type, event => log(type + (event.code ?? '')))</script>",
        "type #f|A é",
    ),
    (
        "typing after a value",
        "<input id=f value=ab>",
        "type #f|c\nread-value #f",
    ),
    (
        "select a missing option",
        "<select id=s><option>A</option></select>",
        "select #s|B",
    ),
    (
        "select a late option",
        "<select id=s><option>A</option></select><script>setTimeout(() => s.add(new Option('B')), 200)</script>",
        "select #s|B\nread-value #s",
    ),
    (
        "select a disabled option",
        "<select id=s><option>A</option><option disabled>B</option></select>",
        "select #s|B",
    ),
    ("select on a field", "<input id=s>", "select #s|B"),
    ("unknown key", "<input id=f>", "keys #f|Nothing"),
    (
        "select all and delete",
        "<input id=f value=abc>",
        "keys #f|Control+a\nkeys #f|Delete\nread-value #f",
    ),
    (
        "tab moves the focus",
        "<input id=f><input id=g>",
        "keys #f|Tab\nscript document.activeElement.id",
    ),
    (
        "hidden text",
        "<p hidden>Secret</p><p>Shown</p>",
        "see Shown\nsee Secret",
    ),
    (
        "text in capitals by style",
        "<p style='text-transform:uppercase'>Mixed</p>",
        "see MIXED\nsee Mixed",
    ),
    (
        "text across elements",
        "<p>One <b>two</b>\n three</p>",
        "see One two three",
    ),
    (
        "text goes away",
        "<p id=t>Loading</p><script>setTimeout(() => t.remove(), 200)</script>",
        "dont-see Loading",
    ),
    ("text stays", "<p>Loading</p>", "dont-see Loading"),
    ("text of a field", "<input value=Typed>", "see Typed"),
    (
        "exact text selector",
        "<button>Save all</button><button>Save</button>",
        "click text=\"Save\"",
    ),
    (
        "loose text selector",
        "<button id=b>  save\n  all </button>",
        "click text=Save All",
    ),
    (
        "text of a submit input",
        "<input id=b type=button value=Send>",
        "click text=Send",
    ),
    (
        "text-is selector",
        "<b id=x>Pick me</b><b id=y>Pick</b>",
        "click b:text-is(\"Pick\")",
    ),
    (
        "nth selector",
        "<b id=x>1</b><b id=y>2</b>",
        "click b >> nth=1\nclick b >> nth=-2",
    ),
    (
        "visible selector",
        "<b id=x hidden>1</b><b id=y>2</b>",
        "click b >> visible=true\nclick b:visible",
    ),
    (
        "shadow DOM",
        "<div id=host></div><script>host.attachShadow({mode:'open'}).innerHTML = '<button id=inner>In</button>'; host.shadowRoot.getElementById('inner').onclick = () => log('inner')</script>",
        "click #inner\nclick text=In",
    ),
    (
        "press by label",
        "<button id=b aria-label='Close dialog'>x</button>",
        "press Close",
    ),
    (
        "press a heading's namesake",
        "<h1>Save</h1><button id=b>Save</button>",
        "press Save",
    ),
    (
        "press a button hidden from assistive technology",
        "<button id=b aria-hidden=true>Save</button>",
        "press Save",
    ),
    (
        "press an image button",
        "<button id=b><img alt=Search src=data:,></button>",
        "press Search",
    ),
    ("invalid selector", "<p>A</p>", "click p[["),
    (
        "frame selector",
        "<iframe srcdoc='<button id=b>In</button>'></iframe>",
        "click iframe >> internal:control=enter-frame >> #b",
    ),
    (
        "element in a frame",
        "<iframe srcdoc='<button id=b>In</button>'></iframe>",
        "click #b",
    ),
    (
        "click opens a page",
        "<a id=b href=/about>Go</a>",
        "click #b\nurl\nread-text h1",
    ),
    (
        "click opens a slow page",
        "<a id=b href='/slow?ms=300'>Go</a>",
        "click #b\nurl",
    ),
    (
        "click opens a page later",
        "<button id=b onclick=\"setTimeout(() => location.href = '/about', 100)\">Go</button>",
        "click #b\nsee About Page",
    ),
    (
        "click submits a form",
        "<form action=/about><button id=b>Go</button></form>",
        "click #b\nurl",
    ),
    (
        "navigation while waiting",
        "<p>Leaving</p><script>setTimeout(() => location.href = '/late', 100)</script>",
        "click #late\nsee continued",
    ),
    (
        "navigation while asserting",
        "<p>Leaving</p><script>setTimeout(() => location.href = '/about', 100)</script>",
        "see About Page",
    ),
    (
        "navigation while reading",
        "<p>Leaving</p><script>setTimeout(() => location.href = '/about', 100)</script>",
        "read-text h1",
    ),
    (
        "navigation during a script",
        "<p>Leaving</p>",
        "script new Promise(() => location.href = '/about')",
    ),
    (
        "click that answers nothing",
        "<a id=b href=/nothing>Go</a>",
        "click #b\nread-text #b",
    ),
    (
        "click that downloads",
        "<a id=b href=/file>Go</a>",
        "click #b\nread-text #b",
    ),
    (
        "click that opens a tab",
        "<a id=b target=_blank href=/about>Go</a>",
        "click #b\nread-text #b",
    ),
    (
        "click to a fragment",
        "<a id=b href=#there>Go</a><p id=there>There</p>",
        "click #b\nscript location.hash",
    ),
    (
        "history changes the path",
        "<button id=b onclick=\"history.pushState(null, '', '/pushed?x=1')\">Go</button>",
        "click #b\npath /pushed",
    ),
    (
        "console after loading",
        "<script>console.log('a'); console.error('b')</script>",
        "console",
    ),
    ("wrong path", "<p>A</p>", "path /elsewhere"),
    (
        "alert",
        "<button id=b onclick=\"alert('Hi'); log('after')\">A</button>",
        "click #b",
    ),
    (
        "confirm",
        "<button id=b onclick=\"log(confirm('Sure?'))\">A</button>",
        "click #b",
    ),
    (
        "prompt",
        "<button id=b onclick=\"log(prompt('Name?', 'x'))\">A</button>",
        "click #b",
    ),
    (
        "script that throws",
        "<p>A</p>",
        "script (() => { throw new Error('no') })()",
    ),
    ("script with a syntax error", "<p>A</p>", "script let ("),
    (
        "script that is a function",
        "<p id=p>A</p>",
        "script () => document.getElementById('p').textContent",
    ),
    (
        "script of statements",
        "<p>A</p>",
        "script window.x = 1; window.x + 1",
    ),
    ("script that gives nothing", "<p>A</p>", "script undefined"),
    ("script that gives a date", "<p>A</p>", "script new Date(0)"),
    ("script that gives NaN", "<p>A</p>", "script NaN"),
    (
        "script that gives an element",
        "<p>A</p>",
        "script document.body",
    ),
    (
        "script that gives a map",
        "<p>A</p>",
        "script new Map([[1, 2]])",
    ),
    (
        "script that gives a cycle",
        "<p>A</p>",
        "script (() => { const a = {}; a.a = a; return a })()",
    ),
    (
        "page that freezes",
        "<button id=b>A</button>",
        "script setTimeout(() => { const end = Date.now() + 1500; while (Date.now() < end); }, 0) && 1\nclick #b",
    ),
    (
        "page that replaces builtins",
        "<button id=b>A</button><script>window.Promise = null; Array.prototype.map = null; document.querySelectorAll = null; Element.prototype.matches = null</script>",
        "click #b\nsee A",
    ),
    (
        "page that stops events",
        "<button id=b>A</button><script>for (const type of ['mousedown','pointerdown','click']) addEventListener(type, event => event.stopImmediatePropagation(), true)</script>",
        "click #b",
    ),
];

/// The cases that end differently: what Playwright leaves, and what the direct engine leaves.
pub const DIFFERENT: &[(&str, &str, &str)] = &[
    // Both miss, but Playwright's guard lets the listeners of the page that came first see the stray click.
    (
        "covered when the pointer comes",
        "Timeout [click:cover]",
        "Timeout []",
    ),
    // Playwright 1.65 empties the field and goes on.
    (
        "fill a date",
        "2026-12-27 [2026-12-27]",
        "2026-12-27 Element [2026-12-27]",
    ),
    // Both fail; `browser_select` of laravel-testing-rs fails in its own script.
    ("select on a field", "Script []", "Element []"),
    // Not covered.
    ("frame selector", "[]", "Selector []"),
    // The direct engine returns what `JSON.stringify` keeps.
    (
        "script that gives a date",
        "\"1970-01-01T00:00:00.000Z\" []",
        "{} []",
    ),
    (
        "script that gives an element",
        "\"ref: <Node>\" []",
        "{} []",
    ),
    ("script that gives a cycle", "{\"a\":null} []", "Script []"),
];

/// The cases that end by when things happen: `repeat_a_case` counts how. Messages of the console can
/// come after the answer to `goto` on Playwright, and never do on the direct engine's one pipe.
/// The other cases' events depend on when a step meets the page, on either engine. Under load both can
/// click the first case's button twice as its listeners see it, when it is replaced under the pointer.
pub const RACES: &[&str] = &[
    "replaced all the time",
    "navigation during a script",
    "console after loading",
];

/// What a case left: what its steps read, the failure if any, and the events that reached the page.
pub async fn run(engine: Engine, server: &Server, (_, page, steps): &Case) -> String {
    let tab = Tab::open(engine, &server.url, LIMITS).await;
    let result = tab.html(&format!("{LOG}{page}")).await;
    follow(engine, tab, result, steps).await
}

/// Takes the steps in a tab whose first page is open, or failed to.
pub async fn follow(engine: Engine, tab: Tab, opened: Step, steps: &str) -> String {
    let mut seen = Vec::new();
    let result: Step = async {
        opened?;
        for line in steps.lines() {
            let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
            let (target, value) = match verb {
                "fill" | "type" | "keys" | "select" | "see-in" => rest.split_once('|').unwrap(),
                _ => (rest, ""),
            };
            match verb {
                "click" => tab.click(target).await?,
                "press" => tab.press(target).await?,
                "fill" => tab.fill(target, value).await?,
                "type" => tab.type_text(target, value).await?,
                "keys" => tab.keys(target, value).await?,
                "select" => tab.select(target, value).await?,
                "check" => tab.set_checked(target, true).await?,
                "see" => tab.see(target).await?,
                "dont-see" => tab.dont_see(target).await?,
                "see-in" => tab.see_in(target, value, false).await?,
                "visible" => tab.assert_visible(target, true).await?,
                "hidden" => tab.assert_visible(target, false).await?,
                "path" => tab.assert_path(target).await?,
                "read-text" => seen.push(tab.text(target).await?),
                "read-value" => seen.push(tab.value(target).await?),
                "read-checked" => seen.push(tab.is_checked(target).await?.to_string()),
                "script" => seen.push(tab.script(target).await?.to_string()),
                "url" => seen.push(tab.url()),
                "errors" => seen.push(format!("{:?}", tab.page_errors())),
                "console" => seen.push(tab.console().len().to_string()),
                _ => panic!("no step {verb}"),
            }
        }
        Ok(())
    }
    .await;
    if let Err(failure) = result {
        if std::env::var_os("ENGINES_VERBOSE").is_some() {
            eprintln!("  {} {:?}", engine.name(), failure.message);
        }
        seen.push(format!("{:?}", failure.kind));
    }
    // A page that went elsewhere has no log.
    if let Ok(log) = tab
        .script("document.getElementById('log')?.textContent.trim() ?? ''")
        .await
    {
        seen.push(format!("[{}]", log.as_str().unwrap_or_default()));
    }
    tab.close().await;
    seen.join(" ")
}
