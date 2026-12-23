use std::time::Duration;

use serde_json::Value;

use super::agent::Agent;
use super::screen::{By, Element, Frame, Screen, Step};
use super::turn::say;
use super::{ACTION_TIMEOUT, ASSERTION_TIMEOUT, TextPattern, wait};
use crate::driver;

/// What agent-device answers when it couldn't look at the focused field after tapping, which also
/// happens when the tap opened another screen at once.
const UNCERTAIN_TAP: &str = "XCTest recorded a failure while executing tap";
const UNCERTAIN_TAP_TIMEOUT: Duration = Duration::from_secs(5);
/// What it warns of when it couldn't look, but something on the screen changed.
const LANDED_TAP: &str = "treating the tap as landed";

/// An element of the app, or several, found anew on the screen each time it's used. It comes
/// from [`Mobile`](crate::Mobile), and from another locator to look inside it.
///
/// Actions need it to name one element: narrow it with [`with_text`](Self::with_text),
/// [`first`](Self::first), [`last`](Self::last) or [`nth`](Self::nth). Only what's inside the
/// screen is found.
///
/// ```no_run
/// # async fn example(mobile: laravel_browser::Mobile) {
/// let row = mobile.get_by_test_id("invoice-row").with_text("INV-1");
/// row.assert_see("Paid").await;
/// row.get_by_role("button").named("Delete").click().await;
/// row.assert_hidden().await;
/// # }
/// ```
#[derive(Debug, Clone)]
#[must_use = "a locator does nothing until it's used"]
pub struct MobileLocator<'a> {
    agent: &'a Agent,
    steps: Vec<Step>,
    timeout: Option<Duration>,
}

impl<'a> MobileLocator<'a> {
    pub(super) fn new(agent: &'a Agent, by: By) -> Self {
        Self {
            agent,
            steps: vec![Step::Find(by)],
            timeout: None,
        }
    }

    fn then(&self, step: Step) -> Self {
        let mut locator = self.clone();
        locator.steps.push(step);
        locator
    }

    /// What's inside with this `testID`.
    pub fn get_by_test_id(&self, id: impl Into<TextPattern>) -> Self {
        self.then(Step::Find(By::TestId(id.into())))
    }

    /// What's inside with only this text.
    pub fn get_by_text(&self, text: impl Into<TextPattern>) -> Self {
        self.then(Step::Find(By::Text(text.into())))
    }

    /// What's inside with this accessibility label.
    pub fn get_by_label(&self, label: impl Into<TextPattern>) -> Self {
        self.then(Step::Find(By::Label(label.into())))
    }

    /// The fields inside with this placeholder.
    pub fn get_by_placeholder(&self, text: impl Into<TextPattern>) -> Self {
        self.then(Step::Find(By::Placeholder(text.into())))
    }

    /// What's inside with this value, such as the fields with this content.
    pub fn get_by_value(&self, value: impl Into<TextPattern>) -> Self {
        self.then(Step::Find(By::Value(value.into())))
    }

    /// What's inside of this kind, such as `button`, `textbox`, `switch` or `scroll-view`.
    pub fn get_by_role(&self, role: &str) -> Self {
        self.then(Step::Find(By::Role(role.to_owned())))
    }

    /// Those with this accessibility label.
    pub fn named(&self, name: impl Into<TextPattern>) -> Self {
        self.then(Step::Named(name.into()))
    }

    /// Those with only this text, or with something inside that has it.
    pub fn with_text(&self, text: impl Into<TextPattern>) -> Self {
        self.then(Step::WithText(text.into()))
    }

    /// Those that show this text among others, whatever its case, or with something inside that does:
    /// the card of an order by the name of its customer.
    pub fn containing(&self, text: impl Into<TextPattern>) -> Self {
        self.then(Step::Containing(text.into()))
    }

    /// The first of them.
    pub fn first(&self) -> Self {
        self.nth(0)
    }

    /// The last of them.
    pub fn last(&self) -> Self {
        self.then(Step::Last)
    }

    /// The one at `position`, from 0.
    pub fn nth(&self, position: usize) -> Self {
        self.then(Step::Nth(position))
    }

