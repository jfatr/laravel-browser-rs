# Blood Browser and bareweb in place of Chrome

Can a small new browser run these tests? [Blood Browser](https://github.com/context-dot-dev/blood-browser)
0.1.10 (commit `5be02c6`) and [bareweb](https://github.com/chetanchet/bareweb) 0.1.0 (commit `0f77459`), on
27 December 2026.

- **Blood Browser: partly.** It passes the 12 scenarios with Playwright and with the direct engine. With the direct
  engine it takes about half the time and a fifth of the CPU of Chrome. It answers 189 or 190 of 197 cases as Chrome does. But
  2 cases that must fail pass, it is days old and nobody has audited it. It can go first, not alone.
- **bareweb: no.** It passes 6 of the 12, and 39 of the 81 cases that Chrome stops go through.

## Figures

The setup of [README.md](README.md): the same pages, server, 36 tests with 1 worker and 72 with 4, on another
machine with 4 virtual cores. Medians of 12 rounds after one to warm up, with the quartiles in parentheses.
Another engine begins each round. Memory comes from 5 rounds of its own. All 12 scenarios pass on these four:

| workers | engine | first page, ms | per test, ms | whole process, ms | CPU, ms | peak memory, MiB |
|---|---|---|---|---|---|---|
| 1 | Playwright, Chrome | 642 | 176.5 | 7409 (7229-7555) | 9376 | 357 |
| 1 | Playwright, Blood | 576 | 117.0 | 5016 (4928-5149) | 3701 | 207 |
| 1 | direct, Chrome | 105 | 126.6 | 4816 (4681-4886) | 5342 | 193 |
| 1 | direct, Blood | 29 | 71.0 | 2649 (2620-2675) | 935 | 45 |
| 4 | Playwright, Chrome | 632 | 64.6 | 5542 (5404-5790) | 14592 | 415 |
| 4 | Playwright, Blood | 560 | 29.7 | 2851 (2771-3026) | 5186 | 250 |
| 4 | direct, Chrome | 99 | 42.9 | 3319 (3211-3465) | 8678 | 237 |
| 4 | direct, Blood | 28 | 17.7 | 1356 (1336-1380) | 1583 | 78 |

bareweb passes 6 scenarios: `press_button`, `click_link`, `wrong_password`, `console`, `script` and
`screenshot`. Only those, 6 times each with 1 worker (36 tests) and 12 with 4 (72 tests):

| workers | engine | first page, ms | whole process, ms | CPU, ms | peak memory, MiB |
|---|---|---|---|---|---|
| 1 | Playwright, Chrome | 656 | 5636 (5425-5988) | 8057 | 354 |
| 1 | Playwright, Blood | 593 | 3272 (3174-3408) | 2878 | 203 |
| 1 | direct, Chrome | 114 | 3449 (3378-3834) | 4869 | 194 |
| 1 | direct, Blood | 29 | 1604 (1567-1649) | 745 | 45 |
| 1 | bareweb | 19 | 974 (949-995) | 893 | 20 |
| 4 | Playwright, Chrome | 660 | 4934 (4859-5136) | 12914 | 410 |
| 4 | Playwright, Blood | 582 | 2306 (2223-2359) | 4254 | 243 |
| 4 | direct, Chrome | 111 | 2879 (2802-2973) | 8260 | 237 |
| 4 | direct, Blood | 29 | 861 (840-875) | 1323 | 79 |
| 4 | bareweb | 19 | 516 (494-536) | 1538 | 22 |

bareweb is fast partly because it doesn't do the work: no waiting for a steady element, no look at what covers it.

- **The transport explains none of it**: Chrome over the WebSocket took 4670 ms and over the pipe 4689 with
  1 worker, 3257 and 3225 with 4 (5 rounds, `results/chrome-websocket.json`).
- **Size on disk**: Blood 27.6 MB, one file. bareweb 2.5 MB. Chrome headless shell 282 MiB as installed here,
  and Playwright's Node driver on top with its engine.
- **Chrome** is this machine's own build of the headless shell 159.0.8154.112, behind a launcher script. Compare
  the rows with each other, not with those of README.md. The start of both new browsers includes 16 ms of the
  jail below.
- 480 more tests in a row on each driver with Blood, 4 at a time: none failed.

## Compatibility of Blood Browser

`another_browser` in `tests/engines.rs` runs the scenarios, the 103 cases of `differences.rs` and 94 more of
`more.rs` on Chrome and on the other browser with the same driver, and compares how each ends. Three runs each:

| | scenarios | cases that end as on Chrome | wrong passes |
|---|---|---|---|
| Playwright, `connect_over_cdp` | 12 of 12 | 186 to 189 of 197 | 2 |
| direct engine, WebSocket | 12 of 12 | 189 or 190 of 197 | 2 |

81 of the 197 cases must fail. Nothing in the tests or in the engine was changed to get there. Playwright can
also start it by itself (`launch` with its path), and the direct engine over its pipe, with the same 12 of 12.

What differs, always in the browser and not in the engine or in the tests:

- **Wrong pass: `clip-path` is ignored when a click looks for what is under it.** An element clipped to nothing
  can be clicked, with each of the six shapes tried.
- **Wrong pass: Enter sends a form of two or more text fields without a submit button.** Chrome doesn't.
- Filling a field past its `maxlength` leaves it empty. Chrome keeps what fits.
- Typing `1a2` in a number field leaves `2`. Chrome leaves `12`.
- A link to a server that isn't there leaves the old page. Chrome shows an error page.
- The text of a `TypeError` names the callee in another way.
- Under Playwright, a click on a label that starts with a checkbox lands on its text instead of on the
  checkbox, probably because the fonts differ.

`autofocus` and the script during a navigation end by when things happen, on Chrome too. `hover style` appears
as a wrong pass under Playwright in the raw results and isn't one: Blood shows what the pointer is over, and so
does Chrome with the direct engine. Why Chrome doesn't through playwright-rs wasn't found.

What was checked and is right: what styles hide (layers, nesting, `:has`, container and media queries, animations,
`content-visibility`), what covers (grid, `z-index`, stacking contexts, transforms, sticky, modal dialogs,
pseudo-elements), `pointer-events`, `inert`, trusted events and their order, Tab and focus, form validation and what
a form sends, redirects, history and `<base>`, uncaught errors, and that contexts share no cookies or storage.

### Pages of `laravel-testing-rs`

With Blood where Playwright looks for its headless shell, on Linux with PHP 8.4:

| | Chrome | Blood |
|---|---|---|
| `verify-browser.sh` | passes | passes |
| `verify-browser-operations.sh` (`BrowserOperations.php`, `BrowserPanel.php` and others) | 140 of 140 | 138 of 140 |
| `verify-browser-effects.sh` | passes | passes |
| `verify-browser-page.sh`, 56 rules, 36 of them must fail | 56 | 56, after leaving out two checks |
| `verify-browser-pennant.sh` | needs an application, not run | not run |

- The 2 are the download test. The jail kept the browser from writing in Playwright's folder; in a folder it can
  write to, a download arrived whole. The test itself wasn't seen to pass.
- The checks that stop at a wrong size: pictures at density 2 came out as 1720 x 1160 instead of 860 x 580. The same
  steps in a small script gave the right size, so the cause isn't known.
- The two checks left out: a script loaded twice isn't reported as coming from the cache, and the clipboard isn't
  shared between contexts, which the fixture uses as its control.

### Pages of current front ends

`tests/fixtures/stack` builds three pages with Vite 8: Vue 3.5 with its router and Pinia, React 19 with Headless
UI, and Alpine 3, all with Tailwind 4. 18 checks, 4 of which must fail, end the same on Chrome and on Blood with both
drivers. A page of Livewire 4 on Laravel 13 (validation, an event, `wire:confirm`, a live search) also ended the same
through Playwright; it isn't kept here. Pictures aren't the same: another default font, and no focus ring on a menu.

### With the engine as it was a day later

The figures above are of the direct engine of pull request 14. It then got selectors, uploads, sessions and more
(17, 18 and 19), and the cases of `differences.rs` grew, so everything ran once more:

- Both browsers pass the same scenarios: 12 on Blood with either driver, 6 on bareweb.
- Of 234 cases, 222 end as on Chrome with the direct engine and 213 with Playwright, 3 of these pictures that never match.
  The wrong passes on Blood are the same 2. bareweb has 40.
- `still_screenshot` failed on Blood with "Iterator is not an object" and works since the engine changed again later that
  day. The cause wasn't found. On that last engine 226 of 238 cases end as on Chrome with the direct engine, with the same
  2 wrong passes. The times weren't taken again.
- The gain stays: 4395 ms on Chrome and 2553 on Blood with 1 worker, 3049 and 1393 with 4 (direct engine, 5 rounds,
  `results/blood-later-engine.json`).

## bareweb

Its source has no DevTools protocol, so `tests/engines/bareweb.rs` speaks its JSON-RPC. What is missing is basic,
so the adapter stops there:

- **Clicks look at nothing.** They are events sent to a node: hidden, covered, disabled, inert, moving or off
  the page, it takes them. That makes most of the 39 wrong passes.
- **No way to know whether an element is visible**: no `getBoundingClientRect`, `getComputedStyle` or `elementFromPoint`.
  There is no grid, nor absolute, fixed or sticky positioning. `innerText` includes hidden text.
- **No keys**, and no trusted events (`isTrusted` doesn't exist).
- **Scripts can't navigate**: assigning `location.href` does nothing, and `history.pushState` doesn't change the address.
- **Timers run only while a command waits for them.**
- **No contexts**: each test needs a process of its own. Cookies can be cleared but not read.
- Common parts of the DOM are missing (`insertAdjacentHTML`, `MutationObserver`, the value of a `<select>`). None of the
  14 checks of the Vue, React and Alpine pages that must pass does.

Scenarios that fail: `form` (the value of a `<select>`), `list` (visibility), `late` (`insertAdjacentHTML`), `login`
(cookies), `keyboard` (keys) and `redirect` (navigation by a script).

## What they could be for

- **Blood as a fast first pass, Chrome for the rest.** While someone edits, the direct engine on Blood gives an answer
  in about half the time and with a quarter to a third of the memory. The guarantee it needs:
  - A failure on Blood counts only when Chrome fails too, so run that test again there.
  - A pass on Blood is never final. Nothing in it tells a wrong pass from a right one, so Chrome runs every test before
    a merge.
  - Tests with pictures, `clip-path`, `maxlength` or Enter in a form go to Chrome at once.
  - Its version is pinned with its checksum, and `another_browser` runs again before each change of it. It had
    three releases on the day of this comparison.
- **Many workers on small machines**: 78 MiB with 4 workers instead of 237.
- **A second opinion** on whether a test leans on something only Chrome does.
- **bareweb**: checking the text and links of pages without scripts, where a test over HTTP needs no browser at all.

## Ideas for the direct engine

- **A page ready from the start.** Blood starts a spare process at once and gives it to the first page, which
  probably helps its 29 ms. `+prewarm` does it between tests: the same could begin with the browser.
- **Processes used again.** Blood gives a cleaned process to the next context, up to 64 times, and throws it away when a
  check of its state fails. Chrome takes 23 ms to start one for each context.
- **Time on demand.** bareweb runs a page's timers when asked. `Emulation.setVirtualTimePolicy` could do so in Chrome and
  save real waiting, at the risk of hiding races that users meet.
- **What an action caused.** Blood has commands to mark an action and collect what followed. Chrome doesn't, but
  waiting for that instead of for frames is the part of a click worth attacking.
- **One Chrome for several processes.** A pipe has one owner. With `Browser::connect` several test processes can use
  one browser. Not tried here.

## How they were run

Neither is audited, so both ran as a user of their own with an empty environment, without the home folders, the
clones or `/tmp` in sight, no way to gain privileges, and only the loopback network.

- **Blood**: GitHub's releases weren't reachable from the machine, and building needs about 17 GB of memory and a
  compiler from a third repository. The program came from the npm package that its repository names and publishes,
  without install scripts. `npm audit signatures` verified its signature and that the repository's own workflow built
  it from commit `5be02c6`, the one whose source was read.
- **bareweb**: built from source without network. It uses no crates.

```shell
export ENGINES_CDP="blood-browser serve --cdp --port=0 --no-first-page"   # any command that prints a ws:// address
ENGINES_OTHER=direct-cdp cargo test --features direct-websocket --test engines another_browser -- --ignored --nocapture
ENGINES_OTHER=playwright-cdp cargo test --features direct-websocket --test engines another_browser -- --ignored --nocapture
ENGINES_OTHER=bareweb ENGINES_BAREWEB=bareweb cargo test --features direct-websocket --test engines another_browser -- --ignored --nocapture

cargo build --release --features direct-websocket --example engine-bench
python3 benches/engines/measure.py --rounds 12 --only playwright direct playwright-cdp direct-cdp --cdp "$ENGINES_CDP" --output figures.json
```

`ENGINES_STACK=http://127.0.0.1:4173` adds the pages of `tests/fixtures/stack`, once `npm ci`, `npm run build` and
`npm run serve -- --port 4173` serve them. The raw figures and the outcome of each case are in `results/`.
