//! Files sent straight to the temporary URLs of a faked S3 disk.

use std::time::Duration;

use laravel::Application;
use laravel::routing::Router;
use laravel::storage;
use laravel_browser::{BrowserServiceProvider, TestServer};

fn application() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(BrowserServiceProvider);
        })
        .with_routing(|routing, _| {
            routing.web(|route: &mut Router| {
                route.get("/s3/{*path}", from_the_application);
            });
        })
        .create()
}

async fn from_the_application() -> &'static str {
    "the application"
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

#[laravel::test(app = application)]
async fn a_route_of_the_application_under_the_disks_name_is_still_its_own(
    app: Application,
) -> laravel::Result<()> {
    let disk = storage::fake("s3")?;
    let server = TestServer::start(&app).await;
    let download = on(&server, &disk.temporary_url("a.pdf", SOON).await?);

    let route = download.split('?').next().unwrap();
    for url in [
        format!("{route}?operation=download"),
        format!("{download}&signature=x"),
        format!("{download}&operation=download"),
        download.replace("expires=", "expires=x"),
    ] {
        let response = client().get(&url).send().await.unwrap();
        assert_eq!(response.text().await.unwrap(), "the application", "{url}");
    }
    Ok(())
}

#[laravel::test(app = application)]
async fn a_late_url_is_refused_as_s3_does(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("s3")?;
    let server = TestServer::start(&app).await;
    let upload = on(
        &server,
        &disk.temporary_upload_url("a.pdf", SOON).await?.url,
    );
    let put = || async {
        let response = client().put(&upload).body("paid").send().await.unwrap();
        response.status()
    };

    assert_eq!(put().await, 200);
    app.travel(SOON * 2);
    assert_eq!(put().await, 403);
    Ok(())
}

#[laravel::test(app = application)]
async fn an_upload_must_have_the_type_it_was_signed_with(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("s3")?;
    let server = TestServer::start(&app).await;
    let signed = disk
        .temporary_upload_url_with_type("a.pdf", SOON, "application/pdf")
        .await?;
    let upload = on(&server, &signed.url);

    let put = |kind: &str| {
        let request = client().put(&upload).header("content-type", kind);
        request.body("paid").send()
    };
    assert_eq!(put("text/plain").await.unwrap().status(), 403);
    disk.assert_missing("a.pdf").await;
    assert_eq!(put("application/pdf").await.unwrap().status(), 200);
    disk.assert_contents("a.pdf", "paid").await;
    Ok(())
}

#[laravel::test(app = application)]
async fn a_download_has_the_headers_its_url_asks_for(app: Application) -> laravel::Result<()> {
    let disk = storage::fake("s3")?;
    disk.put("a.pdf", "paid").await?;
    let server = TestServer::start(&app).await;
    let download = disk.temporary_url("a.pdf", SOON).await?;
    let download = format!(
        "{}&response-content-disposition=attachment%3B%20filename%3Dmarch.pdf&response-content-type=text%2Fcsv",
        on(&server, &download)
    );

    let response = client().get(&download).send().await.unwrap();
    let header = |name: &str| response.headers()[name].to_str().unwrap().to_owned();
    assert_eq!(
        header("content-disposition"),
        "attachment; filename=march.pdf"
    );
    assert!(header("content-type").starts_with("text/csv"));
    assert_eq!(response.text().await.unwrap(), "paid");
    Ok(())
}
