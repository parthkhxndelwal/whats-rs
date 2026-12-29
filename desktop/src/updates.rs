//! Self-update from GitHub releases, through fastframe-update.
//!
//! The crate checks for a newer release, refuses package-managed copies,
//! downloads and verifies the update against the publisher signature, and
//! hands it to a helper that installs it and rolls back if it does not start.
//! Release notes for the update dialog come from the committed changelog feed,
//! just as OpenChamber renders its own structured changelog.

use std::cmp::Ordering;
use std::time::Duration;

pub use fastframe_update::{
    CHECK_INTERVAL, DownloadState, Installation, Kind, Prepared, Release, Source, Unsupported,
    Updater,
};
use fastframe_update::{Prereleases, ReqwestTransport, UpdateConfig};

/// Raw changelog feed published from `main`; the app fetches it only when the
/// update dialog needs notes, so a missing network leaves the dialog usable.
pub const CHANGELOG_INDEX_URL: &str =
    "https://raw.githubusercontent.com/parthkhxndelwal/whats-rs/main/changelog/index.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteGroupKind {
    New,
    Improvements,
    Fixes,
    Misc,
}

impl NoteGroupKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Improvements => "improvements",
            Self::Fixes => "fixes",
            Self::Misc => "misc",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::New => "New",
            Self::Improvements => "Improvements",
            Self::Fixes => "Fixes",
            Self::Misc => "Misc",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteGroup {
    pub kind: NoteGroupKind,
    pub bullets: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseNotes {
    pub version: String,
    pub date: String,
    pub title: Option<String>,
    pub intro: Option<String>,
    pub groups: Vec<NoteGroup>,
}

fn version_order(version: &str) -> Option<([u64; 3], bool)> {
    let trimmed = version.trim().trim_start_matches('v');
    let (core, suffix) = match trimmed.split_once('-') {
        Some((core, suffix)) => (core, Some(suffix)),
        None => (trimmed, None),
    };
    let mut parts = core.split('.');
    let numbers = [
        parts.next()?.parse::<u64>().ok()?,
        parts.next()?.parse::<u64>().ok()?,
        parts.next()?.parse::<u64>().ok()?,
    ];
    if parts.next().is_some() {
        return None;
    }
    // A stable release sorts after its own prerelease.
    Some((numbers, suffix.is_none()))
}

fn compare_versions(left: &str, right: &str) -> Option<Ordering> {
    let left = version_order(left)?;
    let right = version_order(right)?;
    Some(left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)))
}

