//! Keys that stay down, drags and what a whole document says, in the form of `differences`.
use super::differences::{Case, size};

/// Writes down what the page hears of a drag, and lets `#b` take it.
macro_rules! draggable {
    ($more:literal) => {
        concat!(
            "<style>div{width:60px;height:60px;margin:9px;background:tan}</style><div id=a draggable=true>A</div><div id=b>B</div>\
             <script>a.addEventListener('dragstart', event => { log('start'); event.dataTransfer.setData('text', 'x') });\
             a.addEventListener('dragend', () => log('end'));\
             b.addEventListener('dragover', event => event.preventDefault());\
             b.addEventListener('drop', event => { event.preventDefault(); log('drop:' + event.dataTransfer.getData('text')) });\
             addEventListener('mouseup', event => log('mouseup:' + event.target.id))</script>",
            $more
        )
    };
}

/// A field and a checkbox that come late, in a page that is busy for a while when it hears of an event.
macro_rules! late {
    ($event:literal) => {
        concat!(
            "<div id=late hidden><input id=a><input id=b type=checkbox></div><script>setTimeout(() => { late.hidden = false }, 650);\
             addEventListener('",
            $event,
            "', () => { for (const end = performance.now() + 700; performance.now() < end;); }, { once: true })</script>"
        )
    };
}

const KEYS: &str = "<input id=a><button id=b>B</button><script>for (const type of ['keydown', 'keyup', 'click'])\
    addEventListener(type, event => log(type + event.key + event.code + event.location + event.shiftKey + event.ctrlKey + event.repeat))</script>";

