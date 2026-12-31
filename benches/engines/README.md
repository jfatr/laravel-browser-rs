# Playwright against a direct engine

`laravel_browser::direct` (feature `direct-chrome`) starts Chrome with `--remote-debugging-pipe` and
speaks the DevTools protocol from the test process, without Node. These are its figures against the
crate's Playwright engine. [COVERAGE.md](COVERAGE.md) lists what it can't do.

## Setup

- 4 virtual cores, 16 GB, Linux x86-64, a cloud machine that did nothing else. Release builds, Rust 1.100.1.
- Chrome 159.0.8154.112, the same binary and the same switches for every engine. Playwright 1.65.1
  expects 159.0.8154.6, so its browser folder led to this binary. playwright-rs 0.21.1, Node 22.24.0.
- Pages of `tests/fixtures/engines/router.php` on PHP 8.4.23's own server with 6 processes, shared by all.
- Pest 5.4.0 with Pest Browser 5.3.0. It repeats the same scenarios, but with its own assertions, a window of
  1728 x 1117 at twice the density and its start-up in PHP: a reference, not the same work.
- 12 scenarios, 3 times each with 1 worker (36 tests) and 6 times with 4 (72 tests). 10 rounds after one to
  warm up, and another engine begins each round. Medians, with the quartiles in parentheses.

`+prewarm` opens the next test's context in the background while a test runs. `page-waits` replaces the
polling of text assertions with one wait inside the page. `unsteady` clicks without waiting until the
element stays in place for two frames.

## Same headless shell

1 worker, 36 tests:

| engine | first page, ms | per test, ms | whole process, ms | CPU, ms | peak memory, MiB |
|---|---|---|---|---|---|
| playwright | 279 | 131.4 | 5171 (5110-5253) | 5876 | 341 |
| playwright-page-waits | 281 | 130.5 | 5133 (4809-5202) | 5844 | |
| playwright+prewarm | 284 | 114.0 | 4540 (4297-4587) | 5799 | 351 |
| playwright-page-waits+prewarm | 280 | 111.1 | 4421 (4277-4502) | 5561 | |
| direct | 61 | 102.5 | 3835 (3764-3963) | 3395 | 207 |
| direct+prewarm | 60 | 83.9 | 3178 (3131-3297) | 3262 | 220 |
| direct-unsteady | 60 | 60.9 | 2348 (2239-2423) | 3177 | |
| direct-unsteady+prewarm | 61 | 43.4 | 1725 (1667-1785) | 3058 | |
| pest | | | 7923 (7712-8020) | 7236 | 414 |

4 workers, 72 tests:

| engine | first page, ms | suite per test, ms | whole process, ms | CPU, ms | peak memory, MiB |
|---|---|---|---|---|---|
| playwright | 282 | 47.2 | 3831 (3654-3902) | 9908 | 397 |
| playwright-page-waits | 283 | 46.3 | 3764 (3662-3855) | 9823 | |
| playwright+prewarm | 285 | 45.5 | 3714 (3609-3778) | 10060 | 449 |
| playwright-page-waits+prewarm | 288 | 44.8 | 3662 (3563-3726) | 10041 | |
| direct | 64 | 32.9 | 2529 (2481-2601) | 6042 | 250 |
| direct+prewarm | 64 | 30.9 | 2387 (2291-2445) | 6245 | 294 |
| direct-unsteady | 65 | 25.1 | 1977 (1875-2075) | 5728 | |
| direct-unsteady+prewarm | 64 | 24.3 | 1905 (1874-2016) | 6011 | |
| pest | | | 7543 (7401-7654) | 14313 | 810 |

Memory is proportional (PSS), sampled every 50 ms in 5 rounds of its own, for the runner, Node and Chrome
together. With Playwright, Node is 122 MiB of it.

## Whole Chromium instead of the headless shell

| engine | workers | first page, ms | whole process, ms | CPU, ms |
|---|---|---|---|---|
| playwright | 1 | 362 | 7133 (7004-7212) | 13183 |
| direct | 1 | 145 | 5692 (5618-5903) | 10397 |
| playwright | 4 | 365 | 8814 (8610-9277) | 26896 |
| direct | 4 | 140 | 7119 (7022-7596) | 22120 |

The browser matters more than the driver: the whole Chromium costs 38 % more time than the headless shell
with 1 worker under Playwright, and more than twice as much with 4.

## Less memory for Chrome

