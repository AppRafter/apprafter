// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The platform-scope MigrationPlan rejection wire (D.7, WI-1182): the
//! three user-facing choices and the typed prepare outcome.
//!
//! Only pending `spec.scope.type == "platform"` plans produce a held plan
//! (`prepare: "ready"`); `application`, `sourcecredential`, unknown, or
//! unnamed scopes refuse natively (`unsupported_scope`) holding no runnable
//! plan. The OS confirmation gesture (`gesture: "os"`) is always required.

use serde::{Deserialize, Serialize};

use crate::ops::PlanView;

/// Exact user-facing choices for preparing a MigrationPlan rejection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MigrationRejectForm {
    pub target: String,
    pub namespace: String,
    pub name: String,
}

/// Typed outcome of preparing a MigrationPlan rejection review.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[allow(clippy::large_enum_variant)]
pub enum MigrationRejectPrepared {
    Ready {
        detail: apprafter_core::migration::MigrationPlanDetail,
        plan: PlanView,
    },
    Refused {
        why: apprafter_core::migration::NoMigrationRejection,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{MigrationRejectForm, MigrationRejectPrepared};
    use apprafter_core::migration::NoMigrationRejection;

    #[test]
    fn reject_form_refuses_missing_choices_and_smuggled_fields() {
        assert!(serde_json::from_str::<MigrationRejectForm>(r#"{}"#).is_err());
        for smuggled in [
            r#"{"target":"prod","namespace":"apprafter-system","name":"p","phase":"rejected"}"#,
            r#"{"target":"prod","namespace":"apprafter-system","name":"p","scope":"platform"}"#,
            r#"{"target":"prod","namespace":"apprafter-system","name":"p","uid":"u","resourceVersion":"1"}"#,
        ] {
            assert!(serde_json::from_str::<MigrationRejectForm>(smuggled).is_err());
        }
        let ok: MigrationRejectForm = serde_json::from_str(
            r#"{"target":"prod","namespace":"apprafter-system","name":"platform-bump"}"#,
        )
        .unwrap();
        assert_eq!(ok.namespace, "apprafter-system");
    }

    #[test]
    fn reject_prepared_preserves_unsupported_scope_and_os_gesture() {
        let refused = MigrationRejectPrepared::Refused {
            why: NoMigrationRejection::UnsupportedScope {
                namespace: "apprafter-system".into(),
                name: "app-in-system".into(),
                observed_scope: Some("application".into()),
            },
        };
        assert_eq!(
            serde_json::to_value(&refused).unwrap(),
            json!({
                "prepare": "refused",
                "why": {
                    "why": "unsupported_scope",
                    "namespace": "apprafter-system",
                    "name": "app-in-system",
                    "observedScope": "application",
                },
            })
        );
    }

    #[cfg(feature = "ts")]
    #[test]
    fn reject_typescript_declarations_keep_tags_and_fields() {
        use ts_rs::TS;
        let cfg = ts_rs::Config::new().with_large_int("number");
        let form = MigrationRejectForm::decl(&cfg);
        assert!(form.contains("target: string") && form.contains("namespace: string"));
        let prepared = MigrationRejectPrepared::decl(&cfg);
        assert!(prepared.contains("\"prepare\": \"ready\""));
        assert!(prepared.contains("why: NoMigrationRejection"));
    }
}
