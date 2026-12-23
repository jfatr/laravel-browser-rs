use std::time::Duration;

use laravel::http::{
    HeaderValue, IntoResponse, Middleware, Next, Request, Response, StatusCode, header,
};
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
        let Some(asked) = Asked::read(&request) else {
            return Ok(next.run(request).await);
        };
        let Some(disk) = asked.fake_disk().await else {
            return Ok(next.run(request).await);
        };
        // S3 answers this to a request that isn't as it was signed, or that comes late.
        if asked.has_expired() || !asked.allows_type_of(&request) {
            return Ok(StatusCode::FORBIDDEN.into_response());
        }
        if request.method() == "PUT" {
            let body = request.into_http().into_body().into_data_stream();
            disk.write_stream(&asked.path, body).await?;
            return Ok(StatusCode::OK.into_response());
        }
        let mut response = disk.response(&asked.path)?.into_response();
        for (parameter, header) in [
            (DISPOSITION, header::CONTENT_DISPOSITION),
            (RESPONSE_TYPE, header::CONTENT_TYPE),
        ] {
            if let Some(value) = asked.parameter(parameter) {
                let value = HeaderValue::try_from(value)?;
                response.headers_mut().insert(header, value);
            }
        }
        Ok(response)
    }
}

const EXPIRES: &str = "expires";
const OPERATION: &str = "operation";
const UPLOAD_TYPE: &str = "upload-content-type";
const DISPOSITION: &str = "response-content-disposition";
const RESPONSE_TYPE: &str = "response-content-type";

/// A request with the shape of the temporary URLs that a fake without a mount makes.
struct Asked {
    url: reqwest::Url,
    disk: String,
    path: String,
    expires: i64,
}

impl Asked {
    /// Any other request is the application's, such as one to its own signed URLs.
    fn read(request: &Request) -> Option<Self> {
        let operation = match request.method().as_str() {
            "PUT" => "upload",
            "GET" | "HEAD" => "download",
            _ => return None,
        };
        let url = reqwest::Url::parse("http://localhost")
            .ok()?
            .join(&request.uri().to_string())
            .ok()?;
        let known = [EXPIRES, OPERATION, UPLOAD_TYPE, DISPOSITION, RESPONSE_TYPE];
        if url
            .query_pairs()
            .any(|(name, _)| !known.contains(&name.as_ref()))
            || only(&url, OPERATION)? != operation
        {
            return None;
        }
        let expires = only(&url, EXPIRES)?.parse().ok()?;
        let (disk, path) = url.path().strip_prefix('/')?.split_once('/')?;
        let (disk, path) = (decode(disk)?, decode(path)?);
        Some(Self {
            url,
            disk,
            path,
            expires,
        })
    }

    /// The disk it's for, when it's a fake without a mount that a [`TestServer`] serves.
    ///
    /// [`TestServer`]: crate::TestServer
    async fn fake_disk(&self) -> Option<Disk> {
        server::serving_reports()?;
        let disk = storage::disk(&self.disk).ok()?;
        let made = disk
            .temporary_upload_url(&self.path, Duration::from_secs(60))
            .await
            .ok()?
            .url;
        let made = reqwest::Url::parse(&made).ok()?;
        (made.path() == self.url.path() && is_unsigned(&made)).then_some(disk)
    }

    fn has_expired(&self) -> bool {
        laravel::now().timestamp().as_second() > self.expires
    }

    fn allows_type_of(&self, request: &Request) -> bool {
        let Some(expected) = self.parameter(UPLOAD_TYPE) else {
            return true;
        };
        let sent = request.headers().get_all(header::CONTENT_TYPE).iter();
        sent.map(HeaderValue::as_bytes).eq([expected.as_bytes()])
    }

    fn parameter(&self, name: &str) -> Option<String> {
        let mut parameters = self.url.query_pairs();
        parameters.find_map(|(found, value)| (found == name).then(|| value.into_owned()))
    }
}

/// Whether a disk made this URL as a fake without a mount. Any other disk signs its URLs, with
/// more parameters.
fn is_unsigned(url: &reqwest::Url) -> bool {
    let mut names: Vec<_> = url.query_pairs().map(|(name, _)| name).collect();
    names.sort_unstable();
    names == [EXPIRES, OPERATION]
}

/// The value of a parameter that comes once.
fn only(url: &reqwest::Url, name: &str) -> Option<String> {
    let mut values = url.query_pairs().filter(|(found, _)| found == name);
    let (_, value) = values.next()?;
    values.next().is_none().then(|| value.into_owned())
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
    use super::{decode, is_unsigned};

    #[test]
    fn a_path_is_decoded_once() {
        assert_eq!(decode("a%20b/%C3%B1.pdf").as_deref(), Some("a b/ñ.pdf"));
        assert_eq!(decode("a%2520b").as_deref(), Some("a%20b"));
        assert_eq!(decode("a%2"), None);
        assert_eq!(decode("%FF"), None);
    }

    #[test]
    fn only_a_fake_without_a_mount_makes_urls_without_a_signature() {
        let url = |query: &str| {
            reqwest::Url::parse(&format!("http://localhost/s3/a.pdf?{query}")).unwrap()
        };
        assert!(is_unsigned(&url("expires=1&operation=upload")));
        for signed in [
            "expires=1&operation=upload&signature=x",
            "X-Amz-Expires=60&X-Amz-Signature=x",
            "X-Amz-Expires=60&X-Amz-Signature=x&expires=1&operation=upload",
            "",
        ] {
            assert!(!is_unsigned(&url(signed)), "{signed}");
        }
    }
}