    /// Wait up to `timeout` instead of ten seconds for an action and five for an assertion. The
    /// first reading of the screen isn't counted, as it can take longer than the rest. An action
    /// needs a second one, to know that the element is still.
    pub const fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Tap it.
    ///
    /// On iOS the driver sometimes can't tell whether the tap arrived. When the screen shows that
    /// it probably did, the test goes on and a line on stderr says so.
    ///
    /// # Panics
    ///
    /// Panics when there isn't one, still and uncovered, in time.
    pub async fn click(&self) -> &Self {
        self.act("click", "press", None).await
    }

    /// Type `value` into this field, replacing its content.
    ///
    /// # Panics
    ///
    /// Panics when there isn't one, still and uncovered, in time.
    pub async fn fill(&self, value: &str) -> &Self {
        self.act("fill", "fill", Some(value)).await
    }

    /// Empty this field.
    ///
    /// # Panics
    ///
    /// Panics when there isn't one, still and uncovered, in time.
    pub async fn clear(&self) -> &Self {
        self.fill("").await
    }

    /// Tap this field and type `text` after its content, key by key; `\u{8}` deletes backwards.
    ///
    /// # Panics
    ///
    /// Panics when there isn't one, still and uncovered, in time.
    pub async fn type_text(&self, text: &str) -> &Self {
        self.click().await;
        let agent = self.agent.clone();
        let typed = text.to_owned();
        let result = driver::run_while_awaited(async move { agent.type_text(&typed).await }).await;
        self.expect("type_text", result);
        self
    }

    /// Its text, or its content if it's a field.
    ///
    /// # Panics
    ///
    /// Panics when there isn't one in time.
    pub async fn text(&self) -> String {
        self.read("text", |element| element.text().to_owned()).await
    }

    /// Where it is on the screen.
    ///
    /// # Panics
    ///
    /// Panics when there isn't one in time.
    pub async fn frame(&self) -> Frame {
        self.read("frame", |element| element.frame).await
    }

    /// Whether the screen shows it now. It waits only while the app isn't in front or its screen
    /// can't be read whole.
    ///
    /// On iOS, behind a window of the system, such as the offer to save a password, only what that
    /// window shows is visible: so a test can ask which of the two came. On Android such a window,
    /// as a permission dialog, is another program in front of the app: ask first for something it
    /// shows, as asking for what is of the app waits until it leaves.
    ///
    /// # Panics
    ///
    /// Panics when the app's screen can't be read in time.
    pub async fn is_visible(&self) -> bool {
        self.wait_for("is_visible", ASSERTION_TIMEOUT, |screen, steps| {
            let visible = !screen.find_all(steps)?.is_empty();
            if !visible && !screen.is_covered() {
                screen.whole()?;
            }
            Ok(visible)
        })
        .await
    }

    /// How many there are now on the screen. It waits only while the app isn't in front or its
    /// screen can't be read whole.
    ///
    /// # Panics
    ///
    /// Panics when the app's screen can't be read in time.
    pub async fn count(&self) -> usize {
        self.wait_for("count", ASSERTION_TIMEOUT, |screen, steps| {
            screen.whole()?;
            Ok(screen.find_all(steps)?.len())
        })
        .await
    }

    /// Wait until the screen shows it.
    ///
    /// # Panics
    ///
    /// Panics when it doesn't in time, or shows several.
    pub async fn assert_visible(&self) -> &Self {
        self.assert("assert_visible", |_, _| Ok(())).await
    }

    /// Wait until the screen shows none.
    ///
    /// # Panics
    ///
    /// Panics when it still does after that time.
    pub async fn assert_hidden(&self) -> &Self {
        self.until_count("assert_hidden", 0).await
    }

    /// Wait until the screen shows this many.
    ///
    /// # Panics
    ///
    /// Panics when it doesn't in time.
    pub async fn assert_count(&self, count: usize) -> &Self {
        self.until_count("assert_count", count).await
    }

