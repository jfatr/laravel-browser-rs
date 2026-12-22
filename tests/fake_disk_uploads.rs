//! Files sent straight to the temporary URLs of a faked S3 disk.

use std::time::Duration;

use laravel::Application;
use laravel::storage;
use laravel_browser::{BrowserServiceProvider, TestServer};

fn application() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(BrowserServiceProvider);
        })
        .create()
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

/// The URL as the test server serves it: outside a request it names the configured one.
fn on(server: &TestServer, url: &str) -> String {
    let path = url.split_once("://").unwrap().1.split_once('/').unwrap().1;
    format!("{}/{path}", server.url())
}

const SOON: Duration = Duration::from_secs(60);

#[laravel::test(app = application)]
async fn an_upload_and_its_download_go_through_the_fake(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("s3")?;
    let server = TestServer::start(&app).await;
    let file = "invoices/año 1 100%.pdf";

    let upload = on(&server, &disk.temporary_upload_url(file, SOON).await?.url);
    let response = client().put(&upload).body("paid").send().await.unwrap();
    assert_eq!(response.status(), 200);
    disk.assert_contents(file, "paid").await;

    let download = on(&server, &disk.temporary_url(file, SOON).await?);
    let response = client().get(&download).send().await.unwrap();
    assert_eq!(response.text().await.unwrap(), "paid");
    Ok(())
}

#[laravel::test(app = application)]
async fn other_requests_still_reach_the_application(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("s3")?;
    let server = TestServer::start(&app).await;
    let upload = on(
        &server,
        &disk.temporary_upload_url("a.pdf", SOON).await?.url,
    );

    let elsewhere = [
        upload.replace("/s3/", "/other/"),
        upload.replace("operation=upload", "operation=download"),
        upload.split('?').next().unwrap().to_owned(),
        format!("{upload}&signature=x").replace("/s3/", "/local/"),
    ];
    for url in elsewhere {
        let response = client().put(&url).body("no").send().await.unwrap();
        assert!(
            response.status().is_client_error(),
            "{url}: {}",
            response.status()
        );
    }
    disk.assert_missing("a.pdf").await;
    Ok(())
}
