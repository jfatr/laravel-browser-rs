# What the direct engine covers

Every operation that `laravel-testing-rs` asks of the browser, from `migration/browser-ops.rs`,
`src/browser.rs`, `src/browser_probe.rs`, `src/download.rs`, `migration/browser-accessibility.rs` and
what `migration/browser-ops.php` generates.

- **Covered**: the prototype does it and `tests/engines.rs` or `tests/engines_apart.rs` compares it with Playwright.
- **Checked**: the prototype does it, and a test of its own checks it: Playwright has nothing to compare it with.
- **Easy**: a protocol command or a few lines in the page, on what is already here.
- **Hard**: needs a part this engine doesn't have, and the reason.

## `migration/browser-ops.rs`

| Operation | State | Reason |
|---|---|---|
| `browser_value`, `browser_string`, `browser_trim`, `browser_trim_cells`, `browser_split_list`, `browser_digit_count`, `browser_option_label`, `browser_script_subset` | Covered | They only change values and touch no browser |
| `browser_frontend_path`, `browser_route_segment`, `browser_invalid_frontend_path`, `browser_explicit` | Covered | They only read strings |
| `browser_script`, `browser_script_until`, `browser_poll_script` | Covered | `Page::evaluate` gives the value that playwright-rs gives, dates, nodes and cycles included |
| `until_held!`, `hold!`, `hold_eq!`, `hold_ne!` | Easy | `until_held!` downcasts Playwright's `Error` and would read `direct::Error` |
| `browser_check_document` | Covered | Console messages and uncaught errors, in order and complete once a page has loaded, those of its workers and of frames in another process too |
| `browser_capture` | Covered | `Page::still_screenshot`: no caret, animations at their end and one pixel for each of CSS. Documents in frames keep their animations |
| `browser_timezone` | Covered | `Page::set_timezone` |
| `browser_select` | Covered | By value or label, one or several, waiting for late options |
| `browser_fields`, `browser_field`, `browser_click` | Checked | `Page::field` gives the selector: by id, else by name, else by the whole text |
| `browser_text_probe`, `browser_wait_text` | Covered | `assert_see` goes on by itself in the next document |
| `browser_first_number` | Covered | `text` with `nth=0` |

## `src/browser.rs` and `src/browser_probe.rs`

| Operation | State | Reason |
|---|---|---|
| `assert_visibility` | Covered | Also waits while two elements match |
| `assert_enabled`, `expect_enabled` | Covered | |
| `first_visible`, `first_enabled`, `sample_visible`, `sample_enabled`, `sample_count` | Covered | `nth=0`; one answer from one document, so the checks against a navigation in between aren't needed |
| `poll_visibility`, `wait_until_gone`, `optional_visibility` | Covered | laravel-testing-rs repeats `is_visible`, with the limit and the interval of each call |
| `locator_count`, `field_locator`, `locator_visible` | Covered | |
| `goto_frontend` | Covered | Waits for `load` |
| `goto_frontend_with_options` | Covered | `Page::goto_until`, with network idle as Chrome counts it, or as Playwright does with `ContextOptions::follows_network` |

## What the generated tests call beyond that

