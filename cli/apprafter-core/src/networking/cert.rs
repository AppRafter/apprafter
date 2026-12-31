// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `target cert import` (D.9): client-side X.509 RSA certificate + key validation and SSA
//! apply of the `kubernetes.io/tls` Secret without leaking PEM or private key bytes in
//! `PlanView` or serialized IPC types.

use std::fmt;

use cli_providers::cert::{build_tls_secret, expiry_status, parse_and_validate, ExpiryStatus};
use cli_providers::k8s::kubectl::APPRAFTER_CLI_FIELD_MANAGER;
use jiff::Timestamp;
use serde::Serialize;

use crate::cancel::CancellationToken;
use crate::cluster::ClusterAccess;
use crate::context::SecretString;
use crate::error::CoreResult;
use crate::kube::data::KubeDataApplied;
use crate::kube::{Kube, KubeErrorKind, KubeGet, KubeScope};
use crate::networking::{validate_dns_label, PLATFORMSTACK_NAMESPACE};
use crate::op::{ChangeAction, Plan, PlanClass, PlannedChange};
use crate::target_ref::TargetRef;

pub struct CertImportRequest {
    pub name: String,
    pub namespace: String,
    pub cert_pem: String,
    pub key_pem: SecretString,
    pub replace: bool,
}

impl fmt::Debug for CertImportRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CertImportRequest")
            .field("name", &self.name)
            .field("namespace", &self.namespace)
            .field("cert_pem", &"<elided>")
            .field("key_pem", &"<redacted>")
            .field("replace", &self.replace)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "why",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum NoCertImport {
    InvalidName { name: String, message: String },
    InvalidNamespace { namespace: String, message: String },
    EmptyCertificate,
    EmptyKey,
    InvalidPemOrMismatch { message: String },
    Expired { not_after: String },
    NotYetValid { not_before: String },
    AlreadyExists { name: String, namespace: String },
}

#[derive(Clone)]
pub struct CertImportPayload {
    pub target: TargetRef,
    pub name: String,
    pub namespace: String,
    pub cert_pem: String,
    pub key_pem: SecretString,
    pub replace: bool,
}

