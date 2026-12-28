//! Operations that no scenario and no other case uses: how they end well, and how they fail.
use super::differences::Case;

const SEVERAL: &str = "<select id=s multiple onchange='log([...selectedOptions].map(option => option.value))'><option value=1 selected>One<option value=2>Two<option value=3>Three</select>";

pub const CASES: &[Case] = &[
    ("select several", SEVERAL, "select-several #s|Three, 2"),
    ("select none of several", SEVERAL, "select-several #s|"),
    ("select one of several", SEVERAL, "select-several #s|2"),
    (
        "select several, one of which isn't there",
        SEVERAL,
        "select-several #s|Three, Four",
    ),
    (
        "select several where one fits",
        "<select id=s onchange='log(this.value)'><option>A<option>B</select>",
        "select-several #s|B, A",
    ),
    (
        "type slowly",
        "<input id=f value=b onkeydown='log(event.key)'>",
        "type-slowly #f|Añ\nread-value #f",
    ),
    (
        "type slowly where nothing is",
        "<p>A</p>",
        "type-slowly #f|A",
    ),
    (
        "resize the window",
        "<script>onresize = () => log(innerWidth)</script>",
        "resize 400x300\nscript new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done(1))))\nscript [innerWidth, innerHeight, devicePixelRatio, matchMedia('(max-width: 400px)').matches]",
    ),
    (
        "wait until the network is quiet",
        "",
        "go-idle /html?body=%3Cp%20id=log%3E%3C/p%3E%3Cscript%3Efetch('/slow?ms=300').then(()=%3Elog.textContent='done')%3C/script%3E",
    ),
    (
        "count that comes true",
        "<ul></ul><script>setTimeout(() => document.querySelector('ul').innerHTML = '<li>A<li>B', 100)</script>",
        "assert-count li|2",
    ),
    ("count that stays false", "<li>A", "assert-count li|2"),
    (
        "checked later",
        "<input id=c type=checkbox><script>setTimeout(() => c.checked = true, 100)</script>",
        "assert-checked #c",
    ),
    (
        "never checked",
        "<input id=c type=checkbox>",
        "assert-checked #c",
    ),
    (
        "never unchecked",
        "<input id=c type=checkbox checked>",
        "assert-unchecked #c",
    ),
    (
        "not checked",
        "<input id=c type=checkbox>",
        "assert-unchecked #c",
    ),
    (
        "checked is no question for a text",
        "<input id=c>",
        "assert-checked #c",
    ),
    (
        "enabled later",
        "<button id=b disabled>A</button><script>setTimeout(() => b.disabled = false, 100)</script>",
        "assert-enabled #b\nread-enabled #b",
    ),
    (
        "never enabled",
        "<button id=b disabled>A</button>",
        "read-enabled #b\nassert-enabled #b",
    ),
    (
        "never disabled",
        "<button id=b>A</button>",
        "assert-disabled #b",
    ),
    (
        "disabled by its group",
        "<fieldset disabled><input id=f></fieldset>",
        "assert-disabled #f\nread-enabled #f",
    ),
    (
        "value that comes true",
        "<input id=f><script>setTimeout(() => f.value = 'A', 100)</script>",
        "assert-value #f|A",
    ),
    (
        "value that stays false",
        "<input id=f value=B>",
        "assert-value #f|A",
    ),
    (
        "focus",
        "<input id=a><input id=b>",
        "focus #b\nread-focused #a\nread-focused #b",
    ),
    (
        "texts of several",
        "<p>A <b>b</b></p><p hidden>C</p><p></p>",
        "read-texts p\nread-texts li",
    ),
];

/// Cases that end otherwise on each engine: the name, Playwright's end and ours.
pub const DIFFERENT: &[(&str, &str, &str)] = &[];
