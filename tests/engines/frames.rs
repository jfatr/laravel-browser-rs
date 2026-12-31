//! Steps inside of frames, in the form of `differences`. `@>` is Playwright's
//! `>> internal:control=enter-frame >>`,
//! `@FAR@` the server by the other name of this machine, which is another site.
use super::differences::Case;

/// A frame with something of each kind, which tells `#log` of its page what it hears. How often the
/// pointer comes over an element depends on when Chrome draws, so only the first time counts.
macro_rules! form {
    ($around:literal) => {
        concat!(
            $around,
            "<iframe id=f srcdoc=\"<style>body{margin:5px}</style><p id=p>In <i hidden>not</i> frame</p><p class=two>A</p><p class=two>B</p><input id=a value=old><input id=c type=checkbox><select id=s><option value=1>One</option><option value=2>Two</option></select><button id=b>Go</button><button id=off disabled>Off</button><a id=l href='#x' title=here>Link</a><script>const log = text => parent.document.getElementById('log').append(text + ' '); const over = new Set(); addEventListener('mouseover', ({ target: { id } }) => id === 'b' && !over.has(id) && over.add(id) && log('over:' + id)); for (const type of ['click', 'change', 'input', 'dblclick', 'contextmenu', 'keydown']) addEventListener(type, event => log(type + ':' + event.target.id))</script>\"></iframe>"
        )
    };
}