| Operation | State | Reason |
|---|---|---|
| `click`, `press`, `fill`, `type`, `keys`, `check`, `uncheck`, `radio`, `select`, `clear`, `append` | Covered | |
| `typeSlowly` | Covered | |
| Click with a button, modifiers, count or force; `rightClick`, `doubleClick`, `hover`, `focus` | Covered | `Page::click_with`. The position, delay, trial and time limit of a click are easy |
| `withKeyDown` | Covered | `Page::hold_key` and `release_key`. The keys that are down change every later step, as in Playwright |
| `drag` | Covered | `Page::drag`: with the pointer, and with a native drag that Chrome hands over (`Input.setInterceptDrags`) |
| `assertSee`, `assertDontSee`, `assertPathIs`, `assertVisible`, `assertMissing`, `assertCount`, `assertValue`, `assertChecked`, `assertEnabled`, `assertScript` | Covered | |
| Other URL, attribute, source, title and link assertions | Covered | They read what `text`, `attribute`, `url` and `evaluate` give |
| `resize`, `offline`, the time zone | Covered | |
| Dark mode, locale, user agent, geolocation, touch, the device | Covered | `ContextOptions`, with the commands that Playwright sends. Tabs that the page opens have it when `Page::popup` waits for them |
| The proxy of `Browse::connect_case` | Covered | `ContextOptions::proxy`, with `CaseProxy` |
| Extra headers | Covered | `Page::set_extra_headers`, for workers and frames in another process too |
| Cookies and local storage of a context, saved and given to another | Covered | `Context::storage_state` and `set_storage_state` |
| HTTP credentials | Covered | `ContextOptions::http_credentials`, one or several, each for an origin or for all. They answer a 401 and not a proxy, and wrong ones leave the page that the server refuses with, as in Playwright. Each request of such a context waits for the driver (`Fetch`) |
| `back`, `forward` | Covered | |
| `waitForSelector`, `waitForFunction`, `waitForURL`, the title and the source of the document | Covered | `Page::wait_for`, `wait_for_function`, `wait_for_url`, `title`, `content` |
| The value of a script with its types: `undefined`, dates, `NaN` | Covered | `Page::evaluate_typed` |
| Cookies | Covered | |
| `add_init_script` of a page and of a context | Covered | `Page::add_init_script`, `Context::add_init_script`. They run in the order they were added, where Playwright runs the context's first |
| `scroll_into_view_if_needed`, `bounding_box`, `wait_for_element_state` | Covered | `Page::scroll_into_view`, `bounding_box` and `wait_for_state`, on the first element that matches at that moment, as playwright-rs does |
| Picture of an element | Covered | `Page::screenshot_element`, the same bytes as Playwright's |
| `add_style_tag`, `set_content` | Covered | `Page::add_style_tag`, with rules, a URL or a file, and an error when the page can't load it or its policy refuses it. `Page::set_content` waits for `load`, and the window, the URL and the origin stay |
| Dialogs | Covered | `Page::answer_dialog` accepts, dismisses or writes in the one that a step opens, and gives its message; `Page::dialogs` lists all. One that no step expects is dismissed, as in Playwright. A text for an `alert` or a `confirm` is an error, where Playwright drops it and accepts |
| Uploads (`attach`, `setInputFiles`) | Covered | `Page::set_input_files`: one, several or none, to hidden and disabled inputs and by a label. The events and the types of the usual extensions are Playwright's. A text field is an error, where Playwright does nothing and goes on. Folders (`webkitdirectory`) are missing, as in playwright-rs |
| Downloads | Checked | `Page::download`: the name and the content of the file that a step downloads, also from a tab that the step opens |
| Frames (`withinFrame`) | Covered | `Page::frame`, and `Frame::frame` for one inside of another: steps, reads, assertions and scripts, in frames of another site too, whether they share the process of the page or have their own. A frame that never stops moving can't be clicked in, a turned one neither, and two that match are an error where Playwright counts in the first. Pictures of their elements, `wait_for_function`, `wait_for_url` and going elsewhere are missing in a frame |
| Tabs that the page opens | Covered | `Page::popup` runs a step and gives the tab that comes, with the options of the context and what was set in the page before its first request, `Page::close` and `is_closed`. What is set in the page later doesn't reach it. A tab that opens during any other step is nobody's, as before |
| Accessibility (axe) | Covered | `Page::evaluate_everywhere` puts the script in the page and its frames. A frame of another process is an error |
| `getByRole`, `getByText`, `getByLabel`, `getByTestId`, `getByAltText`, `getByTitle`, `getByPlaceholder`, `filter`, `and`, `or` | Covered | As the selectors that Playwright writes for them, `internal:role=` and the like |
| CSS with `:has()`, `:has-text()`, `:text()`, `:text-is()`, `:text-matches()`, `:visible`, `:nth-match()`, `:is()`, `:not()`, `:scope`, and across shadow roots | Covered | `selectors.js`, loaded into a document when a step needs it. `page.js` finds `#id`, `.class`, `tag` and `[name="x"]` by itself |
| `:near()`, `:above()` and the like, `:light()`, `*` to capture a part, `internal:describe=` | Easy | They fail with an error here, never silently |
| `internal:control=enter-frame` | Covered | In the selectors of every step but pictures. `any-frame` is an error |
| Service workers and shared workers | Hard | They are targets of their own, live across tabs of a context and answer requests before the network does |
| Screenshot comparison (`assertScreenshotMatches`) | Easy for the comparison, hard to match existing images | The comparison isn't the driver's. Images taken by Playwright differ in caret, animations and scale until those are the same |
| JavaScript coverage (`src/coverage.rs`) | Easy | `Profiler` commands over the same session, but it is written against Playwright's types |
| Traces and videos | Hard | Playwright's trace is a format with a viewer of its own |
| Sharing one Chromium between processes (`SharedChromium`) | Hard | A pipe has one owner. It needs a small server, or one Chrome for each process |
| Firefox and WebKit | Hard | Neither speaks this protocol: Firefox needs WebDriver BiDi and WebKit needs Playwright's own build |
| Windows | Hard | Its pipes need handles that Rust passes only with unsafe code |
