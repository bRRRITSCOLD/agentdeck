//! Keeping the log files from growing without limit (spec §2, §11).

use std::fs::OpenOptions;
use std::io;
use std::path::{Path, PathBuf};

/// The size past which a log is set aside at the next start.
pub const MAX_BYTES: u64 = 10 * 1024 * 1024;

/// Once the log at `path` is larger than `max` bytes, copies it to [`previous`], replacing
/// what that held, and empties it. Emptied in place, not renamed, so a process that already has
/// it open for appending goes on in the same file. Returns whether it did; a log that doesn't
/// exist yet is left so.
pub fn cap(path: &Path, max: u64) -> io::Result<bool> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() > max => {}
        Ok(_) => return Ok(false),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    }
    std::fs::copy(path, previous(path))?;
    OpenOptions::new().write(true).truncate(true).open(path)?;
    Ok(true)
}

/// Where [`cap`] sets the log at `path` aside: `<path>.1`.
pub fn previous(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    name.into()
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn should_set_a_log_over_the_limit_aside_replacing_the_last_one() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("agentdeckd.log");
        std::fs::write(&log, "12345678901").unwrap();
        std::fs::write(dir.path().join("agentdeckd.log.1"), "older").unwrap();

        assert!(cap(&log, 10).unwrap());

        assert_eq!(read(&dir.path().join("agentdeckd.log.1")), "12345678901");
        assert_eq!(read(&log), "");
    }

    #[test]
    fn should_leave_a_log_at_the_limit_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("agentdeckd.log");
        std::fs::write(&log, "1234567890").unwrap();

        assert!(!cap(&log, 10).unwrap());

        assert_eq!(read(&log), "1234567890");
        assert!(!previous(&log).exists());
    }

    #[test]
    fn should_do_nothing_without_a_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("agentdeckd.log");

        assert!(!cap(&log, 10).unwrap());

        assert!(!log.exists());
    }

    #[test]
    fn should_let_a_writer_that_has_it_open_go_on_at_its_start() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("agentdeckd.log");
        let mut open = (OpenOptions::new().create(true).append(true))
            .open(&log)
            .unwrap();
        open.write_all(b"before the cap").unwrap();

        cap(&log, 10).unwrap();
        open.write_all(b"after").unwrap();

        assert_eq!(read(&log), "after");
        assert_eq!(read(&previous(&log)), "before the cap");
    }
}