[Bloodwright](https://github.com/raihankhan-rk/bloodwright) starts Chrome with options for less memory. The direct engine
lacked two, measured one at a time on 29 December 2026: 4 virtual cores, 16 GB, headless shell and Chromium
159.0.8154, another one first in each round. Medians, with the quartiles in parentheses. Time and CPU of the headless
shell are of 12 rounds, its memory of 8, and Chromium's figures all come from 6 rounds with the memory sampled.
Memory is the peak of the browser and the tests.

| browser | workers | options | process, ms | CPU, ms | PSS, MiB | RSS, MiB |
|---|---|---|---|---|---|---|
| headless shell | 1 | before | 4928 (4788-5053) | 5437 | 201 (200-202) | 449 |
| headless shell | 1 | network in process | 4834 (4772-4937) | 5227 | 192 (190-193) | 378 |
| headless shell | 4 | before | 3503 (3427-3592) | 8842 | 250 (249-252) | 761 |
| headless shell | 4 | network in process | 3467 (3367-3521) | 8687 | 239 (237-241) | 688 |
| Chromium | 1 | before | 6825 (6710-6928) | 9609 | 315 (315-316) | 794 |
| Chromium | 1 | network in process | 6766 (6680-6873) | 9543 | 299 (298-300) | 688 |
| Chromium | 1 | no omnibox popup | 6772 (6694-6994) | 9583 | 315 (314-316) | 794 |
| Chromium | 4 | before | 7918 (7715-8116) | 19404 | 388 (388-390) | 1196 |
| Chromium | 4 | network in process | 8014 (7811-8361) | 19183 | 379 (373-385) | 1098 |
| Chromium | 4 | no omnibox popup | 8102 (7743-8401) | 19582 | 393 (389-396) | 1206 |

- **The network service in the process of the browser** (`NetworkServiceInProcess2`) stays, on Linux: 9 to 16 MiB less, and
  no change in time beyond the noise. Cookies, their isolation between contexts, a proxy for one context and downloads
  work as before. If that service crashes it now takes Chrome with it, and the tests that were running fail. Before,
  Chrome started another one and went on without the session cookies, so a test was signed out without knowing why.
- **The omnibox popup** stays as it is: turning it off changes nothing here, and the headless shell doesn't have it.

## Where the time goes

Milliseconds per test with 1 worker, from the median time of each kind of step:

| | playwright | direct | direct-unsteady |
|---|---|---|---|
| opening the context | 25.0 | 22.7 | 22.7 |
| loading pages (`goto`) | 10.4 | 8.9 | 8.9 |
| clicks, and what they load | 54.5 | 48.1 | 14.9 |
| checkboxes and radio buttons | 8.3 | 8.0 | 0.6 |
| assertions, waiting included | 16.0 | 8.1 | 7.4 |
| filling, typing, keys, selecting | 11.1 | 2.6 | 2.6 |
| reads, scripts, screenshots | 6.3 | 4.0 | 3.9 |

- **Server**: about 0.25 ms a page and two pages a test, so under 1 ms. These pages are static: a real
  application's own time comes on top for both engines, and makes the percentages above smaller. What stays is
  the difference in milliseconds, about 29 a test and 220 a process with 1 worker.
- **Round trips**: a script that does nothing takes 0.44 ms through Playwright and 0.19 ms directly. A test
  takes 25 commands to Chrome directly, and about 66 by Playwright's own log.
- **Frames**: most of a click is waiting for two animation frames to see that the element stays in place. Both
  engines do. Without it the direct engine saves another 42 ms a test, but clicked a moving button too early in
  100 of 100 runs (see "moves for a while" in `tests/engines/differences.rs`), so it isn't the default.
- **Input**: moving, pressing and releasing the mouse one by one took about 15 ms and together under 1 ms. The
  saving doesn't add up to a frame on every click: Chrome holds the page's timers back after an input, and a
  page that answers with one makes the next assertion wait instead.
- **Contexts**: 23 ms is Chrome starting a process for the page, whoever asks.

## What can be had without leaving Playwright

`+prewarm` keeps each test's context fresh and its own. It saves 12 % with 1 worker and 3 % with 4, where
no core is idle. `NODE_COMPILE_CACHE` set to a folder brings the first page from 265 to 219 ms, once for each
process, with no change of code (20 runs in turns, where the direct engine took 60 ms). Waiting inside the page adds 1 to 3 %, which is within the spread. The direct engine saves
26 % and 34 %, so most of its gain can't be had this way: it is Node's start, memory and CPU time.

## Size and build

The smallest program that clicks a link, release, from nothing:

| | crates | build | binary | stripped |
|---|---|---|---|---|
| playwright-rs | 145 | 41.3 s | 5162 KiB | 3254 KiB |
| `src/direct` | 16 | 6.4 s | 1367 KiB | 1045 KiB |

Playwright also needs its driver, which isn't in those sizes. This crate takes 134.4 s to build and 135.1 s
with the feature. Removing playwright-rs from it would drop 39 of 333 crates, since `laravel-rust` brings the
rest: that build wasn't made, because coverage, `SharedChromium` and `Page` are written on Playwright's types.
One build of each, not medians.

## Behaviour

`tests/engines.rs` runs over 250 pages that make a step wait, miss or fail on both engines. All end the same
but the ones that `DIFFERENT` and `RACES` list with their reason. The ones worth knowing:

- Filling a date field with a text that isn't a date fails here. Playwright 1.65 empties the field and passes.
- Console messages read right after a page loads were missing in 26 of 200 runs through playwright-rs, 4 at a
  time in a debug build, and can come out of order. Here they come on the same pipe before the answer: 0 of 200.
- When an element is covered as the pointer reaches it, both fail, but with Playwright the page's own listeners
  can see the stray click. When it is replaced all the time, they saw two clicks in 11 of 100 runs, and one here.
- Frames fail here with an error.

- Selectors: `selectors.cjs` reads random ones on random pages with Playwright's own script and with ours. 2,710,800
  selectors, of which 332,410 match something, and the role, name and states of 275,196 elements: no difference. The
  direct engine refuses some that Playwright takes, such as a role that doesn't exist, which would match nothing.

## Run it

```shell
cargo test --features direct-chrome --test engines --test direct_chrome
node benches/engines/selectors.cjs <folder of playwright-core>
cargo build --release --features direct-chrome --example engine-bench
python3 benches/engines/measure.py --output figures.json   # Linux, as root for its cgroup
benches/engines/sizes.sh
```

`LARAVEL_BROWSER_CHROME` names the browser of the direct engine and `PLAYWRIGHT_BROWSERS_PATH` the folder of
Playwright's: give both the same binary. `--memory` samples the memory, `--pest <folder>` adds Pest Browser and
`ENGINES_CHANNEL=chromium` makes Playwright start the whole Chromium. The raw figures are in `results/`.

The pipe, waiting inside the page and answering once per step follow the ideas of the native browser driver
proposed for Laravel's Rust framework (MIT, Copyright (c) Laravel Holdings Inc.). No code was copied. Its
author's own figures weren't checked here.
