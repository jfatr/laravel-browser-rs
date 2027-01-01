use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::Error;
use super::chrome::{Browser, Chrome, children, limited, received};
use super::page::{self, Page};
use super::tab::{Setting, Tab, WORLD, thrown};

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
    /// Whether it counts the requests of the page, of its frames and of their workers, to wait for a quiet
    /// network as Playwright does. Without it Chrome says when, which is later and leaves those out.
    pub follows_network: bool,
    /// The device that shows the page, instead of a window of the computer.
    pub device: Option<Device>,
    /// The language of the page and of its requests, such as `es-ES`.
    pub locale: Option<String>,
    /// The time zone of the page, such as `Europe/Madrid`.
    pub timezone: Option<String>,
    /// `dark` or `light`, for `prefers-color-scheme`.
    pub color_scheme: Option<String>,
    /// The name that the browser gives itself.
    pub user_agent: Option<String>,
    /// The latitude and longitude that the page finds, once it has the permission.
    pub geolocation: Option<(f64, f64)>,
    /// What every page can do without asking, in Chrome's words, such as `geolocation`.
    pub permissions: Vec<String>,
    /// The names and passwords for the servers that ask for them with a 401: the first ones that are for the
    /// origin of the request, or for any. Every request takes a round trip more then.
    pub http_credentials: Vec<HttpCredentials>,
}

/// A name and a password for HTTP authentication.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct HttpCredentials {
    /// The name.
    pub username: String,
    /// The password.
    pub password: String,
    /// The only origin that gets them, such as `https://example.org`, or any without it.
    pub origin: Option<String>,
}

impl HttpCredentials {
    /// Credentials for every server that asks.
    pub fn new(username: impl Into<String>, password: impl Into<String>) -> Self {
        Self {
            username: username.into(),
            password: password.into(),
            origin: None,
        }
    }

    /// The same with its origin as Chrome writes it. Another word would never be the origin of a request, and
    /// the page would be a refusal without a reason.
    fn checked(&self) -> Result<Self, Error> {
        let Some(given) = &self.origin else {
            return Ok(self.clone());
        };
        let origin = written_origin(given).ok_or_else(|| {
            Error::Navigation(format!(
                "the credentials are for `{given}`, which isn't an origin such as https://example.org"
            ))
        })?;
        Ok(Self {
            origin: Some(origin),
            ..self.clone()
        })
    }
}

/// An origin as Chrome writes it, or none for what it would write otherwise or refuse: a part of an IPv4 address, or
/// letters beyond ASCII. This module has no crate to read a URL: see its doc.
fn written_origin(given: &str) -> Option<String> {
    let given = given.to_ascii_lowercase();
    let (scheme, place) = given
        .strip_suffix('/')
        .unwrap_or(&given)
        .split_once("://")?;
    let own = match scheme {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let (host, rest) = if let Some(inside) = place.strip_prefix('[') {
        let (address, rest) = inside.split_once(']')?;
        let address: Ipv6Addr = address.parse().ok()?;
        if address.to_ipv4_mapped().is_some() {
            return None;
        }
        (format!("[{address}]"), rest)
    } else {
        let (host, rest) = place.split_at(place.find(':').unwrap_or(place.len()));
        let is_letter = |one: u8| one.is_ascii_alphanumeric() || b".-_".contains(&one);
        if host.is_empty() || !host.bytes().all(is_letter) {
            return None;
        }
        let last = host.strip_suffix('.').unwrap_or(host).rsplit('.').next()?;
        let is_number = last.bytes().all(|one| one.is_ascii_digit())
            || (last.strip_prefix("0x"))
                .is_some_and(|rest| rest.bytes().all(|one| one.is_ascii_hexdigit()));
        if is_number && host.parse::<Ipv4Addr>().is_err() {
            return None;
        }
        (host.to_owned(), rest)
    };
    if rest.is_empty() {
        return Some(format!("{scheme}://{host}"));
    }
    let port = (rest.strip_prefix(':')).filter(|port| port.bytes().all(|one| one.is_ascii_digit()));
    let port: u16 = port?.parse().ok()?;
    Some(if port == own {
        format!("{scheme}://{host}")
    } else {
        format!("{scheme}://{host}:{port}")
    })
}

/// Without the password, which would end in the output of a test.
impl std::fmt::Debug for HttpCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpCredentials")
            .field("username", &self.username)
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

/// The device of a [`Context`].
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    /// How many pixels of the screen make one of CSS.
    pub scale: f64,
    /// Whether it is a phone or a tablet, which reads the page's `viewport`.
    pub is_mobile: bool,
    /// Whether it has a touch screen.
    pub has_touch: bool,
}

