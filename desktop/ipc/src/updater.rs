// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Wire types for the in-app updater (`update_check` and `update_install`).

use serde::{Deserialize, Serialize};

/// Result of checking the published Desktop update feed for a newer release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    /// Currently running Desktop package version.
    pub current_version: String,
    /// Whether a newer release version is available.
    pub available: bool,
    /// Latest announced version when `available` is `true`.
    pub latest_version: Option<String>,
    /// Release publish timestamp when present in the update feed.
    pub published_at: Option<String>,
    /// Release notes text attached to the update manifest.
    pub notes: Option<String>,
    /// Whether this installation can self-install updates inside the app.
    pub can_auto_install: bool,
    /// Human-readable status note (for example on dev builds or `.deb`/`.rpm` installs).
    pub message: Option<String>,
}

/// Request payload for installing an update previously discovered by `update_check`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UpdateInstallArgs {
    /// Exact version returned by `update_check` that the user confirmed installing.
    pub expected_version: String,
    /// Whether the app should relaunch after applying the update.
    pub relaunch: bool,
}

/// Settlement returned when an in-app update has been applied cleanly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UpdateInstallResult {
    /// Version that was downloaded, signature-verified, and installed.
    pub installed_version: String,
    /// Whether the app scheduled a restart following installation.
    pub relaunching: bool,
}

#[cfg(test)]
mod tests {
    use super::{UpdateCheck, UpdateInstallArgs, UpdateInstallResult};

    #[test]
    fn update_check_round_trips_camel_case_json() {
        let sample = UpdateCheck {
            current_version: "0.1.0".into(),
            available: true,
            latest_version: Some("0.1.1".into()),
            published_at: Some("2026-12-16T00:00:00Z".into()),
            notes: Some("Bug fixes".into()),
            can_auto_install: true,
            message: None,
        };
        let value = serde_json::to_value(&sample).unwrap();
        assert_eq!(value["currentVersion"], "0.1.0");
        assert_eq!(value["latestVersion"], "0.1.1");
        assert_eq!(value["canAutoInstall"], true);
        let decoded: UpdateCheck = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, sample);
    }

    #[test]
    fn update_install_round_trips_camel_case_json() {
        let args = UpdateInstallArgs {
            expected_version: "0.1.1".into(),
            relaunch: true,
        };
        let args_json = serde_json::to_value(&args).unwrap();
        assert_eq!(args_json["expectedVersion"], "0.1.1");
        let decoded_args: UpdateInstallArgs = serde_json::from_value(args_json).unwrap();
        assert_eq!(decoded_args, args);

        let result = UpdateInstallResult {
            installed_version: "0.1.1".into(),
            relaunching: true,
        };
        let result_json = serde_json::to_value(&result).unwrap();
        assert_eq!(result_json["installedVersion"], "0.1.1");
        let decoded_result: UpdateInstallResult = serde_json::from_value(result_json).unwrap();
        assert_eq!(decoded_result, result);
    }
}
