# laravel-browser-rs

Browser tests for [Laravel for Rust](https://github.com/laravel/rust-framework) that drive a
separate frontend, such as a Next.js app, against the test's own application: the rows it wrote
in its transaction, its fakes and its clock.

```rust
use std::sync::LazyLock;
use laravel::testing::prelude::*;
use laravel_browser::{BrowsesFrontend, Frontend};

static FRONTEND: LazyLock<Frontend> = LazyLock::new(|| {
    Frontend::new("../frontend", 3101)
        .next_prebuilt()
        .backend_url_env("NEXT_BACKEND_URL")
        .ready_path("/api/health")
});

#[laravel::test]
async fn users_sign_up_through_the_frontend(app: Application) -> laravel::Result<()> {
    let mail = laravel::mail::fake();

    let browser = app.browse(&FRONTEND).await;
    let page = browser.visit("/sign-up").await;
    page.fill("#email", "taylor@laravel.com").await;
    page.press("Create account").await;
    page.assert_path("/dashboard").await;

    assert_eq!(User::query().count().await?, 1);
    Ok(())
}
```

## How it works

- Each test serves its application on a free port with `TestServer`. That port is its
  lane.
- The browser opens the frontend on `<subdomain>-w<port>.localhost:<frontend port>`, in a
  browser context of the test's own.
- The frontend's backend URL points at one bridge (`127.0.0.1:9899` by default). The bridge
  reads the lane from the `x-laravel-lane` header, or from the lane host in `x-forwarded-host`,
  `Referer` or `Origin`, and forwards the request to that test's server.
- On Unix every test process listens on the bridge port at once (`SO_REUSEPORT`), so the bridge
  keeps answering when one of them exits; only requests that process had already accepted are
  cut. Elsewhere one process listens at a time, and another takes the port over within 200 ms of
  it exiting. The processes sharing a bridge or frontend port coordinate through files in the
  temporary directory, so they must run as the same user with the same `TMPDIR`. Frontends that share a bridge port must find the lane the
  same way (`route_by`).
- One frontend serves every test, including tests that `cargo test` runs at the same time. The
  first test starts it, detached and reused by later runs while it answers with the same
  configuration. A server this crate didn't start on that port fails the test, unless the
  frontend has no `command`. While the command starts, the first server answering on the port is
  taken for it, so keep the port free.
- On Unix the frontend stops by itself five minutes after the last test process that used it
  ends, or 30 seconds after when the `CI` variable is set. Change it with
  `.idle_timeout(Duration::from_secs(600))`. Elsewhere it runs until you stop it.
- The browser is Chromium through [playwright-rs](https://github.com/padamson/playwright-rust),
  launched once per process. Actions and assertions wait as Playwright's do.

## Setup

Install the browser once, and in CI before the tests:

```shell
cargo run --example install-browsers
```

Register `BrowserServiceProvider` in the application the tests create. It hands the test server
what the application reports while serving a request, including in the tasks the request starts,
so the test fails on an error the browser's request hit even when the page looked fine. Work a
request starts with `laravel::task::background` isn't awaited: an error it reports after the
test server stopped doesn't fail the test. Register it like this:

```rust
use laravel_browser::BrowserServiceProvider;

Application::configure()
    .with_providers(|providers| {
        providers.add(BrowserServiceProvider);
    })
```

The provider puts `MarkServedRequests` first in the global middleware. If the application
prepends its own global middleware, put it back in front, or what tasks those middleware start
and streamed responses they return report isn't checked:

```rust
.with_middleware(|middleware, _| {
    middleware
        .prepend(ResolveTenant)
        .remove::<MarkServedRequests>()
        .prepend(MarkServedRequests);
})
```

An application that serves its own pages (`Frontend::new(".", 9899)` with no `command`) is
opened on the lane host through the bridge. The bridge tells it that host in `X-Forwarded-Host`
and `X-Forwarded-Proto`, and the test server gives it the client's address, so trust the local
proxy in the tests' application and the URLs and redirects it builds, `Redirect::back()`
included, lead back to the browser:

```rust
.with_middleware(|middleware, _| {
    middleware.trust_proxies(["127.0.0.1"]);
})
```

The test server runs every request to the end, even one the browser drops when it navigates, so
a query cut halfway can't close the test's connection.

If the database server itself closes that connection during a test, `refresh_database` opens
another one without the rows the test wrote. A query outside a transaction then succeeds on it and
nothing is reported, so the page can show data that's missing those rows.

Add it as a dev-dependency; the library is imported as `laravel_browser`. It works with
`laravel-rust` 0.5:

```toml
[dev-dependencies]
laravel-browser-rs = "0.3"
```

## Prebuilt Next.js

Build your frontend before using `.next_prebuilt()`. The helper starts the
local Next.js CLI with Node on loopback. The app must support `next start`
and use the default `.next` directory. Keep the backend URL in a runtime
server variable. Public values and static routes can be fixed at build time.

For the bundled Next.js and NextAuth fixture, run:

```shell
npm ci --prefix tests/fixtures/next
npm run build --prefix tests/fixtures/next
LARAVEL_BROWSER_NEXT_MODE=start cargo test --locked --test next
```

Repeat the last line to reuse the server on port 3210. Each test still gets
a fresh browser context and its own backend. Stop the old frontend before
rebuilding. Across runs a changed `.next/BUILD_ID` prevents reuse of an old
server. Use a unique build ID per build. The helper does not detect source
changes before a rebuild.

For development, `cargo test --locked --test next` keeps using `next dev`
on port 3192. With a custom frontend, use `.command(...)` for other servers
or output layouts.

## Run the suites on PostgreSQL

The suites that use a database run on SQLite. To run them on PostgreSQL, name an existing database;
the tests run in numbered copies of it:

```shell
LARAVEL_BROWSER_TEST_DATABASE_URL=postgres://postgres@127.0.0.1/laravel_browser \
    cargo test --locked --test server --test browser --test press --test bridge_ports --test next
```

## Run the same browser scenario against PHP and Rust

Use `Browse::connect(base_url).await` to open an isolated context against a running
HTTP(S) server. The caller owns the server. No frontend bridge is required.

With Chromium installed, run either backend or both:

```shell
cargo test --locked --test parity php::
cargo test --locked --test parity rust::
cargo test --locked --test parity
```

By default the PHP tests launch PHP CLI on a loopback port and the Rust tests
start a Laravel Rust test server. Set `PHP_BASE_URL` or `RUST_BASE_URL` to use
an existing instance serving the same fixture routes. The two scenarios check
a button click and navigation to `/about`.

## Local test server pools

Use `Browse::connect_case(&base_url, &case_id).await` when a local fixture expects
an `X-Laravel-Test-Case` header for the lifetime of a browser context. The caller
owns the server and must keep the lease active until the last assertion. Each call
opens its own context. Plain `Browse::connect` does not add a case identifier.
Leased contexts require loopback HTTP. A per-context loopback proxy injects
the case header only for the configured origin. Requests through the proxy
to other origins are refused, including redirects. Use trusted local fixtures
without external assets, WebSockets or HTTPS in this mode. Call
`browser.close().await` before releasing the case. Closing the browser does not
wait for requests the server already accepted: before closing, assert what the
test's last write shows (for example with `assert_see`), or have the pool wait
for the case's requests to finish before it resets the case. Plain
`Browse::connect` still accepts HTTP and HTTPS and uses no case proxy.

`Browse::normalize_url` validates an HTTP(S) base URL without starting a browser.
Run `cargo test --locked --test case_context --test parity` with PHP CLI and
Chromium installed to check header separation and both example backends.

## JavaScript coverage for test impact analysis

When `LARAVEL_TIA_JS_COVERAGE_DIR` is set, as `laravel-testing-rs` does while it
records a test impact map, every page saves the JavaScript it ran when its
browser closes. Each page has 60 seconds to do it. A page that fails or takes
longer leaves an `incomplete-*.json` file with the reason.

## Share Chromium across integration binaries

One binary already launches Chromium lazily on its first browser test.
For multiple browser binaries in one invocation, use the example from this
checkout after preparing the prebuilt Next.js fixture above.

```sh
cargo build --locked --example shared-chromium
LARAVEL_BROWSER_NEXT_MODE=start "${CARGO_TARGET_DIR:-target}/debug/examples/shared-chromium" \
    --test next --test parity --test case_context
```

The example launches Chromium up front. It forwards arguments to
`cargo test --locked` and returns failure if the tests fail. The server
listens only on loopback. Each test still uses a new browser context.
For a custom runner, create one `SharedChromium::launch()?`, call
`attach(&mut command)?` on each test command and retain the owner until all
children have finished. Dropping the owner requests shutdown. Use a matching
Playwright driver in the parent and test binaries.

Test processes that run one after another use the same Chromium. When several
are connected at the same time, `SharedChromium` starts another Chromium for
each, up to one per four cores and four in total, and spreads the rest over
those. One Chromium opens contexts and pages mostly on a single thread, so it
can't keep up with several busy processes.

| Processes at once, 8 tests each | One Chromium for all | `SharedChromium` | One Chromium per process |
|---|---|---|---|
| 2 | 44 tests/s | 55 tests/s | 58 tests/s |
| 4 | 32 tests/s | 41 tests/s | 41 tests/s |
| 8 | 27 tests/s | 29 tests/s | 28 tests/s |

These are medians of at least six alternated runs on an 18-core Mac that was
also running other work, so differences of a few tests per second mean nothing.

Share when:

- several browser binaries run one after another, as `cargo test` does. Each
  further binary skips starting Chromium: its first test took about 0.1 s
  instead of 0.3 s;
- a runner starts several test processes at once and the machine has at least
  eight cores.

Keep the normal lazy startup when:

- there is a single browser binary, or the run may be HTTP-only;
- a runner starts several busy processes at once on fewer than eight cores,
  where `SharedChromium` stays at one Chromium. If memory allows, let each
  process launch its own, and measure both.
