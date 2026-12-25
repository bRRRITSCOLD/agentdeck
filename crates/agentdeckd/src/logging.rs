//! `tracing` to the log file and stderr (spec §2), with dropshot's `slog` records bridged in.
//!
//! dropshot logs every request at info as it completes, which the GUI's reads made nearly the
//! whole log (#475): a request that succeeded is logged at debug instead, and one that failed
//! stays at info.

use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::sync::Mutex;

use agentdeck_core::log_file;
use anyhow::Context;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::writer::MakeWriterExt;

use crate::paths::Paths;

/// Sends events, at the levels [`filter`] picks from `RUST_LOG`, to stderr and to
/// `$XDG_STATE_HOME/agentdeck/agentdeckd.log`.
pub fn init(paths: &Paths) -> anyhow::Result<()> {
    std::fs::create_dir_all(&paths.state)
        .with_context(|| format!("creating {}", paths.state.display()))?;
    let log_file = paths.log_file();
    let file: File = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_file)
        .with_context(|| format!("opening {}", log_file.display()))?;
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_env_filter(filter(std::env::var("RUST_LOG").ok().as_deref()))
        .with_writer(std::io::stderr.and(Mutex::new(file)))
        .try_init()
        .map_err(|err| anyhow::anyhow!("installing the log subscriber: {err}"))
}

/// `info` and above, with `rust_log`'s directives on top. On top, so a `RUST_LOG` meant for the
/// GUI alone (`agentdeck_gui::focus=debug`), which the daemon it starts inherits, doesn't
/// silence the daemon. `info` when it doesn't parse.
fn filter(rust_log: Option<&str>) -> EnvFilter {
    rust_log
        .and_then(|directives| EnvFilter::try_new(format!("info,{directives}")).ok())
        .unwrap_or_else(|| EnvFilter::new("info"))
}

/// Sets the log aside once it is over [`log_file::MAX_BYTES`] ([`log_file::cap`]). Never stops
/// the daemon from starting.
pub fn cap(paths: &Paths) {
    let log = paths.log_file();
    match log_file::cap(&log, log_file::MAX_BYTES) {
        Ok(true) => tracing::info!(
            "the log was over {} MiB; what it held is in {}",
            log_file::MAX_BYTES / (1024 * 1024),
            log_file::previous(&log).display()
        ),
        Ok(false) => {}
        Err(err) => tracing::warn!("couldn't set the log aside: {err}"),
    }
}

/// A `slog` logger for dropshot whose records become `tracing` events.
pub fn dropshot_logger() -> slog::Logger {
    slog::Logger::root(TracingDrain, slog::o!())
}

struct TracingDrain;

impl slog::Drain for TracingDrain {
    type Ok = ();
    type Err = slog::Never;

    fn log(
        &self,
        record: &slog::Record<'_>,
        values: &slog::OwnedKVList,
    ) -> Result<(), slog::Never> {
        let mut fields = Fields::default();
        let _ = slog::KV::serialize(&record.kv(), record, &mut fields);
        let _ = slog::KV::serialize(values, record, &mut fields);
        let message = format!("{}{}", record.msg(), fields.text);
        match record.level() {
            slog::Level::Critical | slog::Level::Error => {
                tracing::error!(target: "dropshot", "{message}")
            }
            slog::Level::Warning => tracing::warn!(target: "dropshot", "{message}"),
            slog::Level::Info if fields.succeeded => {
                tracing::debug!(target: "dropshot", "{message}")
            }
            slog::Level::Info => tracing::info!(target: "dropshot", "{message}"),
            slog::Level::Debug => tracing::debug!(target: "dropshot", "{message}"),
            slog::Level::Trace => tracing::trace!(target: "dropshot", "{message}"),
        }
        Ok(())
    }
}

/// Collects a record's key-values as ` key=value` pairs.
#[derive(Default)]
struct Fields {
    text: String,
    /// Whether they are a completed request's whose `response_code` is no 4xx or 5xx.
    succeeded: bool,
}

impl slog::Serializer for Fields {
    fn emit_arguments(&mut self, key: slog::Key, val: &std::fmt::Arguments<'_>) -> slog::Result {
        if key == "response_code" {
            self.succeeded = val.to_string().parse().is_ok_and(|code: u16| code < 400);
        }
        let _ = write!(self.text, " {key}={val}");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::Arc;

    use super::*;

    /// A buffer the log writes into.
    #[derive(Clone, Default)]
    struct Captured(Arc<Mutex<Vec<u8>>>);

    impl io::Write for Captured {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// What the log holds after `log` ran with `rust_log` as `RUST_LOG`.
    fn logged(rust_log: Option<&str>, log: impl FnOnce()) -> String {
        let captured = Captured::default();
        let writer = captured.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_env_filter(filter(rust_log))
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, log);
        String::from_utf8(captured.0.lock().unwrap().clone()).unwrap()
    }

    /// Logs a completed request as dropshot does.
    fn completed(code: u16) {
        slog::info!(dropshot_logger(), "request completed"; "response_code" => code, "uri" => "/v1/prs");
    }

    mod requests {
        use super::*;

        #[test]
        fn should_leave_out_one_that_succeeded() {
            assert_eq!(
                logged(None, || [200, 204, 304]
                    .map(completed)
                    .into_iter()
                    .collect()),
                ""
            );
        }

        #[test]
        fn should_log_one_that_failed_at_info() {
            for code in [400, 404, 502] {
                let text = logged(None, || completed(code));
                assert!(text.contains("INFO dropshot: request completed"), "{text}");
                assert!(text.contains(&format!("response_code={code}")), "{text}");
            }
        }

        #[test]
        fn should_log_one_that_succeeded_when_rust_log_asks_for_debug() {
            let text = logged(Some("debug"), || completed(200));
            assert!(text.contains("DEBUG dropshot: request completed"), "{text}");
        }

        #[test]
        fn should_keep_dropshots_other_info_lines() {
            let text = logged(None, || slog::info!(dropshot_logger(), "listening"));
            assert!(text.contains("INFO dropshot: listening"), "{text}");
        }
    }

    mod filter {
        use super::*;

        fn both() {
            tracing::info!("an info line");
            tracing::debug!("a debug line");
        }

        #[test]
        fn should_keep_info_when_rust_log_names_only_another_target() {
            let text = logged(Some("agentdeck_gui::focus=debug"), both);
            assert!(text.contains("an info line"), "{text}");
            assert!(!text.contains("a debug line"), "{text}");
        }

        #[test]
        fn should_let_rust_log_lower_the_level() {
            assert_eq!(logged(Some("warn"), both), "");
        }

        #[test]
        fn should_fall_back_to_info_when_rust_log_does_not_parse() {
            let text = logged(Some("=/="), both);
            assert!(text.contains("an info line"), "{text}");
        }
    }
}