impl fmt::Debug for CertImportPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CertImportPayload")
            .field("target", &self.target)
            .field("name", &self.name)
            .field("namespace", &self.namespace)
            .field("cert_pem", &"<elided>")
            .field("key_pem", &"<redacted>")
            .field("replace", &self.replace)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "prepare",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum CertImportPrepared {
    Ready {
        sans: Vec<String>,
        not_after: String,
        expiry_warning: Option<String>,
        plan: Box<Plan<CertImportPayload>>,
    },
    Refused {
        why: NoCertImport,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum CertImportExecuted {
    Imported {
        name: String,
        namespace: String,
        replaced: bool,
        sans: Vec<String>,
        not_after: String,
    },
    AlreadyExists {
        name: String,
        namespace: String,
    },
    InvalidPemOrMismatch {
        message: String,
    },
    Refused {
        kind: KubeErrorKind,
    },
    Unknown,
    WrongTarget {
        expected: String,
        carried: String,
    },
}

pub fn import_prepare_with(
    kube: &dyn Kube,
    target: TargetRef,
    req: CertImportRequest,
    now: Timestamp,
    cancel: &CancellationToken,
) -> CoreResult<CertImportPrepared> {
    cancel.check()?;
    let name = req.name.trim().to_string();
    let raw_ns = req.namespace.trim();
    let namespace = if raw_ns.is_empty() {
        PLATFORMSTACK_NAMESPACE.to_string()
    } else {
        raw_ns.to_string()
    };
    if let Err(message) = validate_dns_label(&name, "Certificate name") {
        return Ok(CertImportPrepared::Refused {
            why: NoCertImport::InvalidName { name, message },
        });
    }
    if let Err(message) = validate_dns_label(&namespace, "Namespace") {
        return Ok(CertImportPrepared::Refused {
            why: NoCertImport::InvalidNamespace { namespace, message },
        });
    }
    if req.cert_pem.trim().is_empty() {
        return Ok(CertImportPrepared::Refused {
            why: NoCertImport::EmptyCertificate,
        });
    }
    if req.key_pem.expose().trim().is_empty() {
        return Ok(CertImportPrepared::Refused {
            why: NoCertImport::EmptyKey,
        });
    }

    let parsed = match parse_and_validate(&req.cert_pem, req.key_pem.expose()) {
        Ok(c) => c,
        Err(e) => {
            return Ok(CertImportPrepared::Refused {
                why: NoCertImport::InvalidPemOrMismatch {
                    message: e.to_string(),
                },
            });
        }
    };

    let expiry_warning = match expiry_status(parsed.not_before, parsed.not_after, now) {
        ExpiryStatus::Expired => {
            return Ok(CertImportPrepared::Refused {
                why: NoCertImport::Expired {
                    not_after: parsed.not_after.to_string(),
                },
            });
        }
        ExpiryStatus::NotYetValid => {
            return Ok(CertImportPrepared::Refused {
                why: NoCertImport::NotYetValid {
                    not_before: parsed.not_before.to_string(),
                },
            });
        }
        ExpiryStatus::NearExpiry { days } => Some(format!(
            "Certificate '{name}' expires in {days} days — import will proceed."
        )),
        ExpiryStatus::Ok => None,
    };

    let existing = kube.get(
        &KubeGet {
            resource: "secret",
            name: Some(&name),
            scope: KubeScope::Namespace(&namespace),
        },
        cancel,
    )?;
    if existing.is_some() && !req.replace {
        return Ok(CertImportPrepared::Refused {
            why: NoCertImport::AlreadyExists { name, namespace },
        });
    }

    let not_after = parsed.not_after.strftime("%Y-%m-%d %H:%M UTC").to_string();
    let sans_text = parsed.sans.join(", ");
    let action = if existing.is_some() || req.replace {
        ChangeAction::Update
    } else {
        ChangeAction::Create
    };
    let verb = if req.replace { "Replace" } else { "Import" };
    let plan = Box::new(Plan {
        class: PlanClass::Bounded,
        title: format!("{verb} certificate · {namespace}/{name}"),
        changes: vec![PlannedChange {
            kind: "Secret (kubernetes.io/tls)".to_string(),
            object: format!("{namespace}/{name}"),
            action,
            detail: Some(format!(
                "SANs: {sans_text} · valid until {not_after} (private key kept redacted in memory until apply)"
            )),
        }],
        payload: CertImportPayload {
            target,
            name,
            namespace,
            cert_pem: req.cert_pem,
            key_pem: req.key_pem,
            replace: req.replace,
        },
    });
    Ok(CertImportPrepared::Ready {
        sans: parsed.sans,
        not_after,
        expiry_warning,
        plan,
    })
}

pub fn import_execute_with(
    access: &ClusterAccess,
    plan: Plan<CertImportPayload>,
    cancel: &CancellationToken,
) -> CoreResult<CertImportExecuted> {
    cancel.check()?;
    let payload = plan.payload;
    if access.target().name() != payload.target.name() {
        return Ok(CertImportExecuted::WrongTarget {
            expected: access.target().name().to_string(),
            carried: payload.target.name().to_string(),
        });
    }
    if !payload.replace
        && access
            .kube()
            .get(
                &KubeGet {
                    resource: "secret",
                    name: Some(&payload.name),
                    scope: KubeScope::Namespace(&payload.namespace),
                },
                cancel,
            )?
            .is_some()
    {
        return Ok(CertImportExecuted::AlreadyExists {
            name: payload.name,
            namespace: payload.namespace,
        });
    }
    let parsed = match parse_and_validate(&payload.cert_pem, payload.key_pem.expose()) {
        Ok(c) => c,
        Err(e) => {
            return Ok(CertImportExecuted::InvalidPemOrMismatch {
                message: e.to_string(),
            });
        }
    };
    let manifest = build_tls_secret(&payload.name, &payload.namespace, &parsed);
    let not_after = parsed.not_after.strftime("%Y-%m-%d %H:%M UTC").to_string();
    let writes = access
        .kube()
        .networking_writes()
        .expect("ClusterAccess opens KubectlKube which implements KubeNetworkingWrite");
    match writes.apply_server_side(&manifest, APPRAFTER_CLI_FIELD_MANAGER, cancel)? {
        KubeDataApplied::Applied => Ok(CertImportExecuted::Imported {
            name: payload.name,
            namespace: payload.namespace,
            replaced: payload.replace,
            sans: parsed.sans,
            not_after,
        }),
        KubeDataApplied::Refused { kind } => Ok(CertImportExecuted::Refused { kind }),
        KubeDataApplied::Unknown => Ok(CertImportExecuted::Unknown),
    }
}

impl ClusterAccess {
    pub fn network_cert_import_prepare(
        &self,
        req: CertImportRequest,
        cancel: &CancellationToken,
    ) -> CoreResult<CertImportPrepared> {
        import_prepare_with(
            self.kube(),
            self.target().clone(),
            req,
            jiff::Timestamp::now(),
            cancel,
        )
    }

    pub fn network_cert_import_execute(
        &self,
        plan: Plan<CertImportPayload>,
        cancel: &CancellationToken,
    ) -> CoreResult<CertImportExecuted> {
        import_execute_with(self, plan, cancel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::test_target;
    use crate::kube::{FakeKube, FakeReply};

    const VALID_CRT: &str = include_str!("../../../cli-providers/tests/fixtures/valid.crt");
    const VALID_KEY: &str = include_str!("../../../cli-providers/tests/fixtures/valid.key");
    const OTHER_KEY: &str = include_str!("../../../cli-providers/tests/fixtures/other.key");

    #[test]
    fn cert_import_prepare_validates_keypair_excludes_key_and_enforces_replace() {
        let (_dir, target) = test_target("prod");
        let parsed = parse_and_validate(VALID_CRT, VALID_KEY).unwrap();
        let mid = parsed.not_before + (parsed.not_after - parsed.not_before) / 2;

        let kube_missing = FakeKube::new().on_get(
            &KubeGet {
                resource: "secret",
                name: Some("cf-origin"),
                scope: KubeScope::Namespace("apprafter-system"),
            },
            FakeReply::Fail {
                exit: 1,
                stderr: "Error from server (NotFound): secrets \"cf-origin\" not found\n".into(),
            },
        );
        let mismatch = import_prepare_with(
            &kube_missing,
            target.clone(),
            CertImportRequest {
                name: "cf-origin".into(),
                namespace: "apprafter-system".into(),
                cert_pem: VALID_CRT.into(),
                key_pem: SecretString::new(OTHER_KEY),
                replace: false,
            },
            mid,
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(matches!(
            mismatch,
            CertImportPrepared::Refused {
                why: NoCertImport::InvalidPemOrMismatch { .. }
            }
        ));

        let ready = import_prepare_with(
            &kube_missing,
            target.clone(),
            CertImportRequest {
                name: "cf-origin".into(),
                namespace: "apprafter-system".into(),
                cert_pem: VALID_CRT.into(),
                key_pem: SecretString::new(VALID_KEY),
                replace: false,
            },
            mid,
            &CancellationToken::new(),
        )
        .unwrap();
        let CertImportPrepared::Ready { plan, .. } = ready else {
            panic!("expected ready");
        };
        let shown = format!("{:?}", plan.payload);
        assert!(!shown.contains("BEGIN PRIVATE KEY"), "{shown}");
        assert!(!shown.contains("BEGIN RSA PRIVATE KEY"), "{shown}");
        assert!(shown.contains("<redacted>"));

        let kube_exists = FakeKube::new().on_get(
            &KubeGet {
                resource: "secret",
                name: Some("cf-origin"),
                scope: KubeScope::Namespace("apprafter-system"),
            },
            FakeReply::Out(serde_json::json!({ "metadata": { "name": "cf-origin" } }).to_string()),
        );
        let exists_err = import_prepare_with(
            &kube_exists,
            target,
            CertImportRequest {
                name: "cf-origin".into(),
                namespace: "apprafter-system".into(),
                cert_pem: VALID_CRT.into(),
                key_pem: SecretString::new(VALID_KEY),
                replace: false,
            },
            mid,
            &CancellationToken::new(),
        )
        .unwrap();
        assert!(matches!(
            exists_err,
            CertImportPrepared::Refused {
                why: NoCertImport::AlreadyExists { .. }
            }
        ));
    }
}