impl Default for Device {
    fn default() -> Self {
        Self {
            scale: 1.0,
            is_mobile: false,
            has_touch: false,
        }
    }
}

/// What tells Chrome the size and the kind of the screen, as Playwright does.
pub(super) fn metrics((width, height): (u32, u32), device: &Device) -> Value {
    let (angle, kind) = match (device.is_mobile, width > height) {
        (true, true) => (90, "landscapePrimary"),
        (true, false) => (0, "portraitPrimary"),
        _ => (0, "landscapePrimary"),
    };
    json!({
        "width": width, "height": height, "screenWidth": width, "screenHeight": height,
        "deviceScaleFactor": device.scale, "mobile": device.is_mobile,
        "screenOrientation": { "angle": angle, "type": kind },
    })
}

/// What a page can ask of the browser about itself, read from its name.
fn about(agent: &str, is_mobile: bool) -> Value {
    let after = |mark: &str, separator: char| {
        let rest = &agent[agent.find(mark)? + mark.len()..];
        let is_part = |letter: char| letter.is_ascii_digit() || letter == separator;
        let version: String = rest.chars().take_while(|letter| is_part(*letter)).collect();
        let version = version.trim_end_matches(separator).to_owned();
        (!version.is_empty()).then_some(version)
    };
    let windows = || {
        let rest = &agent[agent.find("Windows")? + 7..];
        let rest = rest.trim_start_matches(|letter: char| !letter.is_ascii_digit());
        let version: String = (rest.chars())
            .take_while(|letter| letter.is_ascii_digit() || *letter == '.')
            .collect();
        (!version.is_empty()).then_some(version)
    };
    let (platform, version, architecture) = if let Some(version) = after("Android ", '.') {
        ("Android", version, "arm")
    } else if let Some(version) = after("iPhone OS ", '_').or_else(|| after("iPad; CPU OS ", '_')) {
        ("iOS", version, "arm")
    } else if let Some(version) = after("Mac OS X ", '_') {
        (
            "macOS",
            version,
            if agent.contains("Intel") {
                "x86"
            } else {
                "arm"
            },
        )
    } else if let Some(version) = windows() {
        ("Windows", version, "x86")
    } else if agent.to_lowercase().contains("linux") {
        ("Linux", String::new(), "x86")
    } else {
        ("Windows", String::new(), "x86")
    };
    let architecture = if agent.contains("ARM") {
        "arm"
    } else {
        architecture
    };
    json!({
        "mobile": is_mobile, "model": "", "architecture": architecture, "platform": platform,
        "platformVersion": version,
    })
}

impl Default for ContextOptions {
    fn default() -> Self {
        Self {
            viewport: (1280, 720),
            timeout: Duration::from_secs(30),
            assertion_timeout: Duration::from_secs(5),
            steady: true,
            proxy: None,
            follows_network: false,
            device: None,
            locale: None,
            timezone: None,
            color_scheme: None,
            user_agent: None,
            geolocation: None,
            permissions: Vec::new(),
            http_credentials: Vec::new(),
        }
    }
}

