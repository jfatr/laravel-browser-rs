use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use super::Error;
use super::chrome::{Browser, Chrome, children, limited};
use super::page::{self, Page};
use super::tab::{SCRIPT, Setting, Tab, WORLD, thrown};

/// How a [`Context`] shows its pages and how long its steps wait.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ContextOptions {
    /// The size of the window, 1280 x 720 as Playwright's.
    pub viewport: (u32, u32),
    /// How long an action or a navigation waits, 30 seconds as Playwright's.
    pub timeout: Duration,
    /// How long an assertion waits, five seconds as [`crate::Page`]'s.
    pub assertion_timeout: Duration,
    /// Whether a click waits until its element stays in place for two frames, as Playwright does.
    /// Without it a click on a moving element that's still under the pointer goes through.
    pub steady: bool,
    /// The proxy of every request, local ones too, such as `http://127.0.0.1:8899`.
    pub proxy: Option<String>,
}

impl Default for ContextOptions {
    fn default() -> Self {
        Self {
            viewport: (1280, 720),
            timeout: Duration::from_secs(30),
            assertion_timeout: Duration::from_secs(5),
            steady: true,
            proxy: None,
        }
    }
}

/// A cookie of a [`Context`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Cookie {
    /// Its name.
    pub name: String,
    /// Its value.
    pub value: String,
    /// The host it is for, with a dot before it when it is for its subdomains too.
    pub domain: String,
    /// The path it is for.
    pub path: String,
    /// When it ends, in seconds since 1970, or -1 to end with the context.
    pub expires: f64,
    /// Whether scripts can't read it.
    pub http_only: bool,
    /// Whether it is for HTTPS only.
    pub secure: bool,
    /// `Strict`, `Lax` or `None`. Chrome's own is `Lax`.
    pub same_site: Option<String>,
}

impl Cookie {
    /// A cookie for every path of `domain`, until the context ends.
    pub fn new(
        name: impl Into<String>,
        value: impl Into<String>,
        domain: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            domain: domain.into(),
            path: "/".into(),
            expires: -1.0,
            http_only: false,
            secure: false,
            same_site: None,
        }
    }
}

/// The cookies and the local storage of a [`Context`], to give them to another one.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct StorageState {
    /// The cookies.
    pub cookies: Vec<Cookie>,
    /// The names and values of the local storage of each origin.
    pub local_storage: Vec<(String, Vec<(String, String)>)>,
}

impl StorageState {
    /// A state with these cookies and, for each origin, this local storage.
    pub const fn new(
        cookies: Vec<Cookie>,
        local_storage: Vec<(String, Vec<(String, String)>)>,
    ) -> Self {
        Self {
            cookies,
            local_storage,
        }
    }
}

/// A browser context, which goes with everything in it when its owner does.
#[derive(Debug)]
struct Isolated {
    browser: Browser,
    id: String,
    is_disposed: AtomicBool,
}

impl Isolated {
    fn dispose(&self) {
        if self.is_disposed.swap(true, Ordering::Relaxed) {
            return;
        }
        // Nobody waits for the answer: the next test has a context of its own.
        drop(self.browser.chrome.send(
            None,
            "Target.disposeBrowserContext",
            json!({ "browserContextId": self.id }),
        ));
    }
}

impl Drop for Isolated {
    fn drop(&mut self) {
        self.dispose();
    }
}

/// An isolated session of the browser with one tab. Dropping it closes the tab and forgets its
/// cookies and storage.
#[derive(Debug)]
pub struct Context {
    isolated: Isolated,
    base_url: String,
    page: Page,
}

impl Context {
    pub(super) async fn open(
        browser: Browser,
        base_url: &str,
        options: ContextOptions,
    ) -> Result<Self, Error> {
        limited(
            "opening a context",
            Self::set_up(browser, base_url, options),
        )
        .await
    }

