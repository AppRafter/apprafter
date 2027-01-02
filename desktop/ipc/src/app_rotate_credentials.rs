// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Wire contracts for `app rotate-credentials` (WI-1253 / D.6).

use apprafter_core::apps::rotate_credentials::{NoRotateCredentialsPlan, RotationClaimTarget};
use serde::{Deserialize, Serialize};

use crate::ops::PlanView;

/// Form sent from Desktop UI to prepare a credential rotation review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppRotateCredentialsForm {
    pub target: String,
    pub registration: String,
    pub claim: Option<String>,
}

/// Typed result completed by `op_start_app_rotate_credentials_prepare`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum AppRotateCredentialsPrepared {
    Ready {
        registration: String,
        targets: Vec<RotationClaimTarget>,
        plan: PlanView,
    },
    Refused {
        why: NoRotateCredentialsPlan,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::AppRotateCredentialsForm;

    #[test]
    fn form_serializes_camel_case_and_rejects_unknown_fields() {
        let form = AppRotateCredentialsForm {
            target: "prod".into(),
            registration: "web-prod".into(),
            claim: Some("pg".into()),
        };
        let wire = serde_json::to_value(form).unwrap();
        assert_eq!(
            wire,
            json!({
                "target": "prod",
                "registration": "web-prod",
                "claim": "pg"
            })
        );
        assert!(serde_json::from_str::<AppRotateCredentialsForm>(
            r#"{"target":"prod","registration":"web-prod","claim":null}"#
        )
        .is_ok());
        assert!(serde_json::from_str::<AppRotateCredentialsForm>(
            r#"{"target":"prod","registration":"web-prod","claim":null,"namespace":"extra"}"#
        )
        .is_err());
    }
}