impl ContextOptions {
    /// What sets the device, the language and the like in a tab.
    fn commands(&self) -> Vec<(&'static str, Value)> {
        let mut commands = Vec::new();
        if self.follows_network {
            commands.push(("Network.enable", json!({})));
        }
        if self.device.as_ref().is_some_and(|device| device.has_touch) {
            commands.push((
                "Emulation.setTouchEmulationEnabled",
                json!({ "enabled": true }),
            ));
        }
        if self.user_agent.is_some() || self.locale.is_some() {
            let mut named = json!({ "userAgent": self.user_agent.as_deref().unwrap_or_default() });
            if let Some(locale) = &self.locale {
                named["acceptLanguage"] = json!(locale);
            }
            if let Some(agent) = self.user_agent.as_deref().filter(|agent| !agent.is_empty()) {
                let is_mobile = self.device.as_ref().is_some_and(|device| device.is_mobile);
                named["userAgentMetadata"] = about(agent, is_mobile);
            }
            commands.push(("Emulation.setUserAgentOverride", named));
        }
        if let Some(locale) = &self.locale {
            commands.push(("Emulation.setLocaleOverride", json!({ "locale": locale })));
        }
        if let Some(zone) = &self.timezone {
            commands.push((
                "Emulation.setTimezoneOverride",
                json!({ "timezoneId": zone }),
            ));
        }
        if let Some((latitude, longitude)) = self.geolocation {
            commands.push((
                "Emulation.setGeolocationOverride",
                json!({ "latitude": latitude, "longitude": longitude, "accuracy": 0 }),
            ));
        }
        if let Some(scheme) = &self.color_scheme {
            let features = json!([
                { "name": "prefers-color-scheme", "value": scheme },
                { "name": "prefers-reduced-motion", "value": "no-preference" },
                { "name": "forced-colors", "value": "none" },
                { "name": "prefers-contrast", "value": "no-preference" },
            ]);
            commands.push((
                "Emulation.setEmulatedMedia",
                json!({ "media": "", "features": features }),
            ));
        }
        if !self.http_credentials.is_empty() {
            // The driver lets each request go on: see `Chrome::receive`.
            commands.push(("Fetch.enable", json!({ "handleAuthRequests": true })));
        }
        commands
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
    /// The answer to disposing of it, until somebody waits for it.
    answer: Mutex<Option<oneshot::Receiver<Result<Value, Error>>>>,
}

/// Why the steps of a context that was closed are errors.
pub(super) const DROPPED: &str = "its context was dropped";

impl Isolated {
    /// Dispose of it, once. Nobody has to wait for the answer: the next test has a context of its own.
    fn dispose(&self) {
        if !self.is_disposed.swap(true, Ordering::Relaxed) {
            let id = json!({ "browserContextId": self.id });
            let answer = (self.browser.chrome).begin(None, "Target.disposeBrowserContext", id);
            *self.kept() = Some(answer);
        }
    }

    fn kept(&self) -> MutexGuard<'_, Option<oneshot::Receiver<Result<Value, Error>>>> {
        self.answer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Dispose of it, and wait until the browser did.
    async fn disposed(&self) -> Result<(), Error> {
        self.dispose();
        let answer = self.kept().take();
        match answer {
            Some(answer) => limited("closing a context", received(answer))
                .await
                .map(drop),
            None => Ok(()),
        }
    }

    /// An error once it is closed. A tab that crashed or closed itself doesn't end its context.
    fn check(&self) -> Result<(), Error> {
        if self.is_disposed.load(Ordering::Relaxed) {
            return Err(Error::Closed(DROPPED.into()));
        }
        Ok(())
    }

