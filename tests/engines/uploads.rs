//! Uploads and steps on the first element that matches, in the form of `differences`. `upload` in `mod.rs`
//! makes the files.
use super::differences::Case;

/// Steps, and then what the page sees of the files of `#f`.
macro_rules! seen {
    ($steps:literal) => {
        concat!(
            $steps,
            "\nscript Promise.all([...document.getElementById('f').files].map(async file => [file.name, file.type, file.size, (await file.text()).slice(0, 9)]))"
        )
    };
}

pub const CASES: &[Case] = &[
    // First, together: playwright-rs waits 30 seconds for these, whatever the test asks.
    (
        "upload: to nothing",
        "<input id=f type=file>",
        "attach #absent|a.txt",
    ),
    (
        "upload: to an input that goes away",
        "<input id=f type=file><script>f.onchange = () => { log(f.files.length); f.remove() }</script>",
        "attach #f|a.txt\nattach #f|a.txt",
    ),
    (
        "picture of what is hidden",
        "<p id=a hidden>A</p>",
        "picture-of #a",
    ),
    (
        "upload: one file",
        "<input id=f type=file>",
        seen!("attach #f|a.txt"),
    ),
    (
        "upload: several files",
        "<input id=f type=file multiple>",
        seen!("attach #f|a.txt, b.csv, empty.json"),
    ),
    (
        "upload: types and names",
        "<input id=f type=file multiple>",
        seen!(
            "attach #f|Dos ñ.PDF, page.xml, notes.yaml, run.log, photo.jpeg, sheet.xlsx, voice.m4a, odd.zzzz, none"
        ),
    ),
    (
        "upload: a large file",
        "<input id=f type=file>",
        "attach #f|large.bin\nscript document.getElementById('f').files[0].arrayBuffer().then(all => [all.byteLength, new Uint8Array(all).every(byte => byte === 7)])",
    ),
    (
        "upload: another file later",
        "<input id=f type=file>",
        seen!("attach #f|a.txt\nattach #f|b.csv"),
    ),
    (
        "upload: nothing clears",
        "<input id=f type=file onchange=\"log('change' + this.files.length)\">",
        seen!("attach #f|a.txt\nattach #f|\nattach #f|"),
    ),
    (
        "upload: events",
        "<div id=d><input id=f type=file></div><script>for (const type of ['input', 'change', 'cancel', 'click', 'focus', 'blur']) for (const at of [f, d, window]) at.addEventListener(type, event => log(type + event.isTrusted + event.composed + event.bubbles + event.constructor.name + f.files.length), at === window)</script>",
        "attach #f|a.txt\nattach #f|a.txt",
    ),
    (
        "upload: events in a shadow root",
        "<div id=host></div><script>const root = host.attachShadow({mode:'open'}); root.innerHTML = '<input id=in type=file>'; for (const type of ['input', 'change']) { root.addEventListener(type, event => log('root:' + type)); host.addEventListener(type, event => log('host:' + type)) }</script>",
        "attach #in|a.txt",
    ),
    (
        "upload: hidden inputs",
        "<input id=f type=file hidden><input id=g type=file style='display:none'><input id=h type=file style='opacity:0;width:0'>",
        seen!(
            "attach #f|a.txt\nattach #g|a.txt\nattach #h|a.txt\nscript [g.files.length, h.files.length]"
        ),
    ),
    (
        "upload: by a label and by its button",
        "<label id=l>Photo <input id=f type=file hidden></label><label id=m for=g>Other</label><input id=g type=file>",
        seen!(
            "attach #l|a.txt\nattach internal:label=\"Other\"s|b.csv\nattach #m|b.csv\nscript g.files[0].name"
        ),
    ),
    (
        "upload: by a role",
        "<label for=f>Photo</label><input id=f type=file>",
        seen!("attach internal:role=button[name=\"photo\"i]|a.txt"),
    ),
    (
        "upload: several to a single input",
        "<input id=f type=file onchange=\"log('change')\">",
        "attach #f|a.txt, b.csv",
    ),
    (
        "upload: a missing file",
        "<input id=f type=file onchange=\"log('change')\">",
        "attach #f|absent.txt",
    ),
    (
        "upload: a missing file among others",
        "<input id=f type=file multiple onchange=\"log('change')\">",
        "attach #f|a.txt, absent.txt",
    ),
    (
        "upload: a folder",
        "<input id=f type=file onchange=\"log('change')\">",
        "attach #f|folder",
    ),
    (
        "upload: an input for folders",
        "<input id=f type=file webkitdirectory>",
        "attach #f|a.txt",
    ),
    (
        "upload: a disabled input",
        "<input id=f type=file disabled onchange=\"log('change')\">",
        seen!("attach #f|a.txt"),
    ),
    (
        "upload: what isn't accepted",
        "<input id=f type=file accept=image/*>",
        seen!("attach #f|a.txt"),
    ),
    (
        "upload: to two",
        "<input type=file><input type=file>",
        "attach input|a.txt",
    ),
    (
        "upload: to what takes no files",
        "<button id=b>Choose</button>",
        "attach #b|a.txt",
    ),
    (
        "upload: to a text field",
        "<input id=f onchange=\"log('change')\">",
        "attach #f|a.txt",
    ),
    (
        "upload: to a late input",
        "<div id=root></div><script>setTimeout(() => root.innerHTML = '<input id=f type=file>', 200)</script>",
        seen!("attach #f|a.txt"),
    ),
    (
        "upload: read when it changes",
        "<input id=f type=file><script>f.onchange = async () => { log(await f.files[0].text()); f.value = '' }</script>",
        "attach #f|a.txt\nscript new Promise(done => setTimeout(done, 50))\nscript f.files.length",
    ),
    (
        "upload: sent with its form",
        "<form action=/upload method=post enctype=multipart/form-data><input id=f name=f type=file><button id=b>Send</button></form>",
        "attach #f|page.xml\nclick #b\nread-text #got",
    ),
    (
        "upload: sent by itself",
        "<form action=/upload method=post enctype=multipart/form-data><input id=f name=f type=file onchange=this.form.submit()></form>",
        "attach #f|b.csv\nread-text #got",
    ),
    // --- Steps on the first element that matches --------------------------------------------------
    (
        "scroll to an element",
        "<div style='height:3000px'></div><p id=a>A</p><div style='height:3000px'></div><p id=b>B</p>",
        "scroll #a\nscript Math.round(scrollY)\nscroll #a\nscript Math.round(scrollY)\nscroll p >> nth=-1\nscript Math.round(scrollY)\nscroll #a\nscript Math.round(scrollY)",
    ),
    (
        "scroll to one of two, to nothing",
        "<div style='height:3000px'></div><p>A</p><p>B</p>",
        "scroll #log ~ p\nscript scrollY > 0\nscroll #absent",
    ),
    (
        "box of an element",
        "<p id=a style='position:absolute;left:10.5px;top:20px;width:30.25px;height:40px;margin:0'>A</p><p id=b style='display:none'>B</p><p id=c style='visibility:hidden;width:9px'>C</p><b id=d style='position:absolute;top:100px;transform:rotate(90deg);width:20px;height:10px'></b>\
         <div style='width:60px;position:absolute;top:200px'>one <i id=e>two three four</i></div><p id=f style='position:absolute;top:300px;width:0;height:0;margin:0'></p>",
        "box #a\nbox #b\nbox #absent\nbox #c\nbox #d\nbox #e\nbox #f\nbox [style]",
    ),
    (
        "states that hold",
        "<button id=a>A</button><p id=b hidden>B</p><button id=c disabled>C</button><input id=d>",
        "state #a|visible\nstate #b|hidden\nstate #a|stable\nstate #a|enabled\nstate #c|disabled\nstate #d|editable",
    ),
    (
        "state: not visible",
        "<p id=a hidden>A</p>",
        "state #a|visible",
    ),
    ("state: not hidden", "<p id=a>A</p>", "state #a|hidden"),
    (
        "state: not enabled",
        "<button id=a disabled>A</button>",
        "state #a|enabled",
    ),
    (
        "state: not disabled",
        "<button id=a>A</button>",
        "state #a|disabled",
    ),
    (
        "state: read-only",
        "<input id=a readonly>",
        "state #a|editable",
    ),
    (
        "state: nothing to edit",
        "<p id=a>A</p>",
        "state #a|editable",
    ),
    ("state: of nothing", "<p>A</p>", "state #a|hidden"),
    (
        "state: later",
        "<button id=a disabled>A</button><script>setTimeout(() => a.disabled = false, 200); setTimeout(() => a.remove(), 400)</script>",
        "state #a|enabled\nstate #a|hidden",
    ),
    (
        "state: still later",
        "<p id=a style='position:absolute;left:0'>A</p><script>let x = 0; const move = () => { a.style.left = (x += 3) + 'px'; if (x < 90) requestAnimationFrame(move) }; move()</script>",
        "state #a|stable\nscript a.style.left",
    ),
    (
        "state: never still",
        "<p id=a style='position:absolute;left:0'>A</p><script>let x = 0; const move = () => { a.style.left = (x += 3) + 'px'; requestAnimationFrame(move) }; move()</script>",
        "state #a|stable",
    ),
    (
        "state: goes away",
        "<button id=a disabled>A</button><script>setTimeout(() => a.remove(), 200)</script>",
        "state #a|enabled",
    ),
    (
        "script of the context",
        "<p id=p>A</p><script>log(window.early ?? 'none')</script>",
        "init window.early = 'yes'\nscript window.early ?? 'none'\nreload\nscript window.early",
    ),
    (
        "picture of an element",
        "<style>p{margin:0;font:20px monospace}</style><div style='height:40.4px'></div><p id=a style='background:gold;width:200.6px'>Hello</p><p id=b style='margin-top:2000px;background:linear-gradient(red,blue);height:90px'></p>",
        "picture-of #a\npicture-of #b\nscript Math.round(scrollY)",
    ),
    (
        "picture of a field with a caret",
        "<input id=a value=Text>",
        "focus #a\npicture-of #a",
    ),
    (
        "picture of what is larger than the window",
        "<div id=a style='height:1500px;width:1400px;background:linear-gradient(red,blue)'></div>",
        "picture-of #a",
    ),
    ("picture of two", "<b>A</b><b>B</b>", "picture-of b"),
];

pub const DIFFERENT: &[(&str, &str, &str)] = &[
    // Playwright does nothing and says nothing, so the test goes on without its file.
    ("upload: to a text field", "[]", "Element []"),
];
