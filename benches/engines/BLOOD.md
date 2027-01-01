# Blood Browser as a quick pass

`Browser::launch_blood` starts [Blood Browser](https://github.com/context-dot-dev/blood-browser) instead of Chrome,
over the same pipe. It is for the time while tests are being written: about half the time and a fifth of the CPU of
Chrome. **Chrome decides before a merge.** Blood is days old, nobody has audited it, and a pass on it is never final.

Measured with Blood 0.1.12 (`blood-browser-linux-x64.gz` of its release, checked against `SHA256SUMS`) and Chrome's
headless shell 159.0.8154.112, on 29 December 2026.

## Figures

The pages, the server and the tests of [README.md](README.md): 36 tests with 1 worker and 72 with 4, on 4 virtual
cores with 16 GB. Medians, with the quartiles in parentheses, of 12 rounds after one to warm up. Another browser begins
each round. Memory is proportional (PSS) and comes from 5 rounds of its own. All 12 scenarios pass on each.

| workers | browser | first page, ms | per test, ms | whole process, ms | CPU, ms | peak memory, MiB |
|---|---|---|---|---|---|---|
| 1 | Chrome, before this | 121 | 134.5 | 5163 (5027-5201) | 5725 | |
| 1 | Chrome | 117 | 136.3 | 5209 (4986-5294) | 5670 | 202 |
| 1 | Blood by itself | 45 | 71.2 | 2780 (2753-2809) | 1086 | |
| 1 | Blood | 46 | 72.4 | 2842 (2799-2907) | 1147 | 56 |
| 4 | Chrome, before this | 109 | 46.7 | 3655 (3402-3747) | 9380 | |
| 4 | Chrome | 106 | 45.5 | 3561 (3404-3806) | 9121 | 251 |
| 4 | Blood by itself | 44 | 18.1 | 1484 (1455-1550) | 1858 | |
| 4 | Blood | 44 | 18.4 | 1537 (1493-1585) | 1956 | 85 |

"By itself" is without what the engine does for it, below, which costs 2 to 4% of the time and about 5% of the CPU. The
start of Blood includes the jail it ran in. The headless shell is this machine's own build behind a launcher script, so
compare the rows with each other and not with those of other files.

## What it gets wrong

`tests/blood.rs` runs every case of `tests/engines.rs`, and more, on both. By itself Blood ended 484 of 511 as Chrome
did, in the best of three runs. Four went through where Chrome stopped. One of those isn't wrong: Blood says that the network is quiet
half a second after the last request, and Chrome says it later than the case waits. The other three, and what else the
engine makes up for:

| Blood by itself | What the engine does on Blood |
|---|---|
| **Wrong pass**: a click ignores `clip-path` | Looks at the shape before the click, and waits as on Chrome. It reads `inset`, `circle`, `ellipse` and `polygon` in pixels and percentages. Any other shape, or one that is turned or scaled, fails the step |
| **Wrong pass**: Enter sends a form of several text fields without a submit button | Stops that submission. One that a script asks for goes on |
| **Wrong pass**: takes a cookie with letters that no cookie can have | Refuses it |
| A page that doesn't load leaves the one before, where a test could go on | The URL is the one of Chrome's error page, and every step fails until the tab goes elsewhere |
| A text longer than `maxlength` leaves the field empty | Fills what fits, and fails with letters beyond ASCII |
| A sign or a point typed into a number field deletes what it had | Fails. `fill` works |
| Says that it can compile any script, so statements are taken for an expression | Tries by itself |
| Tells of no document that a step writes, so `set_content` failed | Asks the document itself |
| Names no window for some of the tabs that a page opens, nor the size that it asks for | `Page::popup` fails |
| Meta edits as Control does, on Linux too | Fails, but on macOS |
| Has no command to clear the service workers of an origin, so no session could be restored | Unregisters those of the current page with a script. Those of other origins that the tab showed may stay |

A step that fails for one of these says `run this test on Chrome`. With all that no case is a wrong pass. That is what these
cases show, and not that there are no others.

These differences stay. None lets a wrong test pass in the cases, but one that looks at exactly these can end otherwise:

- Pictures, whose fonts differ. Don't keep one from Blood as the reference.
- The text of a `TypeError` names the callee in another way.
- A field that was filled sends a `change` event more when it loses the focus, and a native drag some more moves.
- To open the same fragment twice in a row leaves one entry of the history, and not two, so going back goes further.
- `autofocus` comes some milliseconds after `load`.
- A `mousemove` that the engine stopped, because something covered the element, isn't sent again when the pointer
  stays where it is.
- A frame isn't scrolled into the window for a step inside of it, so a click on what lies beyond the window runs out of time.
  So does one in a frame that went to another site, and staying in a page that asks before it is left.
- A hover on a page that takes 700 ms to handle a `mousemove` runs out of a limit of one second.

Shadow roots, dialogs on top, a shape that opens while the click waits and the rest of what the engine does are in
`tests/engines/guards.rs`.

## Running it

It is days old and unaudited, so here it ran as a user of its own, with an empty environment, without the home folders,
the clones or `/tmp` in sight, no way to gain privileges and only the loopback network. `LARAVEL_BROWSER_BLOOD` can
name a script that does so. `Page::download` and uploads need it to reach the temporary folder of the tests, as the same
user. Nothing here downloads it and CI doesn't use it.

```shell
export LARAVEL_BROWSER_BLOOD=/path/to/blood-browser
cargo test --features direct-chrome --test blood -- --ignored --nocapture --skip repeat
cargo build --release --features direct-chrome --example engine-bench
python3 benches/engines/measure.py --rounds 12 --only direct blood --output figures.json
```

Run them again before you take another version of Blood. The two first wrong passes are being fixed there, and the engine keeps
its own checks until a release has both.
