//! What the direct engine does itself on Blood Browser: cases for `tests/blood.rs`, next to Chrome. A name, the
//! page and the steps, as in `differences.rs`.
use super::differences::Case;

/// The ones that end as on Chrome.
pub const CASES: &[Case] = &[
    // --- `clip-path` ---
    (
        "clip: within an inset",
        "<button id=b style='clip-path:inset(1px 10% 2px calc(5% + 1px))'>Some text</button>",
        "click #b",
    ),
    (
        "clip: outside of an inset",
        "<button id=b style='clip-path:inset(0 0 0 80%)'>Some text</button>",
        "click #b",
    ),
    (
        "clip: within a round inset",
        "<button id=b style='clip-path:inset(0 round 4px)'>Some text</button>",
        "click #b",
    ),
    (
        "clip: within a circle",
        "<button id=b style='width:80px;height:80px;clip-path:circle(50%)'>A</button>",
        "click #b",
    ),
    (
        "clip: outside of a circle",
        "<button id=b style='width:80px;height:80px;clip-path:circle(10px at 10px 10px)'>A</button>",
        "click #b",
    ),
    (
        "clip: within an ellipse",
        "<button id=b style='width:80px;height:40px;clip-path:ellipse(40px 50% at 50% 50%)'>A</button>",
        "click #b",
    ),
    (
        "clip: within a polygon",
        "<button id=b style='width:80px;height:80px;clip-path:polygon(50% 0, 100% 100%, 0 100%)'>A</button>",
        "click #b",
    ),
    (
        "clip: outside of a polygon",
        "<button id=b style='width:80px;height:80px;clip-path:polygon(0 0, 100% 0, 0 30%)'>A</button>",
        "click #b",
    ),
    (
        "clip: in the hole of a polygon",
        "<button id=b style='width:80px;height:80px;clip-path:polygon(evenodd, 0 0, 80px 0, 80px 80px, 0 80px, 0 0, 20px 20px, 60px 20px, 60px 60px, 20px 60px, 20px 20px)'>A</button>",
        "click #b",
    ),
    (
        "clip: by what is around it",
        "<div style='clip-path:inset(0 0 100% 0)'><p><button id=b>A</button></p></div>",
        "click #b",
    ),
    (
        "clip: moved by a transform",
        "<div style='transform:translate(30px, 20px);clip-path:inset(0 0 0 0)'><button id=b>A</button></div>",
        "click #b",
    ),
    (
        "clip: a dialog on top isn't cut",
        "<div style='clip-path:inset(100%)'><dialog id=d><button id=b>A</button></dialog></div><script>d.showModal()</script>",
        "click #b",
    ),
    (
        "clip: opens while the click waits",
        "<button id=b style='clip-path:inset(0 0 100% 0)'>A</button><script>setTimeout(() => b.style.clipPath = 'inset(0)', 300)</script>",
        "click #b",
    ),
    (
        "clip: hover",
        "<button id=b style='clip-path:inset(50%)'>A</button>",
        "hover #b",
    ),
    (
        "clip: a checkbox for readers of the screen",
        "<input type=checkbox id=b style='position:absolute;width:1px;height:1px;margin:-1px;overflow:hidden;clip-path:inset(50%)'>",
        "check #b",
    ),
    (
        "clip: within a shadow root",
        "<div id=h style='clip-path:inset(100%)'></div><script>h.attachShadow({ mode: 'open' }).innerHTML = '<button id=b>A</button>'</script>",
        "click #b",
    ),
    (
        "clip: the old property",
        "<button id=b style='position:absolute;clip:rect(0, 0, 0, 0)'>A</button>",
        "click #b",
    ),
    // --- Enter ---
    (
        "enter: one text field and a checkbox",
        "<form action=/about><input id=f><input type=checkbox></form>",
        "keys #f|Enter\npath /about",
    ),
    (
        "enter: three fields and a plain button",
        "<form action=/about><input id=f><input type=email><input type=password><button type=button>A</button></form>",
        "keys #f|Enter\npath /about",
    ),
    (
        "enter: from a checkbox",
        "<form action=/about><input><input type=checkbox id=f></form>",
        "keys #f|Enter\npath /about",
    ),
    (
        "enter: the button is outside of the form",
        "<form id=x action=/about><input id=f><input></form><button form=x>Go</button>",
        "keys #f|Enter\npath /about",
    ),
    (
        "enter: a script sends the form",
        "<form action=/about><input id=f><input></form><script>f.addEventListener('keydown', event => event.key === 'Enter' && f.form.requestSubmit())</script>",
        "keys #f|Enter\npath /about",
    ),
    (
        "enter: a script hears no submission",
        "<form id=x><input id=f><input></form><script>x.addEventListener('submit', event => { event.preventDefault(); log('sent') }); f.addEventListener('change', () => log('changed'))</script>",
        "type #f|a\nkeys #f|Enter\nsee sent",
    ),
    (
        "enter: typed",
        "<form action=/about><input id=f><input></form>",
        "type #f|a@NL@\npath /about",
    ),
    (
        "enter: within a shadow root",
        "<div id=h></div><script>h.attachShadow({ mode: 'open' }).innerHTML = '<form action=/about><input id=f><input></form>'</script>",
        "keys #f|Enter\npath /about",
    ),
    // --- Fields ---
    (
        "maxlength: a text area",
        "<textarea id=f maxlength=4></textarea>",
        "fill #f|abcdef\nread-value #f",
    ),
    (
        "maxlength: a value that fits",
        "<input id=f maxlength=4 value=wxyz>",
        "fill #f|abcd\nread-value #f",
    ),
    (
        "digits in a number field",
        "<input id=f type=number>",
        "type #f|125\nread-value #f\nfill #f|-1.5\nread-value #f",
    ),
    // --- Documents that a step writes, and frames ---
    (
        "written: enter",
        "",
        "set-content <form action=/about><input id=f><input></form>\nkeys #f|Enter\npath /about",
    ),
    (
        "written: clip",
        "",
        "set-content <button id=b style='clip-path:inset(50%)'>A</button>\nclick #b",
    ),
    (
        "frame: enter",
        "<iframe srcdoc=\"<form action=/about><input id=f><input></form>\"></iframe>",
        "keys iframe >> internal:control=enter-frame >> #f|Enter\nhidden iframe >> internal:control=enter-frame >> h1\nvisible iframe >> internal:control=enter-frame >> #f",
    ),
    (
        "frame: clip inside of it",
        "<iframe srcdoc=\"<button id=b style='clip-path:inset(50%)'>A</button>\"></iframe>",
        "click iframe >> internal:control=enter-frame >> #b",
    ),
    (
        "frame: clip around it",
        "<div style='clip-path:inset(100%)'><iframe srcdoc='<button id=b>A</button>'></iframe></div>",
        "click iframe >> internal:control=enter-frame >> #b",
    ),
    // --- A page that doesn't load ---
    (
        "gone: the text of the page before",
        "<p>Before</p><a id=b href='http://127.0.0.1:9/'>Go</a>",
        "click #b\nsee Before",
    ),
    (
        "gone: a link that downloads nothing",
        "<p>Before</p><a id=b href=/nothing>Go</a>",
        "click #b\nsee Before",
    ),
];

/// The ones that Chrome takes, and where the engine has to say that it can't tell.
pub const REFUSED: &[Case] = &[
    (
        "a clip-path of another element",
        "<svg width=0 height=0><clipPath id=x><rect width=500 height=500 /></clipPath></svg><button id=b style='clip-path:url(#x)'>A</button>",
        "click #b",
    ),
    (
        "a clip-path that is turned",
        "<div style='transform:rotate(3deg);clip-path:inset(0)'><button id=b>A</button></div>",
        "click #b",
    ),
    (
        "a clip-path with a path",
        "<button id=b style='clip-path:path(\"M0 0H500V500H0Z\")'>A</button>",
        "click #b",
    ),
    (
        "a decimal in a number field",
        "<input id=f type=number>",
        "type #f|1.5",
    ),
    (
        "letters beyond ASCII past the maximum length",
        "<input id=f maxlength=2>",
        "fill #f|añoé",
    ),
    (
        "all of a field with Meta",
        "<input id=f value=abc>",
        "keys #f|Meta+a",
    ),
];

/// The ones that Chrome stops only because it takes longer to say that the network is quiet than the case waits.
/// Blood Browser says it half a second after the last request, as Playwright counts it.
pub const FASTER: &[&str] = &["wait until the network is quiet"];
