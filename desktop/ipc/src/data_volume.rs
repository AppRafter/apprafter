// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! SharedVolume IPC wire contracts (D.8b).

use serde::{Deserialize, Serialize};

use crate::ops::PlanView;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VolumeCreateForm {
    pub target: String,
    pub name: String,
    pub namespace: String,
    pub size: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum VolumeCreatePrepared {
    Ready {
        plan: PlanView,
    },
    Refused {
        why: apprafter_core::data::volume::NoVolumeCreate,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VolumeRemoveForm {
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
pub enum VolumeRemovePrepared {
    Ready {
        detail: apprafter_core::data::volume::SharedVolumeDetail,
        plan: PlanView,
    },
    Refused {
        why: apprafter_core::data::volume::NoVolumeRemove,
    },
}

#[cfg(test)]
mod tests {
    use super::{VolumeCreateForm, VolumeRemoveForm};
    use serde_json::json;

    #[test]
    fn volume_forms_reject_unknown_fields() {
        let bad_create = json!({
            "target": "prod",
            "name": "uploads",
            "namespace": "media",
            "size": "10Gi",
            "extra": 1
        });
        assert!(serde_json::from_value::<VolumeCreateForm>(bad_create).is_err());

        let bad_remove = json!({
            "target": "prod",
            "namespace": "media",
            "name": "uploads",
            "yes": true
        });
        assert!(serde_json::from_value::<VolumeRemoveForm>(bad_remove).is_err());
    }
}