    /// What Chrome answered. When it refuses a command because the context went meanwhile, that is the error.
    fn answered<T>(&self, answer: Result<T, Error>) -> Result<T, Error> {
        if matches!(answer, Err(Error::Protocol { .. })) {
            self.check()?;
        }
        answer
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
        let credentials = (options.http_credentials.iter())
            .map(HttpCredentials::checked)
            .collect::<Result<_, _>>()?;
        let chrome = Arc::clone(&browser.chrome);
        let created = chrome
            .make(
                None,
                "Target.createBrowserContext",
                options.proxy.as_ref().map_or_else(
                    || json!({}),
                    // Chrome leaves local hosts out unless told otherwise.
                    |proxy| json!({ "proxyServer": proxy, "proxyBypassList": "<-loopback>" }),
                ),
                |chrome, _, made| {
                    let context = json!({ "browserContextId": made["browserContextId"] });
                    drop(chrome.send(None, "Target.disposeBrowserContext", context));
                },
            )
            .await?;
        // From here on it goes if anything fails, or if nobody waits for it any more.
        let isolated = Isolated {
            browser: browser.clone(),
            id: text(&created, "browserContextId"),
            is_disposed: AtomicBool::new(false),
            answer: Mutex::default(),
        };
        let target = open_tab(&chrome, &isolated.id).await?;
        let session = attach(&chrome, &target).await?;
        let tab = Arc::new(Tab::new(&target, chrome.is_blood));
        tab.state().credentials = credentials;
        tab.family.add(&session, &tab);
        chrome.add_tab(&session, Arc::clone(&tab));
        tab.state().keep(Arc::new(Setting {
            method: "Page.setFontFamilies",
            params: json!({ "fontFamilies": fonts() }),
        }));

        let window = chrome
            .ask("Browser.getWindowForTarget", json!({ "targetId": target }))
            .await?;
        let window = window["windowId"].clone();
        let set_up = set_up_commands(chrome.script(), &window, &options)
            .map(|(method, params)| chrome.send(Some(&session), method, params));
        for done in set_up {
            done.await?;
        }
        let mut commands = options.commands();
        // Blood Browser says only there that a page didn't load.
        if chrome.is_blood && !options.follows_network {
            commands.push(("Network.enable", json!({})));
        }
        for (method, params) in commands {
            let kept = params.clone();
            tab.state().keep(Arc::new(Setting {
                method,
                params: kept,
            }));
            chrome.send(Some(&session), method, params).await?;
        }
        if !options.permissions.is_empty() {
            let granted =
                json!({ "browserContextId": isolated.id, "permissions": options.permissions });
            chrome.ask("Browser.grantPermissions", granted).await?;
        }
        Ok(Self {
            page: Page::new(browser, session, isolated.id.clone(), window, tab, options),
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
        self.page.closed();
        self.isolated.dispose();
    }

    /// The same, and wait until the browser did it. After that the page asks nothing more of its server.
    pub async fn close_and_wait(self) -> Result<(), Error> {
        self.page.closed();
        self.isolated.disposed().await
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
        let setting = Arc::new(Setting {
            method: "Page.addScriptToEvaluateOnNewDocument",
            params: json!({ "source": script }),
        });
        let limit = self.page.timeout();
        tokio::time::timeout(limit + page::MARGIN, self.set_everywhere(&setting))
            .await
            .map_err(|_| page::late(setting.method, limit))?
    }

    /// Set something once in each tab. One that opens meanwhile has the settings that its opener kept by then, and
    /// is there to be found if those were without this one.
    async fn set_everywhere(&self, setting: &Arc<Setting>) -> Result<(), Error> {
        let own = self.page.tab();
        let lacks = |tab: &Tab| {
            let state = tab.state();
            !(state.settings.iter()).any(|kept| Arc::ptr_eq(kept, setting))
        };
        let mut is_set = false;
        loop {
            let tabs = own.family.tabs().into_iter();
            let Some((session, tab)) = tabs.into_iter().find(|(_, tab)| lacks(tab)) else {
                break;
            };
            let set = match tab.check() {
                Ok(()) => tab.answered(self.chrome().set(&session, &tab, setting).await),
                closed => closed,
            };
            match set {
                Ok(()) => is_set = true,
                // For a tab that it opened and that isn't in the list yet.
                Err(Error::Closed(_)) => tab.state().keep(Arc::clone(setting)),
                failed => return failed,
            }
        }
        if is_set { Ok(()) } else { own.check() }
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
        self.storage("Storage.setCookies", self.written(cookies)?)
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
        let origins = self.page.tab().family.origins();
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
        let cookies = self.written(&state.cookies)?;
        match self.page.clear_cache().await {
            // The context may go on in other tabs.
            Err(Error::Closed(_)) => {
                let page = Blank::open(self).await?;
                page.call("Network.clearBrowserCache", json!({})).await?;
            }
            cleared => cleared?,
        }
        if self.chrome().is_blood && !self.page.is_closed() {
            // It has no command for these, and only the tab that registered them knows of them.
            let forget = "navigator.serviceWorker?.getRegistrations().then(all => Promise.all(all.map(one => one.unregister()))).then(() => 1)";
            self.page.evaluate(forget, None).await?;
        }
        self.clear_cookies().await?;
        if !state.cookies.is_empty() {
            self.storage("Storage.setCookies", cookies).await?;
        }
        let given = state.local_storage.iter().map(|(origin, _)| origin.clone());
        let mut origins = self.page.tab().family.origins();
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
                let types = if self.chrome().is_blood {
                    "indexeddb,cache_storage"
                } else {
                    "indexeddb,service_workers,cache_storage,file_systems"
                };
                page.call(
                    "Storage.clearDataForOrigin",
                    json!({ "origin": origin, "storageTypes": types }),
                )
                .await?;
            }
        }
        self.page.tab().family.set_origins(given.collect());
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

    fn written(&self, cookies: &[Cookie]) -> Result<Value, Error> {
        // Chrome refuses these by itself, and Blood Browser says nothing.
        let is_wrong =
            |text: &str| text.contains(|letter: char| letter == ';' || letter.is_control());
        let mut all = cookies.iter().filter(|_| self.chrome().is_blood);
        if let Some(wrong) = all.find(|cookie| is_wrong(&cookie.name) || is_wrong(&cookie.value)) {
            return Err(Error::Script(format!(
                "the cookie {:?} has letters that no cookie can have",
                wrong.name
            )));
        }
        written(cookies)
    }

    const fn chrome(&self) -> &Arc<Chrome> {
        &self.isolated.browser.chrome
    }

    async fn storage(&self, method: &'static str, mut params: Value) -> Result<Value, Error> {
        self.isolated.check()?;
        params["browserContextId"] = json!(self.isolated.id);
        let answer = self.chrome().ask(method, params).await;
        self.isolated.answered(answer)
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
        context.isolated.check()?;
        let target = open_tab(chrome, &context.isolated.id).await;
        let target = context.isolated.answered(target)?;
        // From here on dropping it closes the tab.
        let mut blank = Self {
            context,
            tab: Arc::new(Tab::blank(&target)),
            target,
            session: String::new(),
        };
        let session = attach(chrome, &blank.target).await;
        blank.session = context.isolated.answered(session)?;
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
        let isolated = &self.context.isolated;
        isolated.check()?;
        let answer = self
            .context
            .chrome()
            .send(Some(&self.session), method, params);
        isolated.answered(limited(method, answer).await)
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
    let target = chrome
        .make(None, "Target.createTarget", target, |chrome, _, made| {
            let target = json!({ "targetId": made["targetId"] });
            drop(chrome.send(None, "Target.closeTarget", target));
        })
        .await?;
    Ok(text(&target, "targetId"))
}

/// What every tab gets first, whoever opened it.
pub(super) fn set_up_commands(
    script: &str,
    window: &Value,
    options: &ContextOptions,
) -> [(&'static str, Value); 10] {
    let device = options.device.clone().unwrap_or_default();
    let [bounds, metrics] = page::size(window, options.viewport, &device);
    [
        ("Page.enable", json!({})),
        ("Page.setLifecycleEventsEnabled", json!({ "enabled": true })),
        ("Runtime.enable", json!({})),
        ("Log.enable", json!({})),
        ("Target.setAutoAttach", children()),
        (
            "Page.addScriptToEvaluateOnNewDocument",
            // Not in the empty document, which few tests use: see `Page::world`.
            json!({ "source": script, "worldName": WORLD }),
        ),
        ("Page.setFontFamilies", json!({ "fontFamilies": fonts() })),
        (
            "Emulation.setFocusEmulationEnabled",
            json!({ "enabled": true }),
        ),
        bounds,
        metrics,
    ]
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

#[cfg(test)]
mod tests {
    use super::written_origin;

    #[test]
    fn an_origin_is_written_as_chrome_does() {
        for (given, written) in [
            ("http://example.org", "http://example.org"),
            ("HTTPS://Example.org:443/", "https://example.org"),
            ("http://example.org:443", "http://example.org:443"),
            ("http://127.0.0.1:8000", "http://127.0.0.1:8000"),
            ("http://[0:0::1]:8080", "http://[::1]:8080"),
            ("http://my_app.test:080", "http://my_app.test"),
        ] {
            assert_eq!(written_origin(given).as_deref(), Some(written), "{given}");
        }
        for given in [
            "http://127.1",
            "http://256.1.1.1",
            "http://010.0.0.1",
            "http://0x7f.1",
            "http://example.0x1",
            "http://[::ffff:1.2.3.4]",
            "http://[::1",
            "http://[::1]8",
            "http://a b",
            "http://example.org:",
            "http://example.org:+80",
            "http://example.org:99999",
            "http://example.org//",
            "http://a.\u{f1}.org",
        ] {
            assert_eq!(written_origin(given), None, "{given}");
        }
    }
}