    /// Wait until it's enabled.
    ///
    /// # Panics
    ///
    /// Panics when it isn't in time.
    pub async fn assert_enabled(&self) -> &Self {
        self.assert("assert_enabled", |_, element| {
            check(element.enabled, || "it's disabled".to_owned())
        })
        .await
    }

    /// Wait until it's disabled.
    ///
    /// # Panics
    ///
    /// Panics when it isn't in time.
    pub async fn assert_disabled(&self) -> &Self {
        self.assert("assert_disabled", |_, element| {
            check(!element.enabled, || "it's enabled".to_owned())
        })
        .await
    }

    /// Wait until it's selected, such as a tab.
    ///
    /// # Panics
    ///
    /// Panics when it isn't in time.
    pub async fn assert_selected(&self) -> &Self {
        self.assert("assert_selected", |_, element| {
            check(element.selected, || "it isn't selected".to_owned())
        })
        .await
    }

    /// Wait until this is its whole text, or its content if it's a field.
    ///
    /// # Panics
    ///
    /// Panics when it isn't in time.
    pub async fn assert_text(&self, text: impl Into<TextPattern>) -> &Self {
        let text = text.into();
        self.assert("assert_text", move |_, element| {
            check(text.is(element.text()), || {
                format!("it has {:?}, not {text}", element.text())
            })
        })
        .await
    }

    /// Wait until it shows `text`, itself or in what's inside.
    ///
    /// # Panics
    ///
    /// Panics when it doesn't in time.
    pub async fn assert_see(&self, text: impl Into<TextPattern>) -> &Self {
        let text = text.into();
        self.assert("assert_see", move |screen, element| {
            check(screen.shows_in(element, &text), || {
                format!("it has {:?}, without {text}", element.text())
            })
        })
        .await
    }

    /// Wait until it's there without showing `text`, itself or in what's inside.
    ///
    /// # Panics
    ///
    /// Panics when it still does after that time.
    pub async fn assert_dont_see(&self, text: impl Into<TextPattern>) -> &Self {
        let text = text.into();
        self.assert("assert_dont_see", move |screen, element| {
            check(!screen.shows_in(element, &text), || {
                format!("it still shows {text}")
            })?;
            screen.whole()
        })
        .await
    }

    async fn act(&self, action: &str, command: &'static str, value: Option<&str>) -> &Self {
        let (agent, steps) = (self.agent.clone(), self.steps.clone());
        let timeout = self.timeout.unwrap_or(ACTION_TIMEOUT);
        let value = value.map(str::to_owned);
        let uncertain = format!(
            "{action} on {self}: the driver couldn't tell whether the tap arrived; it's taken as done because"
        );
        let result = driver::run_while_awaited(async move {
            let mut before: Option<Element> = None;
            let reference = wait(&agent, timeout, |screen| {
                let element = screen.find(&steps)?;
                if !element.is_ready() {
                    return Err("the element is disabled or covered".to_owned());
                }
                // Tapping something that moves can miss it.
                let still = before.as_ref().is_some_and(|before| element.stayed(before));
                before = Some(element.clone());
                if still {
                    Ok(screen.reference(element))
                } else {
                    Err("the element is still moving".to_owned())
                }
            })
            .await?;
            match value {
                Some(value) => agent.input(&[command, &reference], &value).await,
                None => match agent.run(&[command, &reference]).await {
                    // It most likely arrived when the element is gone. One that left by itself would
                    // look the same.
                    Err(error) if error.contains(UNCERTAIN_TAP) => {
                        wait(&agent, UNCERTAIN_TAP_TIMEOUT, |screen| {
                            check(screen.find_all(&steps)?.is_empty(), || error.clone())?;
                            screen.whole()
                        })
                        .await
                        .map_err(|_| error)?;
                        say(&format!("{uncertain} the element is gone"));
                        Ok(())
                    }
                    Ok(answer) => {
                        if is_uncertain(&answer) {
                            say(&format!("{uncertain} the screen changed"));
                        }
                        Ok(())
                    }
                    Err(error) => Err(error),
                },
            }
        })
        .await;
        self.expect(action, result);
        self
    }

