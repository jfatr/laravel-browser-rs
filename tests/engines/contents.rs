//! Documents and styles that a step writes, in the form of `differences`. The page before them is of `/html`,
//! and a new document has no `#log` but its own. The name
//! `log` stays the function of the first document, because the window does.
use super::differences::Case;

pub const CASES: &[Case] = &[
    (
        "content: another document",
        "<p id=old>Old</p>",
        "set-content <title>New</title><p id=log>new</p>\npage-title\ncount-of #old\nurl",
    ),
    (
        "content: its scripts",
        "<script>window.kept = 1</script>",
        "set-content <p id=log><b id=put></b></p><script>put.textContent = [window.kept, document.readyState, location.pathname]; addEventListener('load', () => put.append(' loaded'))</script>\nscript document.readyState",
    ),
    (
        "content: waits for what it loads",
        "",
        "set-content <p id=log><b id=put></b></p><img src='/slow?ms=300' onerror='put.append(1)' onload='put.append(2)'>",
    ),
    (
        "content: that never loads",
        "",
        "set-content <p id=log><b id=put></b></p><img src='/slow?ms=3000'>",
    ),
    (
        "content: twice",
        "",
        "set-content <p id=log>one</p><img src='/slow?ms=100'>\nset-content <p id=log>two</p>\nsee two\ndont-see one",
    ),
    (
        "content: a script that throws",
        "",
        "set-content <p id=log>a</p><script>throw new Error('no')</script>\nscript new Promise(done => setTimeout(done, 100))\nerrors",
    ),
    (
        "content: then another page",
        "",
        "set-content <a id=b href=/about>Go</a>\nclick #b\npath /about\nback\nurl",
    ),
    (
        "content: goes elsewhere by itself",
        "",
        "set-content <script>location.href = '/about'</script>\npath /about",
    ),
    (
        "content: steps in it",
        "",
        "set-content <p id=log><b id=put></b></p><input id=a><button id=b onclick='put.append(a.value)'>B</button>\nfill #a|x\nclick #b\nread-value #a",
    ),
    (
        "content: a click that would land elsewhere",
        "",
        "set-content <p id=log><b id=put></b></p><button id=b onclick='put.append(1)'>B</button><div id=cover style='position:fixed;inset:0;display:none' onclick='put.append(2)'></div><script>b.onmousemove = () => cover.style.display = 'block'</script>\nclick #b",
    ),
    (
        "content: in the first document",
        "",
        "go about:blank\nset-content <p id=log>first</p>\nurl\nsee first",
    ),
    ("content: nothing", "<p>A</p>", "set-content \ncount-of p"),
    (
        "content: a dialog",
        "",
        "set-content <p id=log><b id=put></b></p><script>put.append(confirm('Sure?'))</script>",
    ),
    (
        "style: its rules",
        "<p id=a>A</p>",
        "style content|#a { display: none }\nhidden #a\nscript document.head.lastElementChild.localName",
    ),
    (
        "style: a URL",
        "<p id=a>A</p>",
        "style url|/hides.css\nhidden #a\nscript document.head.lastElementChild.localName",
    ),
    (
        "style: a slow URL",
        "<p id=a>A</p>",
        "style url|/hides.css?ms=300\nscript getComputedStyle(a).display",
    ),
    (
        "style: a URL that isn't there",
        "<p>A</p>",
        "style url|/absent.css",
    ),
    (
        "style: a URL that isn't a style",
        "<p>A</p>",
        "style url|/about",
    ),
    (
        "style: a file",
        "<p id=a>A</p>",
        "style path|hides.css\nhidden #a",
    ),
    (
        "style: a file that isn't there",
        "<p>A</p>",
        "style path|absent.css",
    ),
    ("style: nothing", "<p>A</p>", "style content|"),
    (
        "style: wrong rules",
        "<p id=a>A</p>",
        "style content|#a { color: }}} b\nvisible #a",
    ),
    (
        "style: goes with its document",
        "<p id=a>A</p>",
        "style content|#a { display: none }\nreload\nvisible #a",
    ),
    (
        "style: refused by the page",
        "",
        "go /no-style\nstyle content|p { display: none }",
    ),
    (
        "style: a URL refused by the page",
        "",
        "go /no-style\nstyle url|/hides.css",
    ),
];

pub const DIFFERENT: &[(&str, &str, &str)] = &[];
