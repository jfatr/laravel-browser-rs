//! More cases for `another_browser`, about what a browser other than Chrome may get wrong without
//! saying so: what is shown, covered, focused, sent, thrown and kept. Chrome's own answer is the
//! expected one, so nothing is written here twice.
use std::time::Duration;

use super::differences::{Case, LIMITS, follow};
use super::{Engine, Limits, Server, Step, Tab};

pub const CASES: &[Case] = &[
    // --- What is shown ---
    (
        "clipped to nothing",
        "<button id=b style='clip-path:inset(50%)'>A</button>",
        "click #b",
    ),
    (
        "clipped by its parent",
        "<div style='width:20px;height:20px;overflow:hidden'><button id=b style='margin-left:200px'>A</button></div>",
        "click #b",
    ),
    (
        "parent without height",
        "<div style='height:0;overflow:hidden'><button id=b>A</button></div>",
        "click #b",
    ),
    (
        "scaled to nothing",
        "<button id=b style='transform:scale(0)'>A</button>",
        "hidden #b\nclick #b",
    ),
    (
        "moved out by a transform",
        "<button id=b style='transform:translateX(-3000px)'>A</button>",
        "click #b",
    ),
    (
        "skipped by content-visibility",
        "<div style='content-visibility:hidden'><button id=b>A</button></div>",
        "hidden #b\nclick #b",
    ),
    (
        "hidden by a layer",
        "<style>@layer a, b; @layer b { #b { display: none } } @layer a { #b { display: block } }</style><button id=b>A</button>",
        "hidden #b\nclick #b",
    ),
    (
        "hidden by :has",
        "<style>p:has(+ #b) ~ #b { display: none }</style><p>x</p><button id=b>A</button>",
        "hidden #b",
    ),
    (
        "hidden by :is and :not",
        "<style>:is(button):not(.on) { display: none }</style><button id=b>A</button>",
        "hidden #b",
    ),
    (
        "hidden by nesting",
        "<style>div { & > #b { display: none } }</style><div><button id=b>A</button></div>",
        "hidden #b",
    ),
    (
        "hidden by a media query",
        "<style>@media (min-width: 1280px) { #b { display: none } }</style><button id=b>A</button>",
        "hidden #b",
    ),
    (
        "hidden by a container query",
        "<style>#c { container-type: inline-size; width: 300px } @container (max-width: 400px) { #b { display: none } }</style><div id=c><button id=b>A</button></div>",
        "hidden #b",
    ),
    (
        "hidden by @supports",
        "<style>@supports (display: grid) { #b { display: none } }</style><button id=b>A</button>",
        "hidden #b",
    ),
    (
        "hidden by a variable",
        "<style>:root { --shown: none } #b { display: var(--shown) }</style><button id=b>A</button>",
        "hidden #b",
    ),
    (
        "hidden by calc",
        "<style>#b { width: calc(100% - 100vw + 40px); max-width: 0; padding: 0; border: 0; overflow: hidden }</style><button id=b>A</button>",
        "hidden #b",
    ),
    (
        "shown again inside a hidden parent",
        "<div style='visibility:hidden'><button id=b style='visibility:visible'>A</button></div>",
        "visible #b\nclick #b",
    ),
    (
        "hidden after an animation",
        "<style>@keyframes away { to { visibility: hidden } } #b { animation: away .1s forwards }</style><button id=b>A</button>",
        "hidden #b",
    ),
    (
        "hidden after a transition",
        "<style>#b { transition: opacity .1s, visibility .1s } .off { opacity: 0; visibility: hidden }</style><button id=b>A</button><script>setTimeout(() => b.className = 'off', 50)</script>",
        "hidden #b",
    ),
    (
        "text hidden by a class",
        "<style>.off { display: none }</style><p class=off>Secret</p>",
        "see Secret",
    ),
    (
        "text of a closed dialog",
        "<dialog>Secret</dialog>",
        "see Secret",
    ),
    (
        "text of a template",
        "<template>Secret</template>",
        "see Secret",
    ),
    (
        "text of closed details",
        "<details><summary>More</summary><p>Secret</p></details>",
        "see Secret",
    ),
    (
        "text of a hidden popover",
        "<div popover>Secret</div>",
        "see Secret",
    ),
    (
        "text of a pseudo-element",
        "<style>p::after { content: 'Secret' }</style><p>A</p>",
        "see Secret",
    ),
    (
        "text of line breaks",
        "<p id=t>One<br>two</p><table><tr><td>a<td>b</table>",
        "read-text #t\nread-text table",
    ),
    (
        "hidden until found",
        "<div hidden=until-found><button id=b>A</button></div>",
        "hidden #b",
    ),
    // --- What is covered ---
    (
        "covered by a grid neighbour",
        "<div style='display:grid'><button id=b style='grid-area:1/1'>A</button><div id=cover style='grid-area:1/1'></div></div>",
        "click #b",
    ),
    (
        "covered by z-index",
        "<div style='position:relative'><button id=b style='position:absolute;z-index:1'>A</button><div id=cover style='position:absolute;z-index:2;width:200px;height:200px'></div></div>",
        "click #b",
    ),
    (
        "above by z-index",
        "<div style='position:relative'><button id=b style='position:absolute;z-index:3'>A</button><div id=cover style='position:absolute;z-index:2;width:200px;height:200px'></div></div>",
        "click #b",
    ),
    (
        "covered in another stacking context",
        "<div style='position:relative;z-index:0'><button id=b style='position:relative;z-index:99'>A</button></div><div id=cover style='position:fixed;inset:0;z-index:1'></div>",
        "click #b",
    ),
    (
        "covered by a negative margin",
        "<button id=b>A</button><div id=cover style='position:relative;margin-top:-60px;height:100px'></div>",
        "click #b",
    ),
    (
        "covered by a transformed box",
        "<button id=b>A</button><div id=cover style='position:absolute;top:0;left:-600px;width:600px;height:400px;transform:translateX(100%)'></div>",
        "click #b",
    ),
    (
        "covered by a sticky header",
        "<header id=cover style='position:sticky;top:0;height:710px;background:red'></header><button id=b>A</button><div style='height:3000px'></div>",
        "click #b",
    ),
    (
        "cover that lets the pointer through",
        "<button id=b>A</button><div id=cover style='position:fixed;inset:0;pointer-events:none'></div>",
        "click #b",
    ),
    (
        "child that takes pointer events back",
        "<div style='pointer-events:none'><button id=b style='pointer-events:auto'>A</button></div>",
        "click #b",
    ),
    (
        "behind a modal dialog",
        "<button id=b>A</button><dialog id=d><button id=in>In</button></dialog><script>d.showModal()</script>",
        "click #in\nclick #b",
    ),
    (
        "covered by a pseudo-element",
        "<style>#w { position: relative } #w::after { content: ''; position: absolute; inset: 0 }</style><div id=w><button id=b>A</button></div>",
        "click #b",
    ),
    (
        "round corner",
        "<div style='position:relative'><button id=b style='width:60px;height:60px'>A</button><div id=cover style='position:absolute;left:-60px;top:-60px;width:120px;height:120px;border-radius:50%;background:red'></div></div>",
        "click #b",
    ),
    // --- Events and focus ---
    (
        "events of a click",
        "<button id=b>A</button><script>for (const type of ['pointerover','mouseenter','pointermove','pointerdown','mousedown','focus','pointerup','mouseup','click']) b.addEventListener(type, event => log(type + event.isTrusted + (event.detail ?? '')))</script>",
        "click #b",
    ),
    (
        "click on a label",
        "<label id=l for=f>Name</label><input id=f onfocus='log(\"focus\")'>",
        "click #l\nscript document.activeElement.id",
    ),
    (
        "click takes the focus away",
        "<input id=f onblur='log(\"blur\")' onchange='log(\"change\")'><button id=b>A</button>",
        "type #f|x\nclick #b\nscript document.activeElement.id",
    ),
    (
        "mousedown that keeps the focus",
        "<input id=f><button id=b onmousedown='event.preventDefault()'>A</button>",
        "click #f\nclick #b\nscript document.activeElement.id",
    ),
    (
        "tab skips what can't take the focus",
        "<input id=f><input disabled><input hidden><input tabindex=-1><a>x</a><div inert><input></div><a id=g href=#>y</a>",
        "keys #f|Tab\nscript document.activeElement.id",
    ),
    (
        "tab follows tabindex",
        "<input id=f tabindex=1><input id=g><input id=h tabindex=2>",
        "keys #f|Tab\nscript document.activeElement.id",
    ),
    (
        "tab stays in a modal dialog",
        "<input id=out><dialog id=d><input id=f><input id=g></dialog><script>d.showModal()</script>",
        "keys #g|Tab\nscript document.activeElement.id",
    ),
    (
        "escape closes a dialog",
        "<dialog id=d onclose='log(\"close\")'><input id=f></dialog><script>d.showModal()</script>",
        "keys #f|Escape\nhidden #d",
    ),
    (
        "focus on a disabled field",
        "<input id=f disabled><script>f.focus(); log(document.activeElement.localName)</script>",
        "see body",
    ),
    (
        "autofocus",
        "<input><input id=f autofocus>",
        "script document.activeElement.id",
    ),
    (
        "space presses a button",
        "<button id=b>A</button>",
        "keys #b|Space",
    ),
    (
        "space on a checkbox",
        "<input id=c type=checkbox>",
        "keys #c|Space\nread-checked #c",
    ),
    (
        "arrows in a radio group",
        "<input id=r name=r type=radio checked><input id=s name=r type=radio>",
        "keys #r|ArrowRight\nread-checked #s",
    ),
    (
        "arrows in a select",
        "<select id=s onchange='log(this.value)'><option>A<option>B</select>",
        "keys #s|ArrowDown\nread-value #s",
    ),
    (
        "letters in a number field",
        "<input id=f type=number>",
        "type #f|1a2\nread-value #f",
    ),
    (
        "focus-visible style",
        "<style>#n { display: none } #f:focus ~ #n { display: block }</style><input id=f><p id=n>Focused</p>",
        "hidden #n\nclick #f\nvisible #n",
    ),
    (
        "hover style",
        "<style>#n { display: none } #w:hover #n { display: block }</style><div id=w><button id=b>A</button><p id=n>Hovered</p></div>",
        "hidden #n\nclick #b\nvisible #n",
    ),
    // --- Forms ---
    (
        "required field stops a form",
        "<form action=/about><input required><button id=b>Go</button></form>",
        "click #b\npath /about",
    ),
    (
        "wrong email stops a form",
        "<form action=/about><input id=f type=email><button id=b>Go</button></form>",
        "fill #f|nobody\nclick #b\npath /about",
    ),
    (
        "pattern stops a form",
        "<form action=/about><input id=f pattern='[0-9]+'><button id=b>Go</button></form>",
        "fill #f|abc\nclick #b\npath /about",
    ),
    (
        "minimum length stops a form",
        "<form action=/about><input id=f minlength=5><button id=b>Go</button></form>",
        "type #f|abc\nclick #b\npath /about",
    ),
    (
        "range stops a form",
        "<form action=/about><input id=f type=number min=5><button id=b>Go</button></form>",
        "fill #f|1\nclick #b\npath /about",
    ),
    (
        "custom validity stops a form",
        "<form action=/about><input id=f><button id=b>Go</button></form><script>f.setCustomValidity('no')</script>",
        "click #b\npath /about",
    ),
    (
        "novalidate",
        "<form action=/about novalidate><input required><button id=b>Go</button></form>",
        "click #b\npath /about",
    ),
    (
        "prevented submission",
        "<form action=/about onsubmit='event.preventDefault(); log(\"submit\")'><button id=b>Go</button></form>",
        "click #b\npath /about",
    ),
    (
        "button that doesn't submit",
        "<form action=/about><button id=b type=button>Go</button></form>",
        "click #b\npath /about",
    ),
    (
        "disabled submit button and enter",
        "<form action=/about><input id=f><button disabled>Go</button></form>",
        "keys #f|Enter\npath /about",
    ),
    (
        "enter with two fields and no button",
        "<form action=/about><input id=f><input></form>",
        "keys #f|Enter\npath /about",
    ),
    (
        "button outside of its form",
        "<form id=x action=/about><input name=a value=1></form><button id=b form=x name=c value=2>Go</button>",
        "click #b\nurl",
    ),
    (
        "address of the button",
        "<form action=/late><button id=b formaction=/about name=c value=2>Go</button></form>",
        "click #b\nurl",
    ),
    (
        "what a form sends",
        "<form action=/about><input name=a value='1 &amp; é'><input name=b value=2 disabled><input name=c type=checkbox checked><input name=d type=checkbox><textarea name=e>x\ny</textarea><select name=f multiple><option selected>1<option selected>2</select><button id=b>Go</button></form>",
        "click #b\nurl",
    ),
    (
        "reset",
        "<form><input id=f value=old><button id=b type=reset>Reset</button></form>",
        "fill #f|new\nclick #b\nread-value #f",
    ),
    (
        "submit from a script",
        "<form id=x action=/about><input required></form><button id=b type=button onclick='x.submit()'>Go</button>",
        "click #b\npath /about",
    ),
    (
        "requestSubmit",
        "<form id=x action=/about><input required></form><button id=b type=button onclick='x.requestSubmit()'>Go</button>",
        "click #b\npath /about",
    ),
    // --- Navigation ---
    (
        "going back",
        "<a id=b href=/about>Go</a>",
        "click #b\nsee About Page\nscript setTimeout(() => history.back(), 0) && 1\npath /html",
    ),
    (
        "meta refresh",
        "<meta http-equiv=refresh content='0;url=/about'>",
        "path /about",
    ),
    (
        "location.replace",
        "<script>setTimeout(() => location.replace('/about'), 50)</script>",
        "path /about",
    ),
    (
        "refused scheme",
        "<a id=b href='javascript:void 0'>Go</a>",
        "click #b\npath /about",
    ),
    (
        "base address",
        "<base href=/late><a id=b href=about>Go</a>",
        "click #b\npath /about",
    ),
    (
        "prevented link",
        "<a id=b href=/about onclick='event.preventDefault()'>Go</a>",
        "click #b\npath /about",
    ),
    (
        "server that isn't there",
        "<a id=b href='http://127.0.0.1:9/'>Go</a>",
        "click #b\npath /about",
    ),
    (
        "popstate",
        "<button id=b onclick=\"history.pushState(1, '', '?a'); history.back()\">Go</button><script>onpopstate = event => log('pop' + event.state)</script>",
        "click #b\nsee popnull",
    ),
    // --- Scripts ---
    (
        "errors nobody catches",
        "<script>addEventListener('error', event => log(event.message)); addEventListener('unhandledrejection', event => log(event.reason)); setTimeout(() => { throw new Error('late') }, 0); Promise.reject('refused'); null.x</script>",
        "see late\npage-errors",
    ),
    (
        "syntax error in a page",
        "<script>let (</script><script>log('next')</script>",
        "see next\npage-errors",
    ),
    (
        "error of a missing name",
        "<button id=b onclick='missing()'>A</button>",
        "click #b\npage-errors",
    ),
    (
        "missing module",
        "<script type=module>import '/nothing.js'; log('ran')</script>",
        "see ran",
    ),
    (
        "message of a type error",
        "<script>try { undefined.x } catch (error) { log(error.message) } try { ({}).x() } catch (error) { log(error.message) } try { JSON.parse('{') } catch (error) { log(error.message) }</script>",
        "see Cannot",
    ),
    (
        "order of tasks",
        "<script>setTimeout(() => log('timer')); requestAnimationFrame(() => log('frame')); queueMicrotask(() => log('micro')); Promise.resolve().then(() => log('then')); log('now')</script>",
        "see now micro then\nsee timer\nsee frame",
    ),
    (
        "observers",
        "<div id=o style='width:50px'></div><script>new IntersectionObserver(([entry]) => log('seen' + entry.isIntersecting)).observe(o); new ResizeObserver(([entry]) => log('size' + entry.contentRect.width)).observe(o); new MutationObserver(() => log('changed')).observe(o, { attributes: true }); o.title = 'x'</script>",
        "see seentrue\nsee size50\nsee changed",
    ),
    (
        "custom element",
        "<script>customElements.define('x-a', class extends HTMLElement { static observedAttributes = ['v']; connectedCallback() { this.attachShadow({ mode: 'open' }).innerHTML = '<slot></slot>!'; log('connected') } attributeChangedCallback(name, old, value) { log(name + value) } })</script><x-a v=1>Hi</x-a>",
        "see connected\nsee v1\nsee Hi",
    ),
    (
        "dates and numbers by language",
        "<script>log(new Intl.NumberFormat('de-DE', { style: 'currency', currency: 'EUR' }).format(1234.5)); log(new Date(0).toLocaleDateString('en-GB', { timeZone: 'UTC', dateStyle: 'full' })); log(new Intl.RelativeTimeFormat('es').format(-1, 'day'))</script>",
        "script document.getElementById('log').textContent",
    ),
    (
        "modern syntax",
        "<script>class A { #x = 1; static { log('static') } get x() { return this.#x ?? 0 } } log(new A().x); log([3,1,2].toSorted().at(-1)); log(Object.groupBy([1,2], n => n % 2 ? 'odd' : 'even').odd); log(structuredClone(new Map([[1, 2]])).get(1)); log('aXbX'.replaceAll('X', '-')); log(/(?<y>\\d{4})/v.exec('in 2026').groups.y)</script>",
        "script document.getElementById('log').textContent",
    ),
    (
        "sizes of a layout",
        "<div style='display:grid;grid-template-columns:1fr 2fr;gap:10px;width:310px'><i id=x>a</i><i id=y>b</i></div><div style='display:flex;width:300px'><u id=z style='flex:1'>a</u><u style='flex:2'>b</u></div>",
        "script [x, y, z].map(node => Math.round(node.getBoundingClientRect().width))",
    ),
    (
        "cookies of a script",
        "<script>document.cookie = 'a=1; path=/'; document.cookie = 'b=2; path=/elsewhere'; document.cookie = 'c=3; max-age=0'; document.cookie = 'd=4; secure; samesite=none'; log(document.cookie)</script>",
        "script document.cookie",
    ),
    (
        "another site's answer",
        "<script>fetch('http://localhost:' + location.port + '/about').then(() => log('read'), error => log(error.name))</script>",
        "see read",
    ),
    (
        "content policy",
        "<meta http-equiv=content-security-policy content=\"script-src 'none'\"><script>log('ran')</script><button id=b onclick='log(1)'>A</button>",
        "see ran",
    ),
];

