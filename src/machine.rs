use std::fs::{File, OpenOptions};
use std::io;
use std::path::PathBuf;

/// Where files that coordinate a port live. Every process using a port must run as the same user
/// with the same temporary directory.
pub(crate) fn port_file(name: &str) -> PathBuf {
    std::env::temp_dir().join(name)
}

/// Open a coordination file, creating it when missing; it is never removed.
pub(crate) fn open_shared(name: &str) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(port_file(name))
}
