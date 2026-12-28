//! The tests that both engines run and `benches/engines/EnginesTest.php` repeats in Pest Browser.
//! Each opens a context of its own and passes.
use super::{Step, Tab};

pub const NAMES: [&str; 12] = [
    "press_button",
    "click_link",
    "form",
    "list",
    "late",
    "login",
    "wrong_password",
    "keyboard",
    "console",
    "script",
    "redirect",
    "screenshot",
];

pub async fn run(name: &str, tab: &Tab) -> Step {
    match name {
        "press_button" => {
            tab.goto("/").await?;
            assert_eq!(tab.text("#result").await?, "");
            tab.press("Submit").await?;
            assert_eq!(tab.text("#result").await?, "Button Pressed");
        }
        "click_link" => {
            tab.goto("/").await?;
            tab.click("text=About Us").await?;
            tab.assert_path("/about").await?;
            tab.see("About Page").await?;
        }
        "form" => {
            tab.goto("/form").await?;
            tab.fill("#name", "Quarter report").await?;
            tab.fill("#notes", "First line").await?;
            tab.select("#lang", &["English"]).await?;
            tab.set_checked("#urgent", true).await?;
            tab.set_checked("#copy", false).await?;
            tab.set_checked("[name=side][value=R]", true).await?;
            assert_eq!(tab.value("#lang").await?, "en");
            assert!(tab.is_checked("#urgent").await?);
            tab.press("Save report").await?;
            tab.assert_path("/reports").await?;
            tab.see("Report saved").await?;
            assert_eq!(
                tab.text("#fields").await?,
                "name=Quarter report;notes=First line;lang=en;urgent=1;copy=-;side=R"
            );
        }
        "list" => {
            tab.goto("/list").await?;
            tab.see("Ready").await?;
            tab.assert_visible("#empty", true).await?;
            tab.assert_enabled("#clear", false).await?;
            for count in 1..=3 {
                tab.click("#add").await?;
                tab.assert_count("#rows li", count).await?;
            }
            tab.assert_visible("#empty", false).await?;
            tab.click("#rows li:has-text(\"Row 2\") >> button").await?;
            tab.dont_see("Row 2").await?;
            assert_eq!(tab.count("#rows li").await?, 2);
            tab.click("#clear").await?;
            tab.see("No rows").await?;
        }
        "late" => {
            tab.goto("/late").await?;
            tab.click("#late").await?;
            tab.see("continued").await?;
        }
        "login" => {
            tab.goto("/dashboard").await?;
            tab.assert_path("/login").await?;
            tab.fill("[name=email]", "taylor@laravel.com").await?;
            tab.fill("[name=password]", "secret").await?;
            tab.press("Sign in").await?;
            tab.assert_path("/dashboard").await?;
            tab.see("Hello taylor@laravel.com").await?;
            assert_eq!(tab.cookies().await?.len(), 1);
            tab.click("text=Sign out").await?;
            tab.assert_path("/login").await?;
            assert!(tab.cookies().await?.is_empty());
        }
        "wrong_password" => {
            tab.goto("/login").await?;
            tab.fill("[name=email]", "taylor@laravel.com").await?;
            tab.fill("[name=password]", "guess").await?;
            tab.press("Sign in").await?;
            tab.see("Wrong password").await?;
            tab.dont_see("Hello").await?;
        }
        "keyboard" => {
            tab.goto("/form").await?;
            tab.type_text("#name", "Annual").await?;
            tab.keys("#name", "Backspace").await?;
            assert_eq!(tab.value("#name").await?, "Annua");
            tab.keys("#name", "Enter").await?;
            tab.see("name=Annua;").await?;
        }
        "console" => {
            tab.goto("/console").await?;
            // Playwright's events can arrive after the answer to the step that caused them, in any order.
            until(|| tab.console().len() == 2).await;
            let mut messages = tab.console();
            messages.sort_by(|one, other| other.cmp(one));
            assert_eq!(
                messages,
                [
                    ("log".into(), "loaded 1".into()),
                    ("error".into(), "bad thing".into())
                ]
            );
            assert!(tab.page_errors().is_empty());
            tab.click("#break").await?;
            until(|| !tab.page_errors().is_empty()).await;
            assert_eq!(tab.page_errors(), ["broken button"]);
        }
        "script" => {
            tab.goto("/").await?;
            let value = tab
                .script("({ title: document.title, rows: [1, null, 'two'] })")
                .await?;
            assert_eq!(
                value,
                serde_json::json!({ "title": "Home", "rows": [1, null, "two"] })
            );
            let status = tab
                .script("fetch('/about').then(reply => reply.status)")
                .await?;
            assert_eq!(status, 200);
        }
        "redirect" => {
            tab.goto("/redirects").await?;
            tab.assert_path("/about").await?;
            tab.see("About Page").await?;
            assert_eq!(tab.url(), "/about?from=script");
            tab.press("Home").await?;
            tab.assert_path("/").await?;
        }
        "screenshot" => {
            tab.goto("/form").await?;
            let image = tab.screenshot(None, false).await?;
            assert_eq!(size(&image), (1280, 720));
        }
        _ => panic!("no scenario {name}"),
    }
    Ok(())
}

async fn until(ready: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !ready() && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
}

/// The size a PNG says it has.
pub fn size(png: &[u8]) -> (u32, u32) {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let number = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    (number(16), number(20))
}