/// What a second context sees of a cookie and of storage that a first one, still open, has set.
pub async fn contexts_share(engine: Engine, server: &Server) -> String {
    let result: Step<String> = async {
        let first = Tab::open(engine, &server.url, LIMITS).await;
        first.goto("/about").await?;
        let own = "(document.cookie = 'mine=1; path=/', localStorage.mine = 1, sessionStorage.mine = 1, 1)";
        first.script(own).await?;
        let second = Tab::open(engine, &server.url, LIMITS).await;
        second.goto("/about").await?;
        let read = "[document.cookie, localStorage.mine ?? null, sessionStorage.mine ?? null]";
        let seen = second.script(read).await?;
        let kept = first.script(read).await?;
        let cookies = second.cookies().await?;
        second.close().await;
        first.close().await;
        Ok(format!("{seen} {cookies:?}, the first keeps {kept}"))
    }
    .await;
    result.unwrap_or_else(|failure| format!("{failure:?}"))
}

/// Steps on the pages of `tests/fixtures/stack`: a name, the address and the steps.
pub const STACK: &[Case] = &[
    (
        "Vue: list, filter and sort",
        "/vue",
        "see Grace\nread-text #people\nfill #filter|a\ndont-see Nobody\nclick #sort\nscript [...document.querySelectorAll('#people a')].map(link => link.textContent)\nfill #filter|zz\nsee Nobody\npage-errors",
    ),
    (
        "Vue: lazy route and validation",
        "/vue",
        "click text=Grace\npath /vue/people/2\nsee Person 2\npress Save\nsee A name is needed\nfill #name|Lin\nselect #role|Editor\ncheck #active\npress Save\nsee Saved Lin as Editor\ndont-see A name is needed\npage-errors",
    ),
    (
        "Vue: dialog over the page",
        "/vue/people/3",
        "click #remove\nsee Are you sure?\nscript document.activeElement.id\nclick #cancel\ndont-see Are you sure?\nclick #remove\nclick #confirm\npath /vue/\nsee Removed 3\npage-errors",
    ),
    (
        "Vue: a dialog covers its page",
        "/vue/people/3",
        "click #remove\nsee Are you sure?\npress Save",
    ),
    (
        "Vue: escape",
        "/vue/people/3",
        "click #remove\nsee Are you sure?\nkeys #cancel|Escape\ndont-see Are you sure?",
    ),
    (
        "Vue: going back",
        "/vue",
        "click text=Alan\nsee Person 3\nscript setTimeout(() => history.back(), 0) && 1\npath /vue/\nsee Ada",
    ),
    (
        "React: list and deferred filter",
        "/react",
        "see Grace\nfill #filter|al\ndont-see Grace\nread-text #people\npage-errors",
    ),
    (
        "React: action of a form",
        "/react",
        "fill #title|Report\nclick #save\nsee Saved Report\nread-value #title\npage-errors",
    ),
    ("React: required field", "/react", "click #save\nsee Saved"),
    (
        "React: menu",
        "/react",
        "click #menu\nclick text=Copy\nsee Picked Copy\nhidden [role=menu]\npage-errors",
    ),
    (
        "React: menu by keys",
        "/react",
        "keys #menu|Enter\nvisible [role=menu]\nkeys [role=menu]|ArrowDown\nkeys [role=menu]|Enter\nsee Picked Copy\npage-errors",
    ),
    (
        "React: listbox and switch",
        "/react",
        "click #role\nclick [role=option] >> text=Owner\nread-text #role\nclick #switch\nscript [document.querySelector('#switch').ariaChecked, getComputedStyle(document.querySelector('#switch')).backgroundColor]\npage-errors",
    ),
    (
        "React: dialog",
        "/react",
        "click #open\nsee Confirm it\nscript document.activeElement.id\nfill #reason|x\nclick #done\ndont-see Confirm it\npage-errors",
    ),
    (
        "React: a dialog covers its page",
        "/react",
        "click #open\nsee Confirm it\nclick #switch",
    ),
    (
        "React: lazy part that measures itself",
        "/react",
        "click #chart\nsee Width 320\nscript document.querySelector('#bar').getBoundingClientRect().width\npage-errors",
    ),
    (
        "Alpine: menu and model",
        "/alpine",
        "hidden #items\nclick #menu\nvisible #items\nclick text=Grace\nhidden #items\nsee Hello Grace\nread-value #name\nfill #name|Ada\nsee Hello Ada\npage-errors",
    ),
    (
        "Alpine: click outside",
        "/alpine",
        "click #menu\nvisible #items\nclick #greeting\nhidden #items\npage-errors",
    ),
    ("Alpine: closed menu", "/alpine", "click text=Grace"),
];

pub async fn stack(engine: Engine, url: &str, path: &str, steps: &str) -> String {
    let limits = Limits {
        action: Duration::from_secs(3),
        assertion: Duration::from_secs(3),
    };
    let tab = Tab::open(engine, url, limits).await;
    let opened = tab.goto(path).await;
    follow(engine, tab, opened, steps).await
}
