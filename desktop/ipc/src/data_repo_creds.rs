// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! SourceCredential IPC wire contracts (D.8d / WI-1197).

use serde::{Deserialize, Serialize};

use crate::ops::PlanView;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepoCredsAddForm {
    pub target: String,
    pub name: String,
    pub url_prefix: String,
    pub auth_type: String,
    pub username: String,
    pub skip_validation: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RepoCredsAddPrepared {
    Ready {
        git_prefix: String,
        inferred_registry_host: Option<String>,
        plan: PlanView,
    },
    Refused {
        why: apprafter_core::data::repo_creds::NoRepoCredsAdd,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepoCredsRotateForm {
    pub target: String,
    pub name: String,
    pub skip_validation: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RepoCredsRotatePrepared {
    Ready {
        plan: PlanView,
    },
    Refused {
        why: apprafter_core::data::repo_creds::NoRepoCredsRotate,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepoCredsRemoveForm {
    pub target: String,
    pub name: String,
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum RepoCredsRemovePrepared {
    Ready {
        plan: PlanView,
    },
    Refused {
        why: apprafter_core::data::repo_creds::NoRepoCredsRemove,
    },
}

#[cfg(test)]
mod tests {
    use super::{RepoCredsAddForm, RepoCredsRemoveForm, RepoCredsRotateForm};
    use serde_json::json;

    #[test]
    fn repo_creds_forms_reject_unknown_fields() {
        let bad_add = json!({
            "target": "prod",
            "name": "gh-main",
            "urlPrefix": "https://github.com/acme",
            "authType": "pat",
            "username": "git",
            "skipValidation": false,
            "extra": 1
        });
        assert!(serde_json::from_value::<RepoCredsAddForm>(bad_add).is_err());

        let bad_rotate = json!({
            "target": "prod",
            "name": "gh-main",
            "skipValidation": false,
            "admin": true
        });
        assert!(serde_json::from_value::<RepoCredsRotateForm>(bad_rotate).is_err());

        let bad_remove = json!({
            "target": "prod",
            "name": "gh-main",
            "force": false,
            "yes": true
        });
        assert!(serde_json::from_value::<RepoCredsRemoveForm>(bad_remove).is_err());
    }
}
