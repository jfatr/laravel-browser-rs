# What the direct engine covers

Every operation that `laravel-testing-rs` asks of the browser, from `migration/browser-ops.rs`,
`src/browser.rs`, `src/browser_probe.rs`, `src/download.rs`, `migration/browser-accessibility.rs` and
what `migration/browser-ops.php` generates.

- **Covered**: the prototype does it and `tests/engines.rs` compares it with Playwright.
- **Easy**: a protocol command or a few lines in the page, on what is already here.
- **Hard**: needs a part this engine doesn't have, and the reason.

## `migration/browser-ops.rs`

| Operation | State | Reason |
|---|---|---|
| `browser_value`, `browser_string`, `browser_trim`, `browser_trim_cells`, `browser_split_list`, `browser_digit_count`, `browser_option_label`, `browser_script_subset` | Covered | They only change values and touch no browser |
| `browser_frontend_path`, `browser_route_segment`, `browser_invalid_frontend_path`, `browser_explicit` | Covered | They only read strings |
| `browser_script`, `browser_script_until`, `browser_poll_script` | Covered | `Page::evaluate`. A date, a cycle or a DOM node comes back as JSON gives it, not as Playwright does: easy to add |
| `until_held!`, `hold!`, `hold_eq!`, `hold_ne!` | Easy | `until_held!` downcasts Playwright's `Error` and would read `direct::Error` |
| `browser_check_document` | Covered | Console messages and uncaught errors, in order and complete once a page has loaded |
| `browser_capture` | Easy | The window, the whole page and one element are covered. Missing: hiding the caret, stopping animations and the CSS scale on a denser screen |
| `browser_timezone` | Easy | The same `Emulation.setTimezoneOverride` |
| `browser_select` | Covered | By value or label, one or several, waiting for late options |
| `browser_fields`, `browser_field`, `browser_click` | Easy | The order id, name, text is one more operation of `page.js` instead of two round trips |
| `browser_text_probe`, `browser_wait_text` | Covered | `assert_see` goes on by itself in the next document |
| `browser_first_number` | Covered | `text` with `nth=0` |

## `src/browser.rs` and `src/browser_probe.rs`

| Operation | State | Reason |
|---|---|---|
| `assert_visibility` | Covered | Also waits while two elements match |
| `assert_enabled`, `expect_enabled` | Covered | |
| `first_visible`, `first_enabled`, `sample_visible`, `sample_enabled`, `sample_count` | Covered | `nth=0`; one answer from one document, so the checks against a navigation in between aren't needed |
| `poll_visibility`, `wait_until_gone`, `optional_visibility` | Easy | `assert_visibility` waits in the page already, with the time limit of the context: these need one for each call. Their interval would be ignored |
| `locator_count`, `field_locator`, `locator_visible` | Covered, but for `field_locator` (easy, as `browser_fields`) | |
| `goto_frontend` | Covered | Waits for `load` |
| `goto_frontend_with_options` | Easy | `commit` and `DOMContentLoaded` are events the tab already receives; `networkIdle` too, as Chrome counts it |

## What the generated tests call beyond that

| Operation | State | Reason |
|---|---|---|
| `click`, `press`, `fill`, `type`, `keys`, `check`, `uncheck`, `radio`, `select`, `clear`, `append` | Covered | |
| `typeSlowly` | Covered without its delay (easy) | |
| Click with a button, modifiers, position, count or force; `rightClick`, `doubleClick`, `hover`, `focus` | Easy | Fields of the same mouse events |
| `withKeyDown` | Easy | The page would remember the keys that are down |
| `drag` | Easy for mouse events, hard for HTML drag and drop | Chrome hands a native drag to the browser: `Input.setInterceptDrags` and replaying it |
| `assertSee`, `assertDontSee`, `assertPathIs`, `assertVisible`, `assertMissing`, `assertCount`, `assertValue`, `assertChecked`, `assertEnabled`, `assertScript` | Covered | |
| Other URL, attribute, source, title and link assertions | Easy | They read what `text`, `attribute`, `url` and `evaluate` give |
| `resize`, `offline`, dark mode, locale, user agent, geolocation, touch | Easy | One `Emulation` or `Network` command each |
| Extra headers, HTTP credentials, the proxy of `Browse::connect_case` | Easy | `Network.setExtraHTTPHeaders`, `Fetch`, and `proxyServer` of `Target.createBrowserContext` |
| `back`, `forward` | Easy | `Page.navigateToHistoryEntry` |
| Cookies | Covered | |
| `add_init_script`, `add_style_tag`, `set_content` | Easy | |
| Dialogs | Dismissed as Playwright does; answering them is easy | |
| Uploads (`attach`, `setInputFiles`) | Easy | `DOM.setFileInputFiles`; the element has to cross from the page to the protocol as a handle, which nothing here does yet |
| Downloads | Hard | `Browser.setDownloadBehavior` for each context, following the events by identifier, keeping the file and deleting it: a folder and a lifetime to manage |
| Frames (`withinFrame`) | Hard | Everything here follows one frame. Each frame needs its own world and lifecycle, points added up through its parents, and a frame of another site is another session (`Target.setAutoAttach`) |
| Tabs that the page opens | Hard | The same work as frames of another site, plus which one is the current page |
| Accessibility (axe) | Easy | `evaluate` runs axe already; it needs `networkIdle` first |
| `getByRole` with every role and the whole name computation | Hard | `press` has the common sources of a name. Playwright's own implementation is thousands of lines and follows the specification |
| Selectors beyond the list in `src/direct/page.rs` | Hard | `:has()` with Playwright's syntax, `:near()`, `>> internal:...`, regular expressions with every flag, CSS that crosses shadow roots. They fail with an error here, never silently |
| Service workers | Hard | They are targets of their own, live across tabs of a context and answer requests before the network does |
| Screenshot comparison (`assertScreenshotMatches`) | Easy for the comparison, hard to match existing images | The comparison isn't the driver's. Images taken by Playwright differ in caret, animations and scale until those are the same |
| JavaScript coverage (`src/coverage.rs`) | Easy | `Profiler` commands over the same session, but it is written against Playwright's types |
| Traces and videos | Hard | Playwright's trace is a format with a viewer of its own |
| Sharing one Chromium between processes (`SharedChromium`) | Hard | A pipe has one owner. It needs a small server, or one Chrome for each process |
| Firefox and WebKit | Hard | Neither speaks this protocol: Firefox needs WebDriver BiDi and WebKit needs Playwright's own build |
| Windows | Hard | Its pipes need handles that Rust passes only with unsafe code |
