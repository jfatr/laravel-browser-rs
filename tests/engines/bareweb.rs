//! The smallest adapter that runs the scenarios on bareweb, over its JSON-RPC on standard input and
//! output. It has the names of `direct::Page`, so that `Tab` calls either.
//!
//! What bareweb has no way to do or to tell fails with `unsupported`, instead of a guess that could pass:
//! keys, whether an element is visible, and cookies. Its clicks are events that its host sends to a node,
//! wherever the node is, and its timers run only while a command waits for them.
use std::io::{BufRead as _, BufReader, Write as _};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Failure, Kind, Limits, Step};

/// Finds elements for the few forms of selector that the scenarios use.
const FIND: &str = r#"(() => {
  const clean = text => text.trim().replace(/\s+/g, ' ').toLowerCase();
  const unquoted = text => /^".*"$/.test(text) ? text.slice(1, -1) : text;
  const all = scope => [...scope.querySelectorAll('*')].filter(node => !['SCRIPT', 'STYLE', 'HEAD', 'TITLE'].includes(node.tagName));
  const has = (node, text) => clean(node.textContent).includes(clean(text));
  globalThis.__find = selector => selector.split('>>').reduce((scopes, part) => scopes.flatMap(scope => {
    part = part.trim();
    if (part.startsWith('named=')) {
      const name = part.slice(6);
      return [...scope.querySelectorAll('button, a')].filter(node => has(node, name) || clean(node.getAttribute('aria-label') ?? '').includes(clean(name)));
    }
    if (part.startsWith('text=')) {
      const text = unquoted(part.slice(5));
      return all(scope).filter(node => has(node, text) && !all(node).some(child => has(child, text)));
    }
    const [, css, text] = /^(.*?)(?::has-text\((.*)\))?$/.exec(part);
    if (/^[a-z-]+=|:(text|visible)/.test(css)) throw new Error('unsupported selector ' + part);
    return [...scope.querySelectorAll(css)].filter(node => text === undefined || has(node, unquoted(text)));
  }), [document]);
  return 1;
})()"#;

struct Pipes {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

/// One bareweb process: it has no contexts, so each test needs one of its own.
pub struct Bareweb {
    pipes: Mutex<Pipes>,
    limits: Limits,
    errors: Mutex<Vec<String>>,
}

pub fn unsupported<T>(what: &str) -> Step<T> {
    Err(failure(
        Kind::Other,
        &format!("unsupported by bareweb: {what}"),
    ))
}

fn failure(kind: Kind, message: &str) -> Failure {
    Failure {
        kind,
        message: message.to_owned(),
    }
}

impl Bareweb {
    /// Run `ENGINES_BAREWEB`, the command that starts it.
    pub fn start(limits: Limits) -> Self {
        let command = std::env::var("ENGINES_BAREWEB").expect("ENGINES_BAREWEB");
        let mut words = command.split_whitespace();
        let mut child = Command::new(words.next().unwrap())
            .args(words)
            .args([
                "--headless",
                "--agent",
                "--profile",
                "compat",
                "--viewport",
                "1280x720",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("bareweb didn't start");
        let pipes = Pipes {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
        };
        Self {
            pipes: Mutex::new(pipes),
            limits,
            errors: Mutex::default(),
        }
    }

    fn call(&self, method: &str, params: Value) -> Step<Value> {
        let mut pipes = self.pipes.lock().unwrap();
        let gone = |_| failure(Kind::Other, "bareweb quit");
        writeln!(
            pipes.input,
            "{}",
            json!({ "method": method, "params": params })
        )
        .map_err(gone)?;
        let mut line = String::new();
        pipes.output.read_line(&mut line).map_err(gone)?;
        let mut reply: Value = serde_json::from_str(&line)
            .map_err(|_| failure(Kind::Other, &format!("bareweb said {line:?}")))?;
        if reply["ok"] == true {
            return Ok(reply["result"].take());
        }
        let error = &reply["error"];
        let kind = match error["code"].as_str() {
            Some("network_error") => Kind::Navigation,
            Some("js_error" | "js_timeout") => Kind::Script,
            _ => Kind::Element,
        };
        Err(failure(kind, error["message"].as_str().unwrap_or_default()))
    }

    /// The value of an expression that has one at once.
    fn read(&self, expression: &str) -> Step<Value> {
        let found = "typeof __find === 'undefined' && ";
        let code = format!("{found}{FIND}; JSON.stringify([{expression}])");
        let reply = self.call("eval", json!({ "code": code }))?;
        let mut value: Value = serde_json::from_str(reply["result"].as_str().unwrap_or_default())
            .map_err(|_| failure(Kind::Script, "no value"))?;
        Ok(value[0].take())
    }

    /// Let the page's timers run until `ready` gives something.
    fn wait<T>(
        &self,
        limit: Duration,
        kind: Kind,
        mut ready: impl FnMut() -> Step<Option<T>>,
    ) -> Step<T> {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(value) = ready()? {
                return Ok(value);
            }
            if Instant::now() >= deadline {
                return Err(failure(kind, "the time ran out"));
            }
            let waited = Instant::now();
            self.call("wait_timers", json!({ "ms": 10 }))?;
            // It comes back at once when the page has no timer.
            std::thread::sleep(Duration::from_millis(5).saturating_sub(waited.elapsed()));
        }
    }

    /// Wait for the one element, and mark it for bareweb's own commands, which take only CSS.
    fn mark(&self, selector: &str) -> Step<&'static str> {
        self.wait(self.limits.action, Kind::Timeout, || {
            let found = self.read(&format!("__find({}).length", Value::from(selector)))?;
            match found.as_u64() {
                Some(0) => Ok(None),
                Some(1) => Ok(Some(())),
                _ => Err(failure(Kind::Strict, "more than one element")),
            }
        })?;
        self.read(&format!(
            "(document.querySelectorAll('[data-aimed]').forEach(node => node.removeAttribute('data-aimed')), __find({})[0].setAttribute('data-aimed', ''), 1)",
            Value::from(selector)
        ))?;
        Ok("[data-aimed]")
    }

