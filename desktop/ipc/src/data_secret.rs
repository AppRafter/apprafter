// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! SealedSecret IPC wire contracts (D.8c).

use serde::{Deserialize, Serialize};

use crate::ops::PlanView;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretSealEntryForm {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretSealForm {
    pub target: String,
    pub namespace: String,
    pub name: String,
    pub entries: Vec<SecretSealEntryForm>,
    pub create_namespace: bool,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub secret_type: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub stdout_only: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SecretSealPrepared {
    Ready {
        overwriting: bool,
        existing_keys: Vec<String>,
        consumer_apps: Option<Vec<String>>,
        plan: PlanView,
    },
    Refused {
        why: apprafter_core::data::secret::NoSecretSeal,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretRemoveForm {
    pub target: String,
    pub namespace: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SecretRemovePrepared {
    Ready {
        consumer_apps: Option<Vec<String>>,
        plan: PlanView,
    },
    Refused {
        why: apprafter_core::data::secret::NoSecretRemove,
    },
}

#[cfg(test)]
mod tests {
    use super::{SecretRemoveForm, SecretSealForm};
    use serde_json::json;

    #[test]
    fn secret_forms_reject_unknown_fields() {
        let bad_seal = json!({
            "target": "prod",
            "namespace": "shop",
            "name": "app-env",
            "entries": [{ "key": "A", "value": "1" }],
            "createNamespace": false,
            "extra": 1
        });
        assert!(serde_json::from_value::<SecretSealForm>(bad_seal).is_err());

        let bad_remove = json!({
            "target": "prod",
            "namespace": "shop",
            "name": "app-env",
            "yes": true
        });
        assert!(serde_json::from_value::<SecretRemoveForm>(bad_remove).is_err());
    }
}