    async fn read<T: Send + 'static>(
        &self,
        action: &str,
        read: impl Fn(&Element) -> T + Send + 'static,
    ) -> T {
        self.wait_for(action, ACTION_TIMEOUT, move |screen, steps| {
            screen.find(steps).map(&read)
        })
        .await
    }

    async fn assert(
        &self,
        assertion: &str,
        holds: impl Fn(&Screen, &Element) -> Result<(), String> + Send + 'static,
    ) -> &Self {
        self.wait_for(assertion, ASSERTION_TIMEOUT, move |screen, steps| {
            holds(screen, screen.find(steps)?)
        })
        .await;
        self
    }

    async fn until_count(&self, assertion: &str, count: usize) -> &Self {
        self.wait_for(assertion, ASSERTION_TIMEOUT, move |screen, steps| {
            screen.whole()?;
            let found = screen.find_all(steps)?.len();
            check(found == count, || format!("{found} elements match"))
        })
        .await;
        self
    }

    async fn wait_for<T: Send + 'static>(
        &self,
        action: &str,
        timeout: Duration,
        mut check: impl FnMut(&Screen, &[Step]) -> Result<T, String> + Send + 'static,
    ) -> T {
        let (agent, steps) = (self.agent.clone(), self.steps.clone());
        let timeout = self.timeout.unwrap_or(timeout);
        let result = driver::run_while_awaited(async move {
            wait(&agent, timeout, move |screen| check(screen, &steps)).await
        })
        .await;
        self.expect(action, result)
    }

    pub(super) fn is_on(&self, agent: &Agent) -> bool {
        std::ptr::eq(self.agent, agent)
    }

    pub(super) fn steps(&self) -> &[Step] {
        &self.steps
    }

    pub(super) const fn own_timeout(&self) -> Option<Duration> {
        self.timeout
    }

    pub(super) fn expect<T>(&self, action: &str, result: Result<T, String>) -> T {
        result.unwrap_or_else(|error| panic!("{action} on {self} failed in the app: {error}"))
    }
}

/// Whether the driver took a tap as done without knowing it.
fn is_uncertain(answer: &Value) -> bool {
    answer["warning"]
        .as_str()
        .is_some_and(|warning| warning.contains(LANDED_TAP))
}

impl std::fmt::Display for MobileLocator<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (position, step) in self.steps.iter().enumerate() {
            if position > 0 {
                formatter.write_str(".")?;
            }
            match step {
                Step::Find(By::TestId(id)) => write!(formatter, "test_id({id})"),
                Step::Find(By::Text(text)) => write!(formatter, "text({text})"),
                Step::Find(By::Label(label)) => write!(formatter, "label({label})"),
                Step::Find(By::Placeholder(text)) => write!(formatter, "placeholder({text})"),
                Step::Find(By::Value(value)) => write!(formatter, "value({value})"),
                Step::Find(By::Role(role)) => write!(formatter, "role({role:?})"),
                Step::Find(By::SomeText(text)) => write!(formatter, "some_text({text:?})"),
                Step::Find(By::Button(text)) => write!(formatter, "button({text:?})"),
                Step::Named(name) => write!(formatter, "named({name})"),
                Step::WithText(text) => write!(formatter, "with_text({text})"),
                Step::Containing(text) => write!(formatter, "containing({text})"),
                Step::Nth(position) => write!(formatter, "nth({position})"),
                Step::Last => formatter.write_str("last()"),
            }?;
        }
        Ok(())
    }
}

fn check(holds: bool, reason: impl FnOnce() -> String) -> Result<(), String> {
    if holds { Ok(()) } else { Err(reason()) }
}

#[cfg(test)]
mod tests {
    use super::is_uncertain;
    use serde_json::json;

    #[test]
    fn only_the_warning_about_the_tap_makes_it_uncertain() {
        let tap =
            "XCTest reported the tap as failed, but a capture changed; treating the tap as landed.";
        assert!(is_uncertain(&json!({"warning": tap})));
        assert!(!is_uncertain(&json!({"warning": "the keyboard is open"})));
        assert!(!is_uncertain(&json!({})));
    }
}