pub const CASES: &[Case] = &[
    (
        "keys: held while others are pressed",
        KEYS,
        "hold Shift\nclick #b\nkeys #a|KeyA\nkeys #a|a\ntype #a|bC\nrelease Shift\nkeys #a|KeyA\nscript a.value",
    ),
    (
        "keys: held twice",
        KEYS,
        "hold Control\nhold Control\nclick #b\nrelease Control\nclick #b",
    ),
    ("keys: held, unknown", KEYS, "hold Nothing"),
    (
        "keys: held during a click with keys of its own",
        KEYS,
        "hold Control\nshift-click #b\nrelease Control\nhold Shift\nshift-click #b\nrelease Shift",
    ),
    (
        "keys: by their code",
        KEYS,
        "keys #a|Digit1\nkeys #a|Shift+Digit1\nkeys #a|Shift+Minus\nkeys #a|F1\nkeys #a|Insert\nkeys #a|NumpadAdd\nkeys #a|Numpad1\nkeys #a|ShiftRight\nkeys #a|ControlOrMeta+b\nscript a.value",
    ),
    (
        "drag: to what takes it",
        draggable!(""),
        "drag #a|#b\nscript new Promise(done => setTimeout(done, 100))",
    ),
    (
        "drag: to what doesn't",
        draggable!("<div id=c>C</div>"),
        "drag #a|#c\nscript new Promise(done => setTimeout(done, 100))",
    ),
    (
        "drag: prevented",
        draggable!(
            "<script>a.addEventListener('dragstart', event => event.preventDefault())</script>"
        ),
        "drag #a|#b",
    ),
    ("drag: with the pointer", draggable!(""), "drag #b|#a"),
    (
        "drag: covered when the pointer comes",
        draggable!(
            "<script>a.addEventListener('mousemove', () => \
             a.insertAdjacentHTML('afterend', '<div id=cover style=\"position:relative;margin-top:-69px\">C</div>'), { once: true })</script>"
        ),
        "drag #a|#b",
    ),
    ("drag: from nothing", draggable!(""), "drag #absent|#b"),
    ("drag: to nothing", draggable!(""), "drag #a|#absent"),
    ("fill: inert", "<div inert><input id=a></div>", "fill #a|x"),
    (
        "select: inert",
        "<div inert><select id=a><option>x</select></div>",
        "select #a|x",
    ),
    (
        "select: leaves the focus",
        "<input id=b><select id=a><option>x<option>y</select>",
        "focus #b\nselect #a|y\nscript document.activeElement.id",
    ),
    (
        "go: to a fragment",
        "<p id=a>A</p>",
        "script location.pathname + location.search\ngo /about\ngo /about#a\nscript location.hash\ngo /about#b\nscript location.hash\nback\nscript location.hash",
    ),
    (
        "document: title and source",
        "<title>A &amp; B</title><p>C</p>",
        "page-title\npage-source\nscript document.title = ''\npage-title",
    ),
    (
        "editable: each kind",
        "<input id=a><input id=b readonly><input id=c disabled><p id=d>D</p>",
        "editable #a\neditable #b\neditable #c\neditable #d",
    ),
    (
        "contents: hidden too",
        "<p>A</p><p hidden>B</p>",
        "all-contents p",
    ),
    // The element comes after 650 ms, and the page then works for 700: past the limit of the whole step.
    (
        "limit: a hover that the page is slow to take",
        late!("mousemove"),
        "hover #a",
    ),
    (
        "limit: a click that the page is slow to take",
        late!("click"),
        "click #a",
    ),
    (
        "limit: keys that the page is slow to take",
        late!("keydown"),
        "type #a|x",
    ),
    (
        "limit: a choice that the page is slow to check",
        late!("change"),
        "check #b",
    ),
    (
        "hover: covered when the pointer comes",
        "<div id=a style='width:60px;height:60px;background:tan'>A</div>\
         <script>addEventListener('mousemove', event => log('move:' + event.target.id));\
         a.addEventListener('pointerover', () => a.insertAdjacentHTML('afterend', '<div id=c style=\"position:relative;margin-top:-60px;height:60px\">C</div>'), { once: true })</script>",
        "hover #a",
    ),
    (
        "hover: covered for a while when the pointer comes",
        "<div id=a style='width:60px;height:60px;background:tan'>A</div>\
         <script>addEventListener('mousemove', event => log('move:' + event.target.id));\
         a.addEventListener('pointerover', () => { a.insertAdjacentHTML('afterend', '<div id=c style=\"position:relative;margin-top:-60px;height:60px\">C</div>');\
         setTimeout(() => c.remove(), 200) }, { once: true })</script>",
        "hover #a",
    ),
    (
        "wait: each state, now",
        "<p id=a>A</p><p id=b hidden>B</p>",
        "wait-for #a|attached\nwait-for #a|visible\nwait-for #b|attached\nwait-for #b|hidden\nwait-for #c|hidden\nwait-for #c|detached",
    ),
    (
        "wait: each state, later",
        "<p id=a>A</p><p id=b hidden>B</p><p id=d>D</p><script>const later = change => { setTimeout(change, 200) }</script>",
        // What each waits for comes after it began, and is there when it ends.
        "script later(() => document.body.insertAdjacentHTML('beforeend', '<p id=c hidden>C</p>'))\nwait-for #c|attached\nids p\n\
         script later(() => a.remove())\nwait-for #a|detached\nids p\n\
         script later(() => { b.hidden = false })\nwait-for #b|visible\nany-visible #b\n\
         script later(() => { d.hidden = true })\nwait-for #d|hidden\nany-visible #d",
    ),
    ("wait: never hidden", "<p id=a>A</p>", "wait-for #a|hidden"),
    (
        "wait: never visible",
        "<p id=a hidden>A</p>",
        "wait-for #a|visible",
    ),
    (
        "wait: never detached",
        "<p id=a>A</p>",
        "wait-for #a|detached",
    ),
    (
        "wait: two matches, strict",
        "<p>A</p><p>B</p>",
        "wait-for p|visible\nwait-for p|visible|strict",
    ),
    (
        "wait: the first of two is hidden",
        "<p hidden>A</p><p>B</p>",
        "any-visible p\nwait-for p|visible",
    ),
    (
        "visible: none of them",
        "<p hidden>A</p><p hidden>B</p>",
        "any-visible p\nany-visible b",
    ),
    (
        "viewport: another size",
        "<p>A</p>",
        concat!(
            "viewport 500x900\nscript ",
            size!(),
            "\nviewport 900x500\nscript ",
            size!()
        ),
    ),
    (
        "picture: a JPEG of an element",
        "<p id=a style='width:80px;height:40px;background:linear-gradient(red, blue)'>A</p>",
        "jpeg-of #a|80\njpeg-of #a|20",
    ),
    (
        "function: true later",
        "<script>setTimeout(() => window.ready = 'yes', 200)</script>",
        "wait-function window.ready\nscript window.ready",
    ),
    (
        "function: with a state of its own",
        "<p>A</p>",
        "wait-function (() => { let looks = 0; return () => ++looks > 3 })()\nwait-function () => 1",
    ),
    (
        "function: a promise",
        "<p>A</p>",
        "wait-function new Promise((done) => setTimeout(() => { window.done = 1; done(0) }, 100))\nscript window.done",
    ),
    (
        "function: true in the next document",
        "<script>setTimeout(() => location.href = '/about', 200)</script>",
        "wait-function location.pathname === '/about'\nscript location.pathname",
    ),
    (
        "function: throws",
        "<script>addEventListener('unhandledrejection', () => log('unhandled'))</script>",
        "wait-function window.absent.name",
    ),
    (
        "function: throws later",
        "<p>A</p>",
        "wait-function (() => { let looks = 0; return () => { if (++looks > 3) throw new Error('broken') } })()",
    ),
    ("function: never true", "<p>A</p>", "wait-function false"),
    (
        "url: of a later document",
        "<script>setTimeout(() => location.href = '/about', 200)</script>",
        "wait-url /about\nurl",
    ),
    (
        "url: within the document",
        "<script>setTimeout(() => history.pushState(null, '', '/pushed'), 200)</script>",
        "wait-url /pushed\nurl",
    ),
    (
        "url: already there",
        "<p>A</p>",
        "go /about\nwait-url /about\nurl",
    ),
    ("url: never", "<p>A</p>", "wait-url /absent"),
];

/// Playwright leaves the page an error that nobody handles when the function throws at its first look.
pub const DIFFERENT: &[(&str, &str, &str)] =
    &[("function: throws", "Script [unhandled]", "Script []")];
