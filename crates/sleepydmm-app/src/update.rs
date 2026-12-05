//! "Update available": once a day at most, asks GitHub for the latest release and compares its
//! tag with this build's version. It is a single anonymous request to the public REST API, far
//! within its limits. Failures are only printed: the next day tries again.

use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eframe::egui;
use serde::Deserialize;

use crate::settings::Settings;

const LATEST_API: &str = "https://api.github.com/repos/DreamySkrell/SleepyDMM/releases/latest";
/// The page a user is sent to.
pub const LATEST_PAGE: &str = "https://github.com/DreamySkrell/SleepyDMM/releases/latest";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const DAY: u64 = 24 * 60 * 60;
const TIMEOUT: Duration = Duration::from_secs(15);

/// The check in progress, if there is one.
#[derive(Default)]
pub struct UpdateCheck {
    rx: Option<Receiver<Result<String, String>>>,
}

impl UpdateCheck {
    /// Takes in a finished check, and starts one if it is on and due.
    pub fn poll(&mut self, ctx: &egui::Context, settings: &mut Settings) {
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(Ok(tag)) => settings.latest_release = Some(tag),
                Ok(Err(error)) => eprintln!("checking for updates: {error}"),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {}
            }
            self.rx = None;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        if !settings.check_updates || !due(settings.last_update_check, now) {
            return;
        }
        // Counted when asked, so a failure doesn't ask again either.
        settings.last_update_check = now;
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(latest_tag());
            ctx.request_repaint();
        });
        self.rx = Some(rx);
    }
}

/// The tag of a release newer than this build, if the last check found one.
pub fn available(settings: &Settings) -> Option<&str> {
    let tag = settings.latest_release.as_deref()?;
    (settings.check_updates && is_newer(tag, VERSION)).then_some(tag)
}

/// True a day after the last check, or if the clock says that is still to come.
fn due(last: u64, now: u64) -> bool {
    now < last || now - last >= DAY
}

/// A `v1.2.3` tag or version as numbers; missing ones are 0 and a `-suffix` is ignored.
fn version(text: &str) -> Option<[u64; 3]> {
    let text = text.strip_prefix('v').unwrap_or(text);
    let text = text.split(['-', '+']).next()?;
    let mut numbers = [0; 3];
    let mut parts = text.split('.');
    for (number, part) in numbers.iter_mut().zip(&mut parts) {
        *number = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

fn is_newer(tag: &str, than: &str) -> bool {
    matches!((version(tag), version(than)), (Some(new), Some(old)) if new > old)
}

/// Asks GitHub for the latest release's tag.
fn latest_tag() -> Result<String, String> {
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .build()
        .into();
    let body = agent
        .get(LATEST_API)
        // GitHub refuses requests without one.
        .header("User-Agent", "SleepyDMM")
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    let release: Release = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    Ok(release.tag_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_tags() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("v0.1.10", "0.1.9"));
        assert!(is_newer("v1", "0.9.9"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("v0.0.9", "0.1.0"));
        assert!(!is_newer("nightly", "0.1.0"));
        assert!(!is_newer("v1.2.3.4", "0.1.0"));
    }

    #[test]
    fn once_a_day() {
        assert!(due(0, 1_000_000));
        assert!(!due(1_000_000, 1_000_000 + DAY - 1));
        assert!(due(1_000_000, 1_000_000 + DAY));
        assert!(due(1_000_000, 5));
    }

    #[test]
    fn only_a_newer_release_is_offered() {
        let mut settings = Settings {
            latest_release: Some("v999.0.0".to_owned()),
            ..Settings::default()
        };
        assert_eq!(available(&settings), Some("v999.0.0"));
        settings.check_updates = false;
        assert_eq!(available(&settings), None);
        settings.check_updates = true;
        settings.latest_release = Some(format!("v{VERSION}"));
        assert_eq!(available(&settings), None);
    }

    /// Asks GitHub for real; run by hand with `--ignored`.
    #[test]
    #[ignore = "needs the network"]
    fn github_answers() {
        let tag = latest_tag().unwrap();
        assert!(version(&tag).is_some(), "{tag}");
    }
}
