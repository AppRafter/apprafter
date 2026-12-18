// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Networking domain modules (`target ip`, `target domain`, `target cert`,
//! `target firewall`, `platform egress` — D.9):
//! read-only inventory + detail queries and guarded bounded/destructive
//! mutation prepare/execute plans shared between CLI and AppRafter Desktop.

pub mod cert;
pub mod domain;
pub mod egress;
pub mod firewall;

pub use cert::{
    import_execute_with, import_prepare_with, CertImportExecuted, CertImportPayload,
    CertImportPrepared, CertImportRequest, NoCertImport,
};
pub use domain::{
    add_execute_with, add_prepare_with, apps_using_domain, hostname_matches_domain, list_with,
    remove_execute_with, remove_prepare_with, validate_apex_domain, CertExpiryKind,
    DomainAddExecuted, DomainAddPayload, DomainAddPrepared, DomainAddRequest, DomainRemoveExecuted,
    DomainRemovePayload, DomainRemovePrepared, DomainRow, FirewallPosture, ImportedCertRow,
    NetworkingDomainsReport, NoDomainAdd, NoDomainRemove,
};
pub use egress::{
    egress_field_appears_git_managed, set_execute_with, set_prepare_with, show_with, EgressProfile,
    EgressSetExecuted, EgressSetPayload, EgressSetPrepared, EgressStatus,
};
pub use firewall::{
    execute_cloudflare_origin, prepare_cloudflare_origin, public_ip_read, FirewallApplied,
    FirewallToggleExecuted, FirewallToggleOutcome, FirewallTogglePayload, FirewallTogglePrepared,
    NoFirewallToggle, TargetPublicIpReport, TargetPublicIpState,
};

pub(crate) const PLATFORMSTACK_NAME: &str = "default";
pub(crate) const PLATFORMSTACK_NAMESPACE: &str = "apprafter-system";

pub(crate) fn valid_dns_label(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 63
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

pub(crate) fn validate_dns_label(name: &str, what: &str) -> Result<(), String> {
    if !valid_dns_label(name) {
        return Err(format!(
            "{what} '{name}' must be 1-63 chars, lower-case [a-z0-9-], no leading/trailing dash."
        ));
    }
    Ok(())
}
