//! The database the suites run on.

use std::path::Path;

/// The PostgreSQL database that `LARAVEL_BROWSER_TEST_DATABASE_URL` names, or else the SQLite file
/// at `sqlite`.
pub fn url(sqlite: impl AsRef<Path>) -> String {
    std::env::var("LARAVEL_BROWSER_TEST_DATABASE_URL").unwrap_or_else(|_| {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(sqlite);
        format!("sqlite://{}", file.display())
    })
}
