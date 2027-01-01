//! The files that an upload gives to a page.
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use base64::Engine as _;

use super::Error;

/// Open a file to read it. Opening a named pipe would wait for somebody to write to it.
pub(super) fn open(path: &Path) -> std::io::Result<File> {
    if !std::fs::metadata(path)?.is_file() {
        return Err(std::io::Error::other("it isn't a file"));
    }
    File::open(path)
}

/// A file for a page.
#[derive(Debug)]
pub(super) struct Upload {
    /// What the page sees.
    pub(super) name: String,
    /// Where Chrome reads it. It finds no path beyond ASCII in a process without a UTF-8 locale, so what
    /// is in such a file is in `content`.
    pub(super) path: PathBuf,
    pub(super) content: Option<String>,
}

impl Upload {
    pub(super) fn new(path: &Path) -> Result<Self, Error> {
        let refuse = |why: &str| Error::Element(format!("can't upload {}: {why}", path.display()));
        let failed = |error: std::io::Error| refuse(&error.to_string());
        let whole = std::path::absolute(path).map_err(failed)?;
        // Chrome takes any path, and gives the page no file when it can't read it.
        let mut file = open(&whole).map_err(failed)?;
        let name = path.file_name().and_then(|name| name.to_str());
        let name = name
            .ok_or_else(|| refuse("its name isn't text"))?
            .to_owned();
        let is_plain = whole.to_str().is_some_and(str::is_ascii);
        let content = if is_plain {
            None
        } else {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).map_err(failed)?;
            Some(base64::engine::general_purpose::STANDARD.encode(bytes))
        };
        Ok(Self {
            name,
            path: whole,
            content,
        })
    }
}

/// The type that Playwright gives to a file of this name, for the usual ones. Chrome's own depends on the
/// system, and is another one for some of these.
pub(super) fn type_of(name: &str) -> Option<&'static str> {
    let extension = name.rsplit('.').next()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" | "jpe" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/vnd.microsoft.icon",
        "tif" | "tiff" => "image/tiff",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "pdf" => "application/pdf",
        "doc" | "dot" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" | "xlt" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "xlsm" => "application/vnd.ms-excel.sheet.macroenabled.12",
        "ppt" | "pps" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "pptm" => "application/vnd.ms-powerpoint.presentation.macroenabled.12",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "odp" => "application/vnd.oasis.opendocument.presentation",
        "odg" => "application/vnd.oasis.opendocument.graphics",
        "rtf" => "application/rtf",
        "txt" | "text" | "log" | "ini" | "conf" => "text/plain",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "html" | "htm" => "text/html",
        "xhtml" => "application/xhtml+xml",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "tsx" | "tgz" | "py" | "rb" | "exe" | "dll" | "iso" | "dmg" | "bin" | "dat" | "xsig"
        | "sqlite" | "db" | "parquet" => "application/octet-stream",
        "json" | "map" => "application/json",
        "jsonld" => "application/ld+json",
        "geojson" => "application/geo+json",
        "xml" | "xsd" | "xsl" => "application/xml",
        "yaml" | "yml" => "text/yaml",
        "md" | "markdown" => "text/markdown",
        "ics" => "text/calendar",
        "vcf" => "text/x-vcard",
        "eml" => "message/rfc822",
        "zip" => "application/zip",
        "tar" => "application/x-tar",
        "gz" => "application/gzip",
        "bz2" => "application/x-bzip2",
        "xz" => "application/x-xz",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "jar" => "application/java-archive",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "flac" => "audio/x-flac",
        "mp4" => "video/mp4",
        "m4v" => "video/x-m4v",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "mkv" => "video/x-matroska",
        "mpeg" | "mpg" => "video/mpeg",
        "ogv" => "video/ogg",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "epub" => "application/epub+zip",
        "kml" => "application/vnd.google-earth.kml+xml",
        "kmz" => "application/vnd.google-earth.kmz",
        "webmanifest" => "application/manifest+json",
        _ => return None,
    })
}
