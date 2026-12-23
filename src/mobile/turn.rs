use std::fs::{File, TryLockError};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::time::{Duration, Instant};

use crate::machine;

const INTERVAL: Duration = Duration::from_millis(50);
/// How long a test waits for the others that use the phone.
const TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// When to say what a test is waiting for.
const NOTICE_AFTER: Duration = Duration::from_secs(10);

/// This test's turn with a phone or a port, among all the processes of this machine, until it
/// drops. It can leave a note for the next one, which outlives a process that was killed.
#[derive(Debug)]
pub(super) struct Turn {
    file: File,
}

impl Turn {
    /// Wait for the other tests to be done with `name`, which `what` tells people about.
    pub(super) async fn take(name: &str, what: &str) -> Result<Self, String> {
        let name = format!("laravel-browser-mobile-{name}.lock");
        let file = machine::open_shared(&name)
            .map_err(|error| format!("couldn't open {name} in the temporary directory: {error}"))?;
        let started = Instant::now();
        let mut told = false;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { file }),
                Err(TryLockError::WouldBlock) if started.elapsed() < TIMEOUT => {
                    if !told && started.elapsed() >= NOTICE_AFTER {
                        told = true;
                        say(&format!(
                            "waiting for {what}, which another test has; a test must close the app before it opens it again"
                        ));
                    }
                    tokio::time::sleep(INTERVAL).await;
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(format!(
                        "another test still had {what} after {TIMEOUT:?}; a test must close the app before it opens it again"
                    ));
                }
                Err(TryLockError::Error(error)) => {
                    return Err(format!("couldn't lock {name}: {error}"));
                }
            }
        }
    }

    /// What a test wrote here and didn't erase, because it was killed or couldn't clean up.
    pub(super) fn note(&self) -> Result<Option<String>, String> {
        let mut note = String::new();
        let mut file = &self.file;
        file.seek(SeekFrom::Start(0))
            .and_then(|_| file.read_to_string(&mut note))
            .map_err(|error| format!("couldn't read the note of the test before: {error}"))?;
        Ok((!note.is_empty()).then_some(note))
    }

    pub(super) fn write(&self, note: &str) -> Result<(), String> {
        let mut file = &self.file;
        file.set_len(0)
            .and_then(|()| file.seek(SeekFrom::Start(0)))
            .and_then(|_| file.write_all(note.as_bytes()))
            .map_err(|error| format!("couldn't leave a note for the next test: {error}"))
    }

    pub(super) fn erase(&self) -> Result<(), String> {
        self.write("")
    }
}

/// Tell the person running the tests now. `eprintln!` wouldn't show until the test fails.
pub(super) fn say(message: &str) {
    let _ = writeln!(std::io::stderr(), "laravel-browser: {message}");
}

/// Delete the file of a turn that only a unit test takes.
#[cfg(all(test, unix))]
pub(super) fn remove(name: &str) {
    let file = machine::port_file(&format!("laravel-browser-mobile-{name}.lock"));
    std::fs::remove_file(file).unwrap();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_test_waits_for_the_one_that_has_the_same_phone() {
        let name = |phone: &str| format!("test-{}-{phone}", std::process::id());
        let first = Turn::take(&name("a"), "a").await.unwrap();

        let name_a = name("a");
        let mut second = std::pin::pin!(Turn::take(&name_a, "a"));
        let soon = Duration::from_millis(200);
        assert!(tokio::time::timeout(soon, &mut second).await.is_err());
        let other = tokio::time::timeout(soon, Turn::take(&name("b"), "b")).await;
        assert!(other.unwrap().is_ok());

        drop(first);
        assert!(second.await.is_ok());
        remove(&name_a);
        remove(&name("b"));
    }

    #[tokio::test]
    async fn a_note_stays_until_it_is_erased() {
        let name = format!("test-{}-note", std::process::id());
        let turn = Turn::take(&name, "a").await.unwrap();
        assert_eq!(turn.note(), Ok(None));
        turn.write("a longer note").unwrap();
        turn.write("com.shop").unwrap();
        drop(turn);

        let next = Turn::take(&name, "a").await.unwrap();
        assert_eq!(next.note().unwrap().as_deref(), Some("com.shop"));
        next.erase().unwrap();
        assert_eq!(next.note(), Ok(None));
        remove(&name);
    }
}
