use std::time::Duration;

use laravel::http::{IntoResponse, Middleware, Next, Request, Response, StatusCode};
use laravel::storage::{self, Disk};

use crate::server;

/// Answers the temporary URLs of a faked disk that has no mount, such as a faked S3 disk.
///
/// In production those URLs lead to S3. A fake makes them out of the application's own URL, which
/// the application doesn't serve, so a client that uploads straight to the disk would get a 404.
/// Here the file reaches the fake, as it would reach the bucket.
#[derive(Debug)]
pub(crate) struct ServeFakeDisks;

impl Middleware for ServeFakeDisks {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let Some((disk, path)) = temporary_url(&request).await else {
            return Ok(next.run(request).await);
        };
        if request.method() == "PUT" {
            let body = request.into_http().into_body().into_data_stream();
            disk.write_stream(&path, body).await?;
            return Ok(StatusCode::OK.into_response());
        }
        Ok(disk.download(&path)?.into_response())
    }
}

/// The disk and file of a request to a temporary URL that a fake without a mount made.
async fn temporary_url(request: &Request) -> Option<(Disk, String)> {
    let url = reqwest::Url::parse("http://localhost")
        .ok()?
        .join(&request.uri().to_string())
        .ok()?;
    let expected = match request.method().as_str() {
        "PUT" => "upload",
        "GET" | "HEAD" => "download",
        _ => return None,
    };
    if !url
        .query_pairs()
        .any(|(name, value)| name == "operation" && value == expected)
        || server::serving_reports().is_none()
    {
        return None;
    }

    let (name, _) = url.path().strip_prefix('/')?.split_once('/')?;
    let disk = storage::disk(name).ok()?;
    let path = decode(url.path().strip_prefix('/')?.split_once('/')?.1)?;
    // Only a fake without a mount answers with this same path and no signature: a real S3 disk
    // names its endpoint, and the application serves the URLs of a mounted disk itself.
    let made = disk
        .temporary_upload_url(&path, Duration::from_secs(60))
        .await
        .ok()?
        .url;
    let made = reqwest::Url::parse(&made).ok()?;
    (made.path() == url.path() && !made.query_pairs().any(|(name, _)| name == "signature"))
        .then_some((disk, path))
}

fn decode(path: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let [first, tail @ ..] = rest {
        if *first == b'%' {
            let digits = std::str::from_utf8(tail.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(digits, 16).ok()?);
            rest = &tail[2..];
        } else {
            bytes.push(*first);
            rest = tail;
        }
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn a_path_is_decoded_once() {
        assert_eq!(decode("a%20b/%C3%B1.pdf").as_deref(), Some("a b/ñ.pdf"));
        assert_eq!(decode("a%2520b").as_deref(), Some("a%20b"));
        assert_eq!(decode("a%2"), None);
        assert_eq!(decode("%FF"), None);
    }
}
