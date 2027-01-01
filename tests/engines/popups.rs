//! Tabs that a page opens, in the form of `differences`: `popup #a|text p; close` clicks `#a`, waits for the tab that
//! comes, and then reads a text in it and closes it. The steps after it are of the page again.
use std::time::Duration;

use laravel_browser::direct;
use laravel_browser::playwright_rs::{self as pw, protocol::Page};
use serde_json::Value;

use super::differences::Case;

/// Opens a tab and reads what it sees of itself.
macro_rules! seen {
    ($step:literal) => {
        concat!($step, "|url; script [innerWidth, innerHeight, screen.width, !!opener, document.hasFocus(), document.visibilityState]")
    };
}

pub const CASES: &[Case] = &[
    // First: playwright-rs waits 30 seconds for this one, whatever the test asks.
    (
        "tab: offline",
        "<a id=a href=/about target=_blank>A</a>",
        "offline true\npopup #a|text h1",
    ),
    (
        "tab: a link",
        "<a id=a href=/about target=_blank>A</a>",
        "popup #a|text h1; url\nurl",
    ),
    (
        "tab: what it sees",
        "<a id=a href=/about target=_blank>A</a>",
        seen!("popup #a"),
    ),
    (
        "tab: a link that keeps its opener",
        "<a id=a href=/about target=_blank rel=opener>A</a>",
        seen!("popup #a"),
    ),
    (
        "tab: window.open",
        "<button id=a onclick=\"window.open('/about')\">A</button>",
        seen!("popup #a"),
    ),
    (
        "tab: of a size",
        "<button id=a onclick=\"window.open('/about', '', 'width=400,height=300')\">A</button>",
        seen!("popup #a"),
    ),
    (
        "tab: of half a size",
        "<button id=a onclick=\"window.open('/about', '', 'width=400')\">A</button>",
        seen!("popup #a"),
    ),
    (
        "tab: an empty one",
        "<button id=a onclick=\"window.open().document.body.innerHTML = '<p>Written</p>'\">A</button>",
        "popup #a|text p; url",
    ),
    (
        "tab: that the page writes later",
        "<button id=a onclick=\"const tab = window.open('about:blank'); setTimeout(() => tab.document.body.innerHTML = '<p>Written</p>', 200)\">A</button>",
        "popup #a|text p; url",
    ),
    (
        "tab: later",
        "<button id=a onclick=\"setTimeout(() => window.open('/about'), 200)\">A</button>",
        "popup #a|text h1",
    ),
    (
        "tab: none comes",
        "<button id=a onclick=\"log('no tab')\">A</button>",
        "popup #a|text h1",
    ),
    (
        "tab: the step fails",
        "<button id=a disabled>A</button>",
        "popup #a|text h1",
    ),
    (
        "tab: a form",
        "<form action=/headers target=_blank><button id=a>A</button></form>",
        "popup #a|text #log",
    ),
    (
        "tab: steps in it",
        "<a id=a href=/form target=_blank>A</a>",
        "popup #a|fill #name=Ada; click text=Save report; text #fields; url\ncount-of h1",
    ),
    (
        "tab: steps in both",
        "<a id=a href=/ target=_blank>A</a><button id=b>B</button>",
        "popup #a|click #submit-btn; text #result\nclick #b\npopup #a|click #submit-btn; text #result",
    ),
    (
        "tab: closed",
        "<a id=a href=/about target=_blank>A</a><button id=b>B</button>",
        "popup #a|close; closed; text h1\nclick #b",
    ),
    (
        "tab: the page goes on after it is closed",
        "<a id=a href=/about target=_blank>A</a><button id=b>B</button>",
        "popup #a|close\nclick #b\nurl",
    ),
    (
        "tab: closes itself",
        "<button id=a onclick=\"window.open('/html?body=%3Cscript%3EsetTimeout(()=>close(),300)%3C/script%3E')\">A</button>",
        "popup #a|sleep 800; closed",
    ),
    (
        "tab: tells its opener",
        "<button id=a onclick=\"window.addEventListener('message', event => log(event.data)); window.open('/html?body=%3Cscript%3Eopener.postMessage(%22done%22)%3C/script%3E')\">A</button>",
        "popup #a|script 1\nsee done",
    ),
    (
        "tab: the page waits for it",
        "<button id=a onclick=\"const tab = window.open('/about'); const look = setInterval(() => { if (tab.document?.querySelector('h1')) { clearInterval(look); log(tab.document.querySelector('h1').textContent) } }, 20)\">A</button>",
        "popup #a|text h1\nsee About Page",
    ),
    (
        "tab: headers",
        "<a id=a href=/headers target=_blank>A</a>",
        "headers x-role=admin\npopup #a|text #log",
    ),
    (
        "tab: scripts",
        "<a id=a href=/about target=_blank>A</a>",
        "init window.early = 'yes'\npopup #a|script window.early",
    ),
    (
        "tab: cookies",
        "<a id=a href=/headers target=_blank>A</a>",
        "script document.cookie = 'user=ada'\npopup #a|text #log",
    ),
    (
        "tab: storage of its origin",
        "<a id=a href=/remember target=_blank>A</a>",
        "popup #a|sleep 200; close\nstorage",
    ),
    (
        "tab: of a tab",
        "<a id=a href='/html?body=%3Ca id=b href=/about target=_blank%3EB%3C/a%3E' target=_blank>A</a>",
        "popup #a|popup #b; text h1; close",
    ),
    (
        "tab: from a frame",
        "<iframe id=f srcdoc='<a id=a href=/about target=_blank>A</a>'></iframe>",
        "popup #f @> #a|text h1",
    ),
    (
        "tab: a dialog in it",
        "<a id=a href='/html?body=%3Cp id=p%3E%3C/p%3E%3Cbutton id=b onclick=p.append(confirm(1))%3EB%3C/button%3E' target=_blank>A</a>",
        "popup #a|click #b; text #p",
    ),
    (
        "tab: an error in it",
        "<a id=a href=/console target=_blank>A</a>",
        "popup #a|click #break; errors\nerrors\nconsole",
    ),
    (
        "tab: two at once",
        "<button id=a onclick=\"window.open('/about'); window.open('/form')\">A</button>",
        "popup #a|text h1",
    ),
    (
        "tab: a page that isn't there",
        "<a id=a href=/absent target=_blank>A</a>",
        "popup #a|text h1",
    ),
    (
        "tab: wrong text",
        "<a id=a href=/about target=_blank>A</a>",
        "popup #a|see Elsewhere",
    ),
];

