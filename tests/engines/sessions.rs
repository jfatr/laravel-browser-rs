//! The cookies, the storage and the headers of a context, on each engine.
use std::collections::HashMap;

use laravel_browser::direct;
use laravel_browser::playwright_rs::{self as pw, protocol::BrowserContext};
use serde_json::{Value, json};

use super::differences::Case;

/// A state as Playwright writes it, which both engines read here.
const ADMIN: &str = r#"{"cookies":[{"name":"user","value":"admin","domain":"127.0.0.1","path":"/","expires":-1,"httpOnly":true,"secure":false,"sameSite":"Lax"}],"origins":[{"origin":"@","localStorage":[{"name":"role","value":"it's \"admin\""}]}]}"#;

pub const CASES: &[Case] = &[
    ("no cookies", "", "cookies\nstorage"),
    (
        "cookies of the page",
        "",
        "script document.cookie = 'a=1; path=/list; max-age=0'\nscript document.cookie = 'b=2; path=/; samesite=strict'\nscript document.cookie = 'c=3; path=/html'\ncookies",
    ),
    (
        "cookie of a sign-in",
        "",
        "go /login\nfill [name=email]|ada@example.org\nfill [name=password]|secret\nkeys [name=password]|Enter\npath /dashboard\ncookies\nstorage",
    ),
    (
        "add cookies",
        "",
        r#"add-cookies [{"name":"user","value":"ada","domain":"127.0.0.1","httpOnly":true,"sameSite":"Strict"},{"name":"b","value":"a b","domain":"127.0.0.1"},{"name":"late","value":"1","domain":"127.0.0.1","expires":4000000000,"path":"/headers"}]
cookies
go /headers"#,
    ),
    (
        "a cookie in the place of another",
        "",
        r#"add-cookies [{"name":"user","value":"ada","domain":"127.0.0.1"}]
add-cookies [{"name":"user","value":"eva","domain":"127.0.0.1"}]
cookies
go /headers"#,
    ),
    (
        "a cookie that ended",
        "",
        r#"add-cookies [{"name":"user","value":"ada","domain":"127.0.0.1"}]
add-cookies [{"name":"user","value":"ada","domain":"127.0.0.1","expires":0}]
cookies
go /headers"#,
    ),
    (
        "a cookie of another host",
        "",
        r#"add-cookies [{"name":"user","value":"ada","domain":"example.org"}]
cookies
go /headers"#,
    ),
    (
        "a cookie of another path",
        "",
        r#"add-cookies [{"name":"user","value":"ada","domain":"127.0.0.1","path":"/admin"}]
go /headers"#,
    ),
    (
        "a cookie for HTTPS",
        "",
        r#"add-cookies [{"name":"user","value":"ada","domain":"127.0.0.1","secure":true}]
cookies
go /headers"#,
    ),
    (
        "a cookie that Chrome refuses",
        "",
        r#"add-cookies [{"name":"user","value":"ada","domain":"127.0.0.1","sameSite":"Other"}]"#,
    ),
    (
        "a cookie that can't be written",
        "",
        r#"add-cookies [{"name":"user","value":"ada;b","domain":"127.0.0.1"}]"#,
    ),
    (
        "a cookie for no host",
        "",
        r#"add-cookies [{"name":"user","value":"ada","domain":""}]"#,
    ),
    (
        "clear the cookies",
        "",
        r#"add-cookies [{"name":"user","value":"ada","domain":"127.0.0.1"}]
clear-cookies
cookies
go /headers"#,
    ),
    ("the storage of a page", "", "go /remember\nstorage"),
    (
        "the storage of a page left",
        "",
        "go /remember\ngo /headers\nstorage\nurl",
    ),
    (
        "restore before the first page of the origin",
        "",
        "restore admin\ngo /headers\ngo /remembered\nstorage",
    ),
    (
        "restore in the place of another session",
        "",
        "go /remember\nadd-cookies [{\"name\":\"other\",\"value\":\"1\",\"domain\":\"127.0.0.1\"}]\nrestore admin\ngo /headers\ngo /remembered\nstorage",
    ),
    (
        "restore an empty state",
        "",
        "go /remember\nadd-cookies [{\"name\":\"other\",\"value\":\"1\",\"domain\":\"127.0.0.1\"}]\nrestore {\"cookies\":[],\"origins\":[]}\ncookies\nstorage\ngo /remembered\nstorage",
    ),
    (
        "the page stays while a state comes",
        "<input id=a>",
        "fill #a|kept\nrestore admin\nread-value #a\nurl",
    ),
    (
        "headers of every request",
        "",
        "headers x-role=admin\ngo /headers\nscript fetch('/headers').then(r => r.text())\nheaders x-other=1\ngo /headers",
    ),
    (
        "no headers",
        "",
        "headers x-role=admin\nheaders \ngo /headers",
    ),
];