    fn property(&self, selector: &str, expression: &str) -> Step<Value> {
        self.mark(selector)?;
        self.read(&format!(
            "(node => {expression})(document.querySelector('[data-aimed]'))"
        ))
    }

    fn expect(&self, expression: &str) -> Step {
        self.wait(self.limits.assertion, Kind::Assertion, || {
            Ok((self.read(expression)? == true).then_some(()))
        })
    }

    pub async fn goto(&self, url: &str) -> Step {
        self.call("navigate", json!({ "url": url })).map(drop)
    }

    pub async fn click(&self, selector: &str) -> Step {
        let marked = self.mark(selector)?;
        match self.call("click", json!({ "selector": marked })) {
            // What a listener of the page threw.
            Err(error) if error.kind == Kind::Script => {
                let thrown = error.message.trim_start_matches("JS error: ");
                self.errors.lock().unwrap().push(thrown.to_owned());
                Ok(())
            }
            result => result.map(drop),
        }
    }

    pub async fn press(&self, text: &str) -> Step {
        self.click(&format!("named={text}")).await
    }

    pub async fn fill(&self, selector: &str, value: &str) -> Step {
        let marked = self.mark(selector)?;
        self.call("fill", json!({ "selector": marked, "value": value }))
            .map(drop)
    }

    pub async fn type_text(&self, _: &str, _: &str) -> Step {
        unsupported("typing")
    }

    pub async fn press_key(&self, _: &str, _: &str) -> Step {
        unsupported("keys")
    }

    pub async fn select(&self, selector: &str, choices: &[&str]) -> Step<Vec<String>> {
        let value = self.property(
            selector,
            &format!(
                "[...node.querySelectorAll('option')].filter(option => [option.getAttribute('value'), option.textContent].includes({})).map(option => option.getAttribute('value') ?? option.textContent)[0]",
                Value::from(choices[0])
            ),
        )?;
        let value = value
            .as_str()
            .ok_or_else(|| failure(Kind::Timeout, "no such option"))?;
        self.call(
            "fill",
            json!({ "selector": "[data-aimed]", "value": value }),
        )?;
        Ok(vec![value.to_owned()])
    }

    pub async fn check(&self, selector: &str) -> Step {
        self.set_checked(selector, true).await
    }

    pub async fn uncheck(&self, selector: &str) -> Step {
        self.set_checked(selector, false).await
    }

    async fn set_checked(&self, selector: &str, wanted: bool) -> Step {
        if self.is_checked(selector).await? != wanted {
            self.click(selector).await?;
        }
        if self.is_checked(selector).await? == wanted {
            return Ok(());
        }
        Err(failure(Kind::Element, "did not change its state"))
    }

    pub async fn text(&self, selector: &str) -> Step<String> {
        Ok(string(self.property(selector, "node.innerText")?))
    }

    pub async fn value(&self, selector: &str) -> Step<String> {
        Ok(string(self.property(selector, "node.value")?))
    }

    pub async fn attribute(&self, selector: &str, name: &str) -> Step<Option<String>> {
        let value = self.property(
            selector,
            &format!("node.getAttribute({})", Value::from(name)),
        )?;
        Ok(value.as_str().map(str::to_owned))
    }