    async fn set_up(
        browser: Browser,
        base_url: &str,
        options: ContextOptions,
    ) -> Result<Self, Error> {
        let chrome = Arc::clone(&browser.chrome);
        let created = chrome
            .make(
                "Target.createBrowserContext",
                options.proxy.as_ref().map_or_else(
                    || json!({}),
                    // Chrome leaves local hosts out unless told otherwise.
                    |proxy| json!({ "proxyServer": proxy, "proxyBypassList": "<-loopback>" }),
                ),
            )
            .await?;
        // From here on it goes if anything fails, or if nobody waits for it any more.
        let isolated = Isolated {
            browser: browser.clone(),
            id: text(&created, "browserContextId"),
            is_disposed: AtomicBool::new(false),
        };
        let target = open_tab(&chrome, &isolated.id).await?;
        let session = attach(&chrome, &target).await?;
        let tab = Arc::new(Tab::new(&target));
        chrome.add_tab(&session, Arc::clone(&tab));
        let families = json!({ "fontFamilies": fonts() });
        tab.state().keep(Setting {
            method: "Page.setFontFamilies",
            params: families.clone(),
        });

        let window = chrome
            .ask("Browser.getWindowForTarget", json!({ "targetId": target }))
            .await?;
        let window = window["windowId"].clone();
        let (width, height) = options.viewport;
        let [bounds, metrics] = page::size(&window, width, height, 1.0);
        let set_up = [
            ("Page.enable", json!({})),
            ("Page.setLifecycleEventsEnabled", json!({ "enabled": true })),
            ("Runtime.enable", json!({})),
            ("Log.enable", json!({})),
            ("Target.setAutoAttach", children()),
            (
                "Page.addScriptToEvaluateOnNewDocument",
                // Not in the empty document, which few tests use: see `Page::world`.
                json!({ "source": SCRIPT, "worldName": WORLD }),
            ),
            ("Page.setFontFamilies", families),
            (
                "Emulation.setFocusEmulationEnabled",
                json!({ "enabled": true }),
            ),
            bounds,
            metrics,
        ]
        .map(|(method, params)| chrome.send(Some(&session), method, params));
        for done in set_up {
            done.await?;
        }
        Ok(Self {
            page: Page::new(browser, session, window, tab, options),
            isolated,
            base_url: base_url.trim_end_matches('/').to_owned(),
        })
    }

    /// Load `path` in the context's tab.
    pub async fn visit(&self, path: &str) -> Result<&Page, Error> {
        self.page
            .goto(&format!("{}{path}", self.base_url))
            .await
            .map(|()| &self.page)
    }

    /// Close the tab and forget the cookies and the storage now, whoever still has the context. Every later step
    /// is an [`Error::Closed`].
    pub fn close(&self) {
        self.chrome().remove_tab(self.page.session());
        self.page.closed();
        self.isolated.dispose();
    }

    /// The context's tab.
    pub const fn page(&self) -> &Page {
        &self.page
    }

    /// The URL that [`Context::visit`] adds its paths to.
    pub fn url(&self) -> &str {
        &self.base_url
    }

    /// Run `script` in each later document of the context, before its own scripts. It runs after the ones
    /// that [`Page::add_init_script`] added earlier, where Playwright runs the context's first.
    pub async fn add_init_script(&self, script: &str) -> Result<(), Error> {
        self.page.add_init_script(script).await
    }

    /// The cookies of every site.
    pub async fn cookies(&self) -> Result<Vec<Cookie>, Error> {
        let reply = self.storage("Storage.getCookies", json!({})).await?;
        Ok(reply["cookies"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|cookie| Cookie {
                name: text(cookie, "name"),
                value: text(cookie, "value"),
                domain: text(cookie, "domain"),
                path: text(cookie, "path"),
                expires: cookie["expires"].as_f64().unwrap_or(-1.0),
                http_only: cookie["httpOnly"] == true,
                secure: cookie["secure"] == true,
                same_site: Some(cookie["sameSite"].as_str().unwrap_or("Lax").to_owned()),
            })
            .collect())
    }

    /// Set a cookie for the context's own URL.
    pub async fn set_cookie(&self, name: &str, value: &str) -> Result<(), Error> {
        let cookie = json!({ "name": name, "value": value, "url": self.base_url });
        self.storage("Storage.setCookies", json!({ "cookies": [cookie] }))
            .await
            .map(drop)
    }