/// Cases that end otherwise on each engine: the name, Playwright's end and ours.
pub const DIFFERENT: &[(&str, &str, &str)] = &[
    // An error on both, each with its own kind.
    ("a cookie that can't be written", "Script []", "Other []"),
    ("a cookie for no host", "Script []", "Other []"),
];

/// A state in the words of Playwright's files. Chrome counts 400 days from now for a later end.
fn shown(cookies: &mut Vec<Value>, origins: &[Value]) -> String {
    for cookie in &mut *cookies {
        if cookie["expires"].as_f64() > Some(0.0) {
            cookie["expires"] = json!("later");
        }
    }
    cookies.sort_by_key(Value::to_string);
    json!([cookies, origins]).to_string()
}

fn headers(given: &str) -> HashMap<String, String> {
    given
        .split(',')
        .filter_map(|header| header.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

fn given(target: &str, base: &str) -> Value {
    let text = if target == "admin" { ADMIN } else { target };
    serde_json::from_str(&text.replace('@', base)).unwrap()
}

/// One operation on Playwright's context.
pub async fn playwright(
    context: &BrowserContext,
    verb: &str,
    target: &str,
    base: &str,
) -> pw::Result<String> {
    match verb {
        "cookies" => {
            let cookies = serde_json::to_value(context.cookies(None).await?)?;
            return Ok(shown(&mut cookies.as_array().unwrap().clone(), &[]));
        }
        "storage" => {
            let state = serde_json::to_value(context.storage_state(None).await?)?;
            let origins = state["origins"].as_array().unwrap();
            return Ok(shown(
                &mut state["cookies"].as_array().unwrap().clone(),
                origins,
            ));
        }
        "add-cookies" => {
            let mut cookies = given(target, base);
            for cookie in cookies.as_array_mut().unwrap() {
                complete(cookie);
            }
            context
                .add_cookies(&serde_json::from_value::<Vec<_>>(cookies)?)
                .await?;
        }
        "clear-cookies" => context.clear_cookies(None).await?,
        "restore" => {
            let state = serde_json::from_value(given(target, base))?;
            context.set_storage_state(state).await?;
        }
        "headers" => context.set_extra_http_headers(headers(target)).await?,
        _ => panic!("no step {verb}"),
    }
    Ok(String::new())
}

/// The same on the direct engine's.
pub async fn direct(
    context: &direct::Context,
    verb: &str,
    target: &str,
    base: &str,
) -> Result<String, direct::Error> {
    let written = |cookies: &[direct::Cookie]| -> Vec<Value> {
        let cookie = |cookie: &direct::Cookie| {
            json!({
                "name": cookie.name, "value": cookie.value, "domain": cookie.domain, "path": cookie.path,
                "expires": cookie.expires, "httpOnly": cookie.http_only, "secure": cookie.secure,
                "sameSite": cookie.same_site,
            })
        };
        cookies.iter().map(cookie).collect()
    };
    let read = |cookies: &Value| -> Vec<direct::Cookie> {
        let cookie = |given: &Value| {
            let mut given = given.clone();
            complete(&mut given);
            let text = |name: &str| given[name].as_str().unwrap().to_owned();
            let mut cookie = direct::Cookie::new(text("name"), text("value"), text("domain"));
            cookie.path = text("path");
            cookie.expires = given["expires"].as_f64().unwrap();
            cookie.http_only = given["httpOnly"] == true;
            cookie.secure = given["secure"] == true;
            cookie.same_site = given["sameSite"].as_str().map(str::to_owned);
            cookie
        };
        cookies.as_array().unwrap().iter().map(cookie).collect()
    };
    match verb {
        "cookies" => return Ok(shown(&mut written(&context.cookies().await?), &[])),
        "storage" => {
            let state = context.storage_state().await?;
            let origins: Vec<Value> = state
                .local_storage
                .iter()
                .map(|(origin, items)| {
                    let items: Vec<_> = items
                        .iter()
                        .map(|(name, value)| json!({ "name": name, "value": value }))
                        .collect();
                    json!({ "origin": origin, "localStorage": items })
                })
                .collect();
            return Ok(shown(&mut written(&state.cookies), &origins));
        }
        "add-cookies" => context.add_cookies(&read(&given(target, base))).await?,
        "clear-cookies" => context.clear_cookies().await?,
        "restore" => {
            let state = given(target, base);
            let origins = state["origins"].as_array().unwrap().iter().map(|origin| {
                let items = origin["localStorage"].as_array().unwrap().iter();
                let text = |value: &Value| value.as_str().unwrap().to_owned();
                let items = items.map(|item| (text(&item["name"]), text(&item["value"])));
                (text(&origin["origin"]), items.collect())
            });
            let state = direct::StorageState::new(read(&state["cookies"]), origins.collect());
            context.set_storage_state(&state).await?;
        }
        "headers" => {
            let headers: Vec<_> = headers(target).into_iter().collect();
            context.page().set_extra_headers(&headers).await?;
        }
        _ => panic!("no step {verb}"),
    }
    Ok(String::new())
}

/// What a case leaves out of a cookie.
fn complete(cookie: &mut Value) {
    for (name, value) in [
        ("path", json!("/")),
        ("expires", json!(-1)),
        ("httpOnly", json!(false)),
        ("secure", json!(false)),
    ] {
        if cookie[name].is_null() {
            cookie[name] = value;
        }
    }
}

/// The credentials of a context, as `user:password` or `user:password@origin`, a path of the server, and what the
/// page says. `@` is the server.
pub const CREDENTIALS: &[(&str, &[&str], &str, &str)] = &[
    (
        "right",
        &["ada:secret"],
        "/private?is=ada:secret",
        "ada:secret",
    ),
    (
        "wrong",
        &["ada:other"],
        "/private?is=ada:secret",
        "refused ada:other",
    ),
    ("none", &[], "/private?is=ada:secret", "refused -:-"),
    (
        "of this origin",
        &["ada:secret@@"],
        "/private?is=ada:secret",
        "ada:secret",
    ),
    (
        "of another origin",
        &["ada:secret@http://127.0.0.1:1"],
        "/private?is=ada:secret",
        "refused -:-",
    ),
    (
        "the first that fit",
        &["eva:x@http://127.0.0.1:1", "ada:secret@@", "eva:y"],
        "/private?is=ada:secret",
        "ada:secret",
    ),
    (
        "no second try",
        &["eva:y", "ada:secret"],
        "/private?is=ada:secret",
        "refused eva:y",
    ),
    (
        "of nobody who asks",
        &["ada:secret"],
        "/headers",
        "none none no cookies",
    ),
    (
        "beyond ASCII",
        &["ada:ñ€"],
        "/private?is=ada:%C3%B1%E2%82%AC",
        "ada:ñ€",
    ),
];

/// The parts of the credentials of a case.
pub fn credentials(given: &str, base: &str) -> (String, String, Option<String>) {
    let (user, rest) = given.split_once(':').unwrap();
    let (password, origin) = match rest.split_once('@') {
        Some((password, origin)) => (password, Some(origin.replace('@', base))),
        None => (rest, None),
    };
    (user.into(), password.into(), origin)
}

/// The page, a request of its script, and a frame of it, each of which the server asks for the credentials.
pub const PRIVATE: &str = "Promise.all([document.getElementById('log').textContent, \
    fetch(location.href).then(reply => reply.text()).then(text => /id=\"log\">([^<]*)/.exec(text)[1]), \
    new Promise(done => { const frame = document.createElement('iframe'); frame.src = location.href; \
        frame.onload = () => done(frame.contentDocument.getElementById('log').textContent); document.body.append(frame) })])";