pub const DIFFERENT: &[(&str, &str, &str)] = &[
    // An error on both, each with its own kind.
    ("tab: closed", "Script [click:a]", "Other [click:a]"),
];

fn steps(target: &str) -> (&str, impl Iterator<Item = (&str, &str)>) {
    let (selector, steps) = target.split_once('|').unwrap();
    let steps = steps.split("; ");
    (
        selector,
        steps.map(|step| step.split_once(' ').unwrap_or((step, ""))),
    )
}

pub async fn playwright(page: &Page, target: &str, limit: Duration) -> pw::Result<String> {
    let limit = limit.as_secs_f64() * 1000.0;
    let (selector, steps) = steps(target);
    let mut opened = Vec::new();
    let mut open = async |page: &Page, selector: &str| {
        let waiter = page.expect_popup(Some(limit)).await?;
        page.locator(selector).click(None).await?;
        let tab = waiter.wait().await?;
        tab.set_default_timeout(limit).await;
        opened.push(tab.clone());
        Ok::<_, pw::Error>(tab)
    };
    let mut tab = open(page, selector).await?;
    let mut read = Vec::new();
    for (verb, rest) in steps {
        match verb {
            "text" => read.push(tab.locator(rest).inner_text().await?),
            "url" => read.push(tab.url()),
            "script" => read.push(tab.evaluate::<(), Value>(rest, None).await?.to_string()),
            "fill" => {
                let (field, value) = rest.split_once('=').unwrap();
                tab.locator(field).fill(value, None).await?;
            }
            "click" => tab.locator(rest).click(None).await?,
            "see" => {
                let check =
                    pw::expect(tab.locator("body")).with_timeout(Duration::from_millis(500));
                check.to_contain_text(rest).await?;
            }
            "sleep" => tokio::time::sleep(Duration::from_millis(rest.parse().unwrap())).await,
            "errors" => {
                super::wait_for_errors(&tab).await;
                read.push(tab.page_errors().len().to_string());
            }
            "popup" => tab = open(&tab.clone(), rest).await?,
            "close" => tab.close().await?,
            "closed" => read.push(tab.is_closed().to_string()),
            _ => panic!("no step {verb}"),
        }
    }
    Ok(read.join(" "))
}

pub async fn direct(page: &direct::Page, target: &str) -> Result<String, direct::Error> {
    let (selector, steps) = steps(target);
    let mut tab = page.popup(page.click(selector)).await?;
    let mut read = Vec::new();
    for (verb, rest) in steps {
        match verb {
            "text" => read.push(tab.text(rest).await?),
            "url" => read.push(tab.url()),
            "script" => read.push(tab.evaluate(rest, None).await?.to_string()),
            "fill" => {
                let (field, value) = rest.split_once('=').unwrap();
                tab.fill(field, value).await?;
            }
            "click" => tab.click(rest).await?,
            "see" => tab.assert_see(rest).await?,
            "sleep" => tokio::time::sleep(Duration::from_millis(rest.parse().unwrap())).await,
            "errors" => read.push(tab.page_errors().len().to_string()),
            "popup" => tab = tab.popup(tab.click(rest)).await?,
            "close" => tab.close().await?,
            "closed" => read.push(tab.is_closed().to_string()),
            _ => panic!("no step {verb}"),
        }
    }
    Ok(read.join(" "))
}
