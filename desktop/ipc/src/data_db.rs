// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! SharedDatabase IPC wire contracts (D.8a).

use serde::{Deserialize, Serialize};

use crate::ops::PlanView;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DbCreateForm {
    pub target: String,
    pub name: String,
    pub namespace: String,
    pub db_type: String,
    pub size: Option<String>,
    pub extensions: Vec<String>,
    pub persistent: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum DbCreatePrepared {
    Ready {
        plan: PlanView,
    },
    Refused {
        why: apprafter_core::data::db::NoDbCreate,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DbRemoveForm {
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
#[allow(clippy::large_enum_variant)]
pub enum DbRemovePrepared {
    Ready {
        detail: apprafter_core::data::db::SharedDatabaseDetail,
        plan: PlanView,
    },
    Refused {
        why: apprafter_core::data::db::NoDbRemove,
    },
}

#[cfg(test)]
mod tests {
    use super::{DbCreateForm, DbRemoveForm};
    use serde_json::json;

    #[test]
    fn db_forms_reject_unknown_fields() {
        let bad_create = json!({
            "target": "prod",
            "name": "analytics",
            "namespace": "shop",
            "dbType": "pg",
            "size": "small",
            "extensions": [],
            "persistent": false,
            "extra": true
        });
        assert!(serde_json::from_value::<DbCreateForm>(bad_create).is_err());

        let bad_remove = json!({
            "target": "prod",
            "namespace": "shop",
            "name": "analytics",
            "force": true
        });
        assert!(serde_json::from_value::<DbRemoveForm>(bad_remove).is_err());
    }
}
