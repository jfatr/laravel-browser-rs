//! Keys that stay down, drags and what a whole document says, in the form of `differences`.
use super::differences::Case;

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
];

pub const DIFFERENT: &[(&str, &str, &str)] = &[];