fn non_empty_string(value: Option<&serde_json::Value>) -> Option<String> {
    value
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// Parse `changelog/index.json`. Unknown fields are ignored; malformed entries
/// are skipped instead of taking down the whole dialog.
pub fn parse_release_notes(json: &str) -> Result<Vec<ReleaseNotes>, String> {
    let value: serde_json::Value = serde_json::from_str(json)
        .map_err(|_| "The update notes file is not valid JSON.".to_owned())?;
    let entries = value
        .as_array()
        .ok_or_else(|| "The update notes file is not a list.".to_owned())?;
    let mut releases = Vec::new();
    for entry in entries {
        let Some(object) = entry.as_object() else {
            continue;
        };
        let Some(version) = non_empty_string(object.get("version")) else {
            continue;
        };
        if version_order(&version).is_none() {
            continue;
        }
        let Some(date) = non_empty_string(object.get("date")) else {
            continue;
        };
        let Some(app) = object.get("app").and_then(serde_json::Value::as_object) else {
            continue;
        };
        let mut groups = Vec::new();
        for kind in [
            NoteGroupKind::New,
            NoteGroupKind::Improvements,
            NoteGroupKind::Fixes,
            NoteGroupKind::Misc,
        ] {
            let bullets = app
                .get(kind.key())
                .and_then(serde_json::Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::trim)
                        .filter(|bullet| !bullet.is_empty())
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if !bullets.is_empty() {
                groups.push(NoteGroup { kind, bullets });
            }
        }
        if groups.is_empty() {
            continue;
        }
        releases.push(ReleaseNotes {
            version,
            date,
            title: non_empty_string(object.get("title")),
            intro: non_empty_string(object.get("intro")),
            groups,
        });
    }
    releases.sort_by(|left, right| {
        compare_versions(&right.version, &left.version).unwrap_or(Ordering::Equal)
    });
    Ok(releases)
}

/// Select every release newer than `from` and no newer than `to`, newest first.
pub fn notes_between(releases: &[ReleaseNotes], from: &str, to: &str) -> Vec<ReleaseNotes> {
    let Some(target) = version_order(to) else {
        return Vec::new();
    };
    let source = version_order(from);
    releases
        .iter()
        .filter(|release| {
            let Some(candidate) = version_order(&release.version) else {
                return false;
            };
            if candidate > target {
                return false;
            }
            match source {
                Some(source) => candidate > source,
                None => true,
            }
        })
        .cloned()
        .collect()
}

/// Fetch release notes for the update from `from` to `to` using the same
/// proxy-aware HTTP setup as the updater. A network failure returns an error
/// the dialog can ignore while still offering the update.
pub fn fetch_update_notes(from: &str, to: &str) -> Result<Vec<ReleaseNotes>, String> {
    let client = client_builder()
        .map_err(|error| format!("{error:#}"))?
        .timeout(Duration::from_secs(10))
        .user_agent(format!("whats-rs/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| "Could not prepare the update notes request.".to_owned())?;
    let response = client
        .get(CHANGELOG_INDEX_URL)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .map_err(|_| "Could not reach the update notes server.".to_owned())?;
    if !response.status().is_success() {
        return Err(format!(
            "The update notes server answered HTTP {}.",
            response.status().as_u16()
        ));
    }
    let body = response
        .text()
        .map_err(|_| "Could not read the update notes.".to_owned())?;
    let releases = parse_release_notes(&body)?;
    Ok(notes_between(&releases, from, to))
}

/// Whether the desktop preview offers in-app updates.
pub(crate) const ENABLED: bool = true;
/// Reported by paths that do not carry update work, such as the legacy worker.
pub(crate) const DISABLED: &str = "In-app updates are unavailable in this build.";

/// How the last check for a newer release went. A release it found is
/// `App::update`, which outlives later checks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CheckState {
    /// No check has finished since the app started.
    #[default]
    Unchecked,
    Checking,
    /// GitHub answered.
    Checked,
    /// GitHub could not be asked, and why.
    Failed(String),
}

/// whats-rs's releases and the names its installations have had.
pub const CONFIG: UpdateConfig = UpdateConfig {
    // Preview builds before the rename ran as zapfast. Those copies, their
    // marker files and older `zapfast <version>` answers stay recognised.
    legacy_names: &["zapfast"],
    // The Inno Setup installer's per-user default folder. It sits beside the
    // always-checked default `Programs/whats-rs/whats-rs.exe` location.
    legacy_windows_installs: &["Programs/whats-rs Preview/whats-rs.exe"],
    publisher_key: Some(include_str!("../assets/update-public-key.hex")),
    // Additional release-signing keys trusted during a rotation. None while
    // the preview uses its first dedicated key.
    additional_publisher_keys: &[],
    // Stable builds follow published stable releases; a prerelease build also
    // considers pre-releases so it can move on to the next one or to stable.
    prereleases: Prereleases::WhenRunningPrerelease,
    ..UpdateConfig::new(
        "parthkhxndelwal/whats-rs",
        "whats-rs",
        "whats-rs",
        env!("CARGO_PKG_VERSION"),
    )
};

/// An updater on the proxy-aware reqwest client.
///
/// In proxy mode every request uses the configured HTTP CONNECT proxy. A
/// blocked preview proxy configuration refuses updates instead of leaking a
/// direct request; a direct preview may still use a proxy from the
/// environment, just as downloads do.
fn client_builder() -> anyhow::Result<reqwest::blocking::ClientBuilder> {
    crate::proxy::https_ready();
    let mut builder = reqwest::blocking::Client::builder();
    match crate::proxy::preview_proxy() {
        Err(reason) => anyhow::bail!("{reason}"),
        Ok(Some(_)) => {
            let Some(proxy) = crate::proxy::reqwest_proxy().map_err(anyhow::Error::msg)? else {
                anyhow::bail!("The configured update proxy is unavailable.");
            };
            builder = builder.proxy(proxy);
        }
        Ok(None) => {
            if let Some(proxy) = crate::proxy::reqwest_proxy().map_err(anyhow::Error::msg)? {
                builder = builder.proxy(proxy);
            }
        }
    }
    Ok(builder)
}

pub fn updater() -> anyhow::Result<Updater> {
    let builder = client_builder()?;
    Ok(Updater::new(CONFIG, ReqwestTransport::new(builder)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_config_is_valid() {
        CONFIG.validate().unwrap();
        assert_eq!(CONFIG.current_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(CONFIG.repository, "parthkhxndelwal/whats-rs");
        assert_eq!(CONFIG.app_name, "whats-rs");
        assert_eq!(CONFIG.slug, "whats-rs");
        assert_eq!(CONFIG.prereleases, Prereleases::WhenRunningPrerelease);
        assert!(CONFIG.additional_publisher_keys.is_empty());
        let key = CONFIG.publisher_key.expect("a publisher key");
        let key = key.trim();
        assert_eq!(key.len(), 64);
        assert!(
            key.bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        );
    }

    #[test]
    fn the_updater_starts_on_github() {
        let _lock = crate::proxy::PREVIEW_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        assert!(updater().unwrap().source().is_github());
    }

    #[test]
    fn a_blocked_proxy_does_not_let_updates_go_direct() {
        let _lock = crate::proxy::PREVIEW_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        struct ResetProxy;
        impl Drop for ResetProxy {
            fn drop(&mut self) {
                crate::proxy::configure("");
            }
        }
        let _reset = ResetProxy;
        crate::proxy::configure("https://unsupported.invalid:8443");
        assert!(updater().is_err());
    }

    #[test]
    fn an_http_connect_proxy_is_used_for_updates() {
        let _lock = crate::proxy::PREVIEW_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        struct ResetProxy;
        impl Drop for ResetProxy {
            fn drop(&mut self) {
                crate::proxy::configure("");
            }
        }
        let _reset = ResetProxy;
        crate::proxy::configure("http://127.0.0.1:3128");
        assert!(updater().unwrap().source().is_github());
    }

    #[test]
    fn in_app_updates_are_enabled() {
        assert!(ENABLED);
        assert!(!DISABLED.contains("disabled for the whats-rs preview"));
    }

    #[test]
    fn the_committed_changelog_feed_parses_and_selects_the_offered_release() {
        let releases = parse_release_notes(include_str!("../../changelog/index.json")).unwrap();
        assert!(releases.iter().any(|release| release.version == "1.0.0"));
        let selected = notes_between(&releases, "0.23.0-beta.1", "1.0.0");
        assert_eq!(
            selected.first().map(|release| release.version.as_str()),
            Some("1.0.0")
        );
        assert!(selected.iter().all(|release| !release.groups.is_empty()));
    }

    #[test]
    fn release_notes_parser_keeps_groups_in_order_and_ignores_junk() {
        let notes = parse_release_notes(
            r#"[
                {"version":"1.1.0","date":"2027-01-02","title":"Newer release","app":{"fixes":["Fix B"],"new":["Feature A"],"improvements":[],"misc":["Note"]}},
                {"version":"not-a-version","date":"2027-01-01","app":{"new":["Ignored"]}},
                {"version":"1.0.0","date":"2027-01-01","app":{"new":[" "]}},
                "junk"
            ]"#,
        )
        .unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].version, "1.1.0");
        assert_eq!(notes[0].title.as_deref(), Some("Newer release"));
        assert_eq!(
            notes[0].groups,
            vec![
                NoteGroup {
                    kind: NoteGroupKind::New,
                    bullets: vec!["Feature A".into()]
                },
                NoteGroup {
                    kind: NoteGroupKind::Fixes,
                    bullets: vec!["Fix B".into()]
                },
                NoteGroup {
                    kind: NoteGroupKind::Misc,
                    bullets: vec!["Note".into()]
                },
            ]
        );
        let selected = notes_between(&notes, "1.0.0", "1.1.0");
        assert_eq!(selected.len(), 1);
        assert!(notes_between(&notes, "1.1.0", "1.1.0").is_empty());
    }

    #[test]
    fn a_prerelease_current_version_still_sees_the_stable_update_notes() {
        let releases = parse_release_notes(
            r#"[{"version":"1.0.0","date":"2027-01-02","title":"Stable","app":{"new":["Ready"]}}]"#,
        )
        .unwrap();
        let selected = notes_between(&releases, "1.0.0-beta.1", "1.0.0");
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].version, "1.0.0");
    }
}