    /// Add cookies, in the place of those with the same name, domain and path. One that ended is deleted.
    pub async fn add_cookies(&self, cookies: &[Cookie]) -> Result<(), Error> {
        self.storage("Storage.setCookies", written(cookies)?)
            .await
            .map(drop)
    }

    /// Forget every cookie.
    pub async fn clear_cookies(&self) -> Result<(), Error> {
        self.storage("Storage.clearCookies", json!({}))
            .await
            .map(drop)
    }

    /// The cookies, and the local storage of every origin the context showed.
    pub async fn storage_state(&self) -> Result<StorageState, Error> {
        let mut state = StorageState::new(self.cookies().await?, Vec::new());
        let origins = self.page.origins();
        if origins.is_empty() {
            return Ok(state);
        }
        let page = Blank::open(self).await?;
        for origin in origins {
            let items = page.at(&origin, "Object.entries(localStorage)").await?;
            let items: Vec<(String, String)> =
                serde_json::from_value(items).map_err(|error| Error::Script(error.to_string()))?;
            if !items.is_empty() {
                state.local_storage.push((origin, items));
            }
        }
        Ok(state)
    }

    /// Put `state` in the place of the cookies and the storage that the context has. The storage of the
    /// origins that it showed goes, whether `state` has them or not. The current page stays as it is.
    pub async fn set_storage_state(&self, state: &StorageState) -> Result<(), Error> {
        // A state that can't be written leaves the one there is.
        let cookies = written(&state.cookies)?;
        self.page.clear_cache().await?;
        self.clear_cookies().await?;
        if !state.cookies.is_empty() {
            self.storage("Storage.setCookies", cookies).await?;
        }
        let given = state.local_storage.iter().map(|(origin, _)| origin.clone());
        let mut origins = self.page.origins();
        origins.retain(|origin| state.local_storage.iter().all(|(given, _)| given != origin));
        origins.extend(given.clone());
        if !origins.is_empty() {
            let page = Blank::open(self).await?;
            for origin in &origins {
                let items = state
                    .local_storage
                    .iter()
                    .find(|(given, _)| given == origin);
                let items = json!(items.map_or(&[][..], |(_, items)| items));
                page.at(
                    origin,
                    &format!(
                        "localStorage.clear(); for (const [name, value] of {items}) localStorage.setItem(name, value)"
                    ),
                )
                .await?;
                page.call(
                    "Storage.clearDataForOrigin",
                    json!({ "origin": origin, "storageTypes": "indexeddb,service_workers,cache_storage,file_systems" }),
                )
                .await?;
            }
        }
        self.page.set_origins(given.collect());
        Ok(())
    }

    /// The name that the browser gives itself in each request.
    pub async fn user_agent(&self) -> Result<String, Error> {
        let version = self
            .isolated
            .browser
            .chrome
            .ask("Browser.getVersion", json!({}))
            .await?;
        Ok(text(&version, "userAgent"))
    }

    const fn chrome(&self) -> &Arc<Chrome> {
        &self.isolated.browser.chrome
    }

    async fn storage(&self, method: &'static str, mut params: Value) -> Result<Value, Error> {
        params["browserContextId"] = json!(self.isolated.id);
        self.isolated.browser.chrome.ask(method, params).await
    }
}

/// A tab beside the context's own, where every request gets an empty page: it has the storage of an
/// origin, and the origin's server never hears of it. Playwright does the same.
struct Blank<'a> {
    context: &'a Context,
    target: String,
    session: String,
    tab: Arc<Tab>,
}

impl<'a> Blank<'a> {
    async fn open(context: &'a Context) -> Result<Self, Error> {
        limited("opening a tab", Self::set_up(context)).await
    }

    async fn set_up(context: &'a Context) -> Result<Self, Error> {
        let chrome = context.chrome();
        let target = open_tab(chrome, &context.isolated.id).await?;
        // From here on dropping it closes the tab.
        let mut blank = Self {
            context,
            tab: Arc::new(Tab::new(&target)),
            target,
            session: String::new(),
        };
        blank.session = attach(chrome, &blank.target).await?;
        chrome.add_tab(&blank.session, Arc::clone(&blank.tab));
        for (method, params) in [
            ("Page.enable", json!({})),
            ("Page.setLifecycleEventsEnabled", json!({ "enabled": true })),
            ("Runtime.enable", json!({})),
            // The driver answers each request: see `Chrome::receive`.
            ("Fetch.enable", json!({})),
        ] {
            blank.call(method, params).await?;
        }
        Ok(blank)
    }