pub const CASES: &[Case] = &[
    // First, together: playwright-rs waits 30 seconds for these, whatever the test asks.
    ("frame: missing, a text", "", "see-in #f @> body|A"),
    ("frame: missing, read", "", "read-text #f @> #b"),
    (
        "frame: wait for what never comes",
        form!(""),
        "wait-for #f @> #absent|visible",
    ),
    (
        "frame: missing in a frame, read",
        form!(""),
        "read-text #f @> #h @> p",
    ),
    ("frame: click", form!(""), "click #f @> #b"),
    (
        "frame: press a button by its name",
        form!(""),
        "click #f @> internal:role=button[name=\"go\"i]",
    ),
    (
        "frame: other clicks",
        form!(""),
        "double #f @> #b\nright #f @> #b\nshift-click #f @> #b\nforce #f @> #off",
    ),
    ("frame: hover", form!(""), "hover #f @> #b"),
    (
        "frame: write",
        form!(""),
        "fill #f @> #a|new\nread-value #f @> #a\ntype #f @> #a|x\nkeys #f @> #a|Backspace\nread-value #f @> #a\nfill #f @> #a|\nread-value #f @> #a\ntype-slowly #f @> #a|ab\nread-value #f @> #a",
    ),
    (
        "frame: choose",
        form!(""),
        "check #f @> #c\nread-checked #f @> #c\nselect #f @> #s|Two\nread-value #f @> #s",
    ),
    (
        "frame: focus",
        form!(""),
        "focus #f @> #a\nread-focused #f @> #a\nread-focused #f @> #b\nscript document.activeElement.id",
    ),
    (
        "frame: read",
        form!(""),
        "read-text #f @> #p\nread-content #f @> #p\nread-html #f @> #p\nread-enabled #f @> #off\neditable #f @> #a\nread-texts #f @> .two\nall-contents #f @> .two\ncount-of #f @> p\nids #f @> button\nany-visible #f @> i\nany-visible #f @> p",
    ),
    (
        "frame: assertions that hold",
        form!(""),
        "see-in #f @> body|In frame\nvisible #f @> #b\nhidden #f @> i\nhidden #f @> #absent\nassert-count #f @> p|3\nassert-count #f @> #absent|0\nassert-value #f @> #a|old\nassert-unchecked #f @> #c\nassert-enabled #f @> #b\nassert-disabled #f @> #off",
    ),
    (
        "frame: a text that isn't there",
        form!(""),
        "see-in #f @> body|Elsewhere",
    ),
    (
        "frame: a text of the page",
        form!("<p>Outside</p>"),
        "see-in #f @> body|Outside",
    ),
    (
        "frame: an element of the page",
        form!("<button id=o>O</button>"),
        "click #f @> #o",
    ),
    ("frame: not visible", form!(""), "visible #f @> i"),
    ("frame: not hidden", form!(""), "hidden #f @> #b"),
    ("frame: a wrong count", form!(""), "assert-count #f @> p|4"),
    (
        "frame: a wrong value",
        form!(""),
        "assert-value #f @> #a|new",
    ),
    ("frame: not checked", form!(""), "assert-checked #f @> #c"),
    ("frame: two matches", form!(""), "click #f @> .two"),
    ("frame: a disabled button", form!(""), "click #f @> #off"),
    ("frame: a wrong selector", form!(""), "click #f @> p["),
    (
        "frame: a wrong selector of a frame",
        form!(""),
        "click p[ @> #b",
    ),
    (
        "frame: its text isn't of the page",
        form!(""),
        "dont-see frame",
    ),
    ("frame: missing, click", "", "click #f @> #b"),
    ("frame: missing, visible", "", "visible #f @> #b"),
    (
        "frame: missing, counts nothing",
        "",
        "count-of #f @> #b\nhidden #f @> #b\nassert-count #f @> #b|0\nany-visible #f @> #b\nwait-for #f @> #b|detached",
    ),
    ("frame: missing, a count", "", "assert-count #f @> #b|1"),
    ("frame: not a frame", "<p id=f>A</p>", "click #f @> #b"),
    (
        "frame: not a frame, counted",
        "<p id=f>A</p>",
        "count-of #f @> #b",
    ),
    (
        "frame: two frames",
        "<iframe srcdoc='<button id=b>B</button>'></iframe><iframe srcdoc='<button id=b>B</button>'></iframe>",
        "click iframe @> #b",
    ),
    (
        "frame: two frames, counted",
        "<iframe srcdoc='<b>B</b>'></iframe><iframe srcdoc='<b>B</b><b>C</b>'></iframe>",
        "count-of iframe @> b",
    ),
    (
        "frame: the second one",
        "<iframe srcdoc='<b>B</b>'></iframe><iframe srcdoc='<b>C</b>'></iframe>",
        "read-text iframe >> nth=1 @> b",
    ),
    (
        "frame: nothing before",
        form!(""),
        "click internal:control=enter-frame >> #b",
    ),
    (
        "frame: nothing inside",
        form!(""),
        "click #f >> internal:control=enter-frame",
    ),
    (
        "frame: inside of a filter",
        form!(""),
        "count-of p >> internal:has=\"#f >> internal:control=enter-frame >> #b\"",
    ),
    (
        "frame: hidden",
        form!("<style>#f{display:none}</style>"),
        "hidden #f @> #b\nread-content #f @> #p\nclick #f @> #b",
    ),
    (
        "frame: kept invisible",
        form!("<style>#f{visibility:hidden}</style>"),
        "any-visible #f @> #b\nhidden #f @> #b\nfill #f @> #a|x",
    ),
    (
        "frame: shown later",
        form!(
            "<style>#f{visibility:hidden}</style><script>setTimeout(() => f.style.visibility = 'visible', 300)</script>"
        ),
        "visible #f @> #b\nclick #f @> #b",
    ),
    (
        "frame: comes later",
        "<script>setTimeout(() => document.body.insertAdjacentHTML('beforeend', '<iframe id=f srcdoc=\"<p id=p>A</p>\"></iframe>'), 200)</script>",
        "see-in #f @> #p|A",
    ),
    (
        "frame: its element comes later",
        "<iframe id=f srcdoc=\"<script>setTimeout(() => document.body.innerHTML = '<p id=p>A</p>', 300)</script>\"></iframe>",
        "see-in #f @> #p|A",
    ),
    (
        "frame: replaced while a step waits",
        "<iframe id=f srcdoc='<p>Old</p>'></iframe><script>setTimeout(() => f.outerHTML = '<iframe id=f srcdoc=\"<p>New</p>\"></iframe>', 200)</script>",
        "see-in #f @> p|New",
    ),
    (
        "frame: goes elsewhere while a step waits",
        "<iframe id=f src=/about></iframe><script>setTimeout(() => f.src = '/form', 200)</script>",
        "fill #f @> #name|x\nread-value #f @> #name",
    ),
    (
        "frame: a link in it",
        "<iframe id=f src=/></iframe>",
        "click #f @> internal:text=\"About Us\"s\nsee-in #f @> h1|About Page\npath /html",
    ),
    (
        "frame: a link in it that leaves the page",
        "<iframe id=f srcdoc='<a href=/about target=_top>A</a>'></iframe>",
        "click #f @> a\npath /about",
    ),
    (
        "frame: a form in it",
        "<iframe id=f src=/form></iframe>",
        "fill #f @> #name|Ada\nclick #f @> internal:role=button\nsee-in #f @> #fields|name=Ada;",
    ),
    (
        "frame: an empty one",
        "<iframe id=f></iframe><script>f.contentDocument.body.innerHTML = '<button id=b onclick=\"parent.log.append(1)\">B</button>'</script>",
        "read-text #f @> #b\nclick #f @> #b\nscript 1",
    ),
    (
        "frame: nested",
        "<iframe id=f style='width:400px;height:200px;border:7px solid;padding:3px' srcdoc=\"<p>One</p><iframe id=g style='margin:9px' srcdoc='<p>Two</p><button id=b>B</button><script>b.onclick = event => top.document.getElementById(&quot;log&quot;).append(event.isTrusted)</script>'></iframe>\"></iframe>",
        "read-text #f @> p\nread-text #f @> #g @> p\nclick #f @> #g @> #b",
    ),
    (
        "frame: beyond the window",
        form!("<div style='height:3000px'></div>"),
        "click #f @> #b\nscript scrollY > 1000",
    ),
    (
        "frame: its element beyond its own window",
        "<div style='height:900px'></div><iframe id=f style='height:90px' srcdoc=\"<div style='height:2000px'></div><button id=b onclick=&quot;parent.document.getElementById('log').append('in')&quot;>B</button>\"></iframe>",
        "click #f @> #b",
    ),
    (
        "frame: larger than the window",
        "<iframe id=f style='height:3000px' srcdoc=\"<div style='height:2500px'></div><button id=b onclick=&quot;parent.document.getElementById('log').append('in')&quot;>B</button>\"></iframe>",
        "click #f @> #b",
    ),
    (
        "frame: covered",
        form!("<div id=cover style='position:fixed;inset:0'></div>"),
        "click #f @> #b",
    ),
    (
        "frame: covered for a while",
        form!(
            "<div id=cover style='position:fixed;inset:0'></div><script>setTimeout(() => cover.remove(), 300)</script>"
        ),
        "click #f @> #b",
    ),
    (
        "frame: takes no pointer",
        form!("<style>#f{pointer-events:none}</style>"),
        "click #f @> #b",
    ),
    (
        "frame: larger pixels",
        form!("<style>#f{transform:scale(1.7) translate(80px,60px)}</style>"),
        "click #f @> #b\nclick #f @> #l",
    ),
    (
        "frame: smaller pixels",
        form!("<style>#f{transform:scale(.5);border:20px solid;padding:10px}</style>"),
        "click #f @> #b\nclick #f @> #l",
    ),
    (
        "frame: box of an element",
        "<style>body{margin:0}</style><iframe id=f style='position:absolute;left:30px;top:200px;border:4px solid;padding:6px' srcdoc=\"<b id=a style='position:absolute;left:10px;top:20px;width:30px;height:40px'></b><b id=h hidden></b>\"></iframe>",
        "box #f @> #a\nbox #f @> #h",
    ),
    (
        "frame: wait for its elements",
        "<iframe id=f srcdoc=\"<p id=a hidden>A</p><script>setTimeout(() => a.hidden = false, 300)</script>\"></iframe>",
        "wait-for #f @> #a|attached\nwait-for #f @> #a|visible\nwait-for #f @> #absent|hidden",
    ),
    (
        "frame: drag in it",
        "<iframe id=f srcdoc=\"<div id=d draggable=true style='width:40px;height:40px;background:red'></div><div id=t style='width:80px;height:60px;background:blue'></div><script>const log = text => parent.document.getElementById('log').append(text + ' '); d.ondragstart = event => event.dataTransfer.setData('text/plain', 'x'); t.ondragover = event => event.preventDefault(); t.ondrop = event => { event.preventDefault(); log('drop:' + event.dataTransfer.getData('text/plain')) }</script>\"></iframe>",
        "drag #f @> #d|#f @> #t",
    ),
    (
        "frame: move in it",
        "<iframe id=f srcdoc=\"<div id=d style='width:40px;height:40px;background:red'></div><div id=t style='width:80px;height:60px;background:blue'></div><script>const log = text => parent.document.getElementById('log').append(text + ' '); d.onmousedown = () => log('down'); t.onmouseup = () => log('up')</script>\"></iframe>",
        "drag #f @> #d|#f @> #t",
    ),
    (
        "frame: upload in it",
        "<iframe id=f srcdoc=\"<input id=u type=file multiple><script>u.onchange = async () => parent.document.getElementById('log').append([...u.files].map(file => file.name), await u.files[0].text())</script>\"></iframe>",
        "attach #f @> #u|a.txt, b.csv\nscript new Promise(done => setTimeout(done, 50))",
    ),
    (
        "frame: keys that stay down",
        form!(""),
        "hold Shift\nkeys #f @> #a|b\nrelease Shift\nread-value #f @> #a",
    ),
    (
        "frame: a dialog in it",
        "<iframe id=f srcdoc=\"<button id=b onclick=&quot;parent.document.getElementById('log').append(confirm('Sure?'))&quot;>B</button>\"></iframe>",
        "answer accept|#f @> #b\nclick #f @> #b",
    ),
    (
        "frame: of another site",
        "<iframe id=f src=@FAR@/form></iframe>",
        "read-text #f @> h1\nfill #f @> #name|Ada\ntype #f @> #notes|ab c\ncheck #f @> #urgent\nselect #f @> #lang|English\nread-value #f @> #lang\nclick #f @> internal:role=button\nsee-in #f @> #fields|name=Ada;notes=ab c;lang=en;urgent=1",
    ),
    (
        "frame: of another site, wrong",
        "<iframe id=f src=@FAR@/form></iframe>",
        "see-in #f @> h1|Old report",
    ),
    (
        "frame: of another site, covered",
        "<div id=cover style='position:fixed;inset:0'></div><iframe id=f src=@FAR@/></iframe>",
        "click #f @> #submit-btn",
    ),
    (
        "frame: of another site, beyond the window",
        "<div style='height:3000px'></div><iframe id=f src=@FAR@/></iframe>",
        "click #f @> #submit-btn\nsee-in #f @> #result|Button Pressed\nscript scrollY > 1000",
    ),
    (
        "frame: of another site in one of this",
        "<iframe id=f srcdoc=\"<iframe id=g src=@FAR@/></iframe>\"></iframe>",
        "click #f @> #g @> #submit-btn\nread-text #f @> #g @> #result",
    ),
    (
        "frame: from a site to another",
        "<iframe id=f src=/></iframe><button id=b onclick=\"f.src = '@FAR@/form'\">B</button>",
        "click #f @> #submit-btn\nread-text #f @> #result\nclick #b\nfill #f @> #name|x\nread-value #f @> #name",
    ),
    (
        "frame: in a frameset",
        "",
        "script document.documentElement.innerHTML = '<frameset cols=\"*,*\"><frame name=l src=/about><frame name=r src=/></frameset>'; 1\nclick [name=r] @> #submit-btn\nread-text [name=r] @> #result",
    ),
    (
        "frame: hidden while a step waits",
        form!("<script>setTimeout(() => f.style.visibility = 'hidden', 430)</script>"),
        "hidden #f @> #b",
    ),
    (
        "frame: goes away while a step waits",
        form!("<script>setTimeout(() => f.remove(), 300)</script>"),
        "hidden #f @> #b\nassert-count #f @> p|0",
    ),
    (
        "frame: covered when the pointer comes",
        form!(
            "<div id=cover style='position:fixed;inset:0;display:none'></div><script>f.onmouseenter = () => cover.style.display = 'block'</script>"
        ),
        "click #f @> #b",
    ),
    (
        "frame: covered inside when the pointer comes",
        "<iframe id=f srcdoc=\"<button id=b>B</button><div id=cover style='position:fixed;inset:0;display:none' onclick=&quot;parent.document.getElementById('log').append('cover')&quot;></div><script>b.onmousemove = () => cover.style.display = 'block'</script>\"></iframe>",
        "click #f @> #b",
    ),
    (
        "frame: a click that takes it away",
        "<iframe id=f srcdoc=\"<button id=b onmousedown=&quot;parent.document.getElementById('log').append('down'); frameElement.remove()&quot;>B</button>\"></iframe>",
        "click #f @> #b\ncount-of iframe",
    ),
    (
        "frame: moves for a while",
        form!(
            "<style>#f{position:absolute;left:0}</style><script>let at = 0; const move = () => { f.style.left = (at += 4) + 'px'; if (at < 100) requestAnimationFrame(move) }; setTimeout(move)</script>"
        ),
        "click #f @> #b",
    ),
    (
        "frame: never still",
        form!(
            "<style>#f{position:absolute;left:0}</style><script>let at = 0; const move = () => { f.style.left = (at = (at + 4) % 400) + 'px'; requestAnimationFrame(move) }; setTimeout(move)</script>"
        ),
        "click #f @> #b",
    ),
];

pub const DIFFERENT: &[(&str, &str, &str)] = &[
    // Both fail, each with its own kind.
    ("frame: missing, a text", "Timeout []", "Assertion []"),
    // Playwright counts in the first one and says nothing, so a test may read another frame than it thinks.
    ("frame: two frames, counted", "1 []", "Strict []"),
    // Playwright waits until an element is still in its frame, and not until the frame is. Where the input lands
    // depends on both.
    ("frame: never still", "[over:b click:b]", "Timeout []"),
];