    pub async fn is_checked(&self, selector: &str) -> Step<bool> {
        Ok(self.property(selector, "node.checked")? == true)
    }

    pub async fn is_visible(&self, _: &str) -> Step<bool> {
        unsupported("whether an element is visible")
    }

    pub async fn assert_visibility(&self, _: &str, _: bool) -> Step {
        unsupported("whether an element is visible")
    }

    pub async fn count(&self, selector: &str) -> Step<usize> {
        let count = self.read(&format!("__find({}).length", Value::from(selector)))?;
        Ok(count.as_u64().unwrap_or_default() as usize)
    }

    pub async fn assert_count(&self, selector: &str, count: usize) -> Step {
        self.expect(&format!(
            "__find({}).length === {count}",
            Value::from(selector)
        ))
    }

    pub async fn assert_enabled(&self, selector: &str, enabled: bool) -> Step {
        self.mark(selector)?;
        self.expect(&format!(
            "document.querySelector('[data-aimed]').disabled === {}",
            !enabled
        ))
    }

    /// The text of its snapshot, which leaves out what its styles hide. An element's `innerText` doesn't.
    fn shown(&self) -> Step<String> {
        let text = string(self.call("extract_text", json!({}))?["text"].take());
        Ok(text.split_whitespace().collect::<Vec<_>>().join(" "))
    }

    pub async fn assert_text(&self, selector: &str, text: &str) -> Step {
        if selector != "body" {
            self.mark(selector)?;
            return self.expect(&format!(
                "document.querySelector('[data-aimed]').innerText.includes({})",
                Value::from(text)
            ));
        }
        self.wait(self.limits.assertion, Kind::Assertion, || {
            Ok(self.shown()?.contains(text).then_some(()))
        })
    }

    pub async fn assert_dont_see(&self, text: &str) -> Step {
        self.wait(self.limits.assertion, Kind::Assertion, || {
            Ok((!self.shown()?.contains(text)).then_some(()))
        })
    }

    pub async fn assert_path(&self, path: &str) -> Step {
        self.expect(&format!("location.pathname === {}", Value::from(path)))
    }

    pub async fn evaluate(&self, script: &str, _: Option<&Value>) -> Step<Value> {
        self.call("eval", json!({ "code": format!(
            "globalThis.__value = null; Promise.resolve(({script})).then(value => __value = {{ value }}, error => __value = {{ error: String(error) }}); 1"
        ) }))?;
        let mut answer = self.wait(self.limits.action, Kind::Timeout, || {
            Ok(Some(self.read("__value")?).filter(|value| !value.is_null()))
        })?;
        match answer["error"].as_str() {
            Some(error) => Err(failure(Kind::Script, error)),
            None => Ok(answer["value"].take()),
        }
    }

    pub fn url(&self) -> String {
        self.read("location.href").map(string).unwrap_or_default()
    }

    /// Of the page that is open: bareweb forgets those of the one before.
    pub fn console_messages(&self) -> Vec<(String, String)> {
        let logs = self.call("console", json!({})).unwrap_or_default();
        let logs = logs["logs"].as_array().cloned().unwrap_or_default();
        logs.into_iter()
            .map(string)
            .map(|line| {
                let (kind, text) = line.split_once(' ').unwrap_or(("", &line));
                (
                    kind.trim_matches(['[', ']', ':']).to_owned(),
                    text.to_owned(),
                )
            })
            .collect()
    }

    pub fn page_errors(&self) -> Vec<String> {
        self.errors.lock().unwrap().clone()
    }

    pub async fn screenshot_element(&self, _: &str) -> Step<Vec<u8>> {
        unsupported("the picture of an element")
    }

    pub async fn screenshot(&self, _: bool) -> Step<Vec<u8>> {
        static LAST: AtomicUsize = AtomicUsize::new(0);
        let number = LAST.fetch_add(1, Ordering::Relaxed);
        let path = format!("/dev/shm/bareweb-{}-{number}.png", std::process::id());
        self.call("screenshot", json!({ "path": path }))?;
        let image = std::fs::read(&path).map_err(|error| failure(Kind::Other, &error.to_string()));
        let _ = std::fs::remove_file(path);
        image
    }

    pub async fn cookies(&self) -> Step<Vec<(String, String)>> {
        unsupported("reading cookies")
    }
}

impl Drop for Bareweb {
    fn drop(&mut self) {
        let pipes = self.pipes.get_mut().unwrap();
        let _ = writeln!(pipes.input, "{{\"method\":\"quit\"}}");
        let _ = pipes.child.wait();
    }
}

fn string(value: Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}
