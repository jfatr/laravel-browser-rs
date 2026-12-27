use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::Error;
use super::chrome::Browser;
use super::page::Page;
use super::tab::{Tab, WORLD};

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
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Cookie {
    /// Its name.
    pub name: String,
    /// Its value.
    pub value: String,
    /// The host it is for.
    pub domain: String,
    /// The path it is for.
    pub path: String,
    /// Whether scripts can't read it.
    pub http_only: bool,
}

/// An isolated session of the browser with one tab. Dropping it closes the tab and forgets its
/// cookies and storage.
#[derive(Debug)]
pub struct Context {
    browser: Browser,
    id: String,
    base_url: String,
    page: Page,
}

impl Context {
    pub(super) async fn open(
        browser: Browser,
        base_url: &str,
        options: ContextOptions,
    ) -> Result<Self, Error> {
        let chrome = Arc::clone(&browser.chrome);
        let created = chrome
            .call(
                None,
                "Target.createBrowserContext",
                options.proxy.as_ref().map_or_else(
                    || json!({}),
                    // Chrome leaves local hosts out unless told otherwise.
                    |proxy| json!({ "proxyServer": proxy, "proxyBypassList": "<-loopback>" }),
                ),
            )
            .await?;
        let id = text(&created, "browserContextId");
        let target = chrome
            .call(
                None,
                "Target.createTarget",
                json!({ "url": "about:blank", "browserContextId": id }),
            )
            .await?;
        // The main frame of a tab has the identifier of its target.
        let target = text(&target, "targetId");
        let session = chrome
            .call(
                None,
                "Target.attachToTarget",
                json!({ "targetId": target, "flatten": true }),
            )
            .await?;
        let session = text(&session, "sessionId");
        let tab = Arc::new(Tab::new(&target));
        chrome.add_tab(&session, Arc::clone(&tab));

        let (width, height) = options.viewport;
        let mut last = None;
        for (method, params) in [
            ("Page.enable", json!({})),
            ("Page.setLifecycleEventsEnabled", json!({ "enabled": true })),
            ("Runtime.enable", json!({})),
            ("Log.enable", json!({})),
            (
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": concat!(include_str!("selectors.js"), include_str!("page.js")), "worldName": WORLD, "runImmediately": true }),
            ),
            ("Page.setFontFamilies", json!({ "fontFamilies": fonts() })),
            (
                "Emulation.setFocusEmulationEnabled",
                json!({ "enabled": true }),
            ),
            (
                "Emulation.setDeviceMetricsOverride",
                json!({ "width": width, "height": height, "deviceScaleFactor": 1, "mobile": false }),
            ),
        ] {
            last = Some(chrome.send(Some(&session), method, params));
        }
        if let Some(last) = last {
            last.await?;
        }
        Ok(Self {
            page: Page::new(browser.clone(), session, tab, options),
            browser,
            id,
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
        let reply = self
            .browser
            .chrome
            .call(
                None,
                "Storage.getCookies",
                json!({ "browserContextId": self.id }),
            )
            .await?;
        Ok(reply["cookies"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|cookie| Cookie {
                name: text(cookie, "name"),
                value: text(cookie, "value"),
                domain: text(cookie, "domain"),
                path: text(cookie, "path"),
                http_only: cookie["httpOnly"] == true,
            })
            .collect())
    }

    /// Set a cookie for the context's own URL.
    pub async fn set_cookie(&self, name: &str, value: &str) -> Result<(), Error> {
        self.browser
            .chrome
            .call(
                None,
                "Storage.setCookies",
                json!({
                    "browserContextId": self.id,
                    "cookies": [{ "name": name, "value": value, "url": self.base_url }],
                }),
            )
            .await
            .map(drop)
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        let chrome = &self.browser.chrome;
        chrome.remove_tab(self.page.session());
        self.page.closed();
        // Nobody waits for the answer: the next test has a context of its own.
        drop(chrome.send(
            None,
            "Target.disposeBrowserContext",
            json!({ "browserContextId": self.id }),
        ));
    }
}

/// The fonts that Playwright gives to the generic families, whose sizes move everything after a text. It
/// sets others for four scripts of Asia on macOS, which aren't here.
fn fonts() -> Value {
    if cfg!(target_os = "macos") {
        return json!({
            "standard": "Times", "fixed": "Courier", "serif": "Times", "sansSerif": "Helvetica",
            "cursive": "Apple Chancery", "fantasy": "Papyrus",
        });
    }
    json!({
        "standard": "Times New Roman", "fixed": "Monospace", "serif": "Times New Roman",
        "sansSerif": "Arial", "cursive": "Comic Sans MS", "fantasy": "Impact",
    })
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}