    async fn call(&self, method: &'static str, params: Value) -> Result<Value, Error> {
        let chrome = self.context.chrome();
        limited(method, chrome.send(Some(&self.session), method, params)).await
    }

    /// Run `script` at `origin` and give its value.
    async fn at(&self, origin: &str, script: &str) -> Result<Value, Error> {
        let run = async {
            let before = self.tab.state().before();
            let reply = self.call("Page.navigate", json!({ "url": origin })).await?;
            if let Some(error) = reply["errorText"].as_str() {
                return Err(Error::Navigation(format!("{error} at {origin}")));
            }
            let world = self
                .tab
                .wait(|state| {
                    let is_there =
                        state.document(before).is_some() && state.lifecycle.contains("load");
                    state.page_world.clone().filter(|_| is_there)
                })
                .await?;
            self.call(
                "Runtime.evaluate",
                json!({ "expression": script, "uniqueContextId": world, "returnByValue": true }),
            )
            .await
        };
        let limit = self.context.page.timeout();
        let mut reply = tokio::time::timeout(limit, run)
            .await
            .map_err(|_| Error::Timeout(format!("the storage of {origin}")))??;
        if !reply["exceptionDetails"].is_null() {
            return Err(Error::Script(thrown(&reply["exceptionDetails"])));
        }
        Ok(reply["result"]["value"].take())
    }
}

impl Drop for Blank<'_> {
    fn drop(&mut self) {
        let chrome = self.context.chrome();
        chrome.remove_tab(&self.session);
        let target = json!({ "targetId": self.target });
        drop(chrome.send(None, "Target.closeTarget", target));
    }
}

/// Open a tab in a context, and give its target. The main frame of a tab has the identifier of its target.
async fn open_tab(chrome: &Arc<Chrome>, context: &str) -> Result<String, Error> {
    let target = json!({ "url": "about:blank", "browserContextId": context });
    let target = chrome.make("Target.createTarget", target).await?;
    Ok(text(&target, "targetId"))
}

/// Give a session of a target.
async fn attach(chrome: &Chrome, target: &str) -> Result<String, Error> {
    let target = json!({ "targetId": target, "flatten": true });
    let session = chrome.ask("Target.attachToTarget", target).await?;
    Ok(text(&session, "sessionId"))
}

/// Cookies as Chrome takes them.
fn written(cookies: &[Cookie]) -> Result<Value, Error> {
    let mut all = Vec::with_capacity(cookies.len());
    for cookie in cookies {
        let mut written = json!({
            "name": cookie.name, "value": cookie.value, "domain": cookie.domain, "path": cookie.path,
            "expires": cookie.expires, "httpOnly": cookie.http_only, "secure": cookie.secure,
        });
        if let Some(same_site) = &cookie.same_site {
            // Chrome would take another word for none.
            if !["Strict", "Lax", "None"].contains(&same_site.as_str()) {
                return Err(Error::Script(format!(
                    "the cookie {} is for the same site as `{same_site}`",
                    cookie.name
                )));
            }
            written["sameSite"] = json!(same_site);
        }
        all.push(written);
    }
    Ok(json!({ "cookies": all }))
}

impl Drop for Context {
    fn drop(&mut self) {
        self.close();
    }
}

/// The fonts that Playwright gives to the generic families, whose sizes move everything after a text. On
/// Linux only one isn't Chrome's own already. On macOS it sets others for four scripts of Asia, which
/// aren't here.
fn fonts() -> Value {
    if cfg!(target_os = "macos") {
        json!({
            "standard": "Times", "fixed": "Courier", "serif": "Times", "sansSerif": "Helvetica",
            "cursive": "Apple Chancery", "fantasy": "Papyrus",
        })
    } else {
        json!({ "fixed": "Monospace" })
    }
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}
