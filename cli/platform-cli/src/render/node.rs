// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! `apprafter node status`'s words (D.5 overview B5): the core's [`NodeSwapState`] as the
//! command printed it before the core existed — the verdict, the SSH banner, each field
//! labelled `[api]` / `[ssh]`, `unknown` for a field nobody answered. The report's reasons for
//! a group it could not read (`NodeStatusReport::{api_unread, config_unread, ssh_unread}`) are
//! the desktop's to word; the CLI prints none, as before, but for the probe bound d5-f
//! added (`bound_warning`: a limit hit is never unsaid).

use apprafter_core::node::{Field, NodeSwapState, SshUnread, SwapProvisionState};
use cli_providers::hetzner_cloud::SKIP_NODE_SWAP_ENV;

/// The CLI's words for a field (moved from `Field::render`, B5: the renderer owns them).
trait Shown {
    fn render(&self) -> &str;
}

impl Shown for Field {
    /// Renders the field body: the value, or the literal `unknown`.
    fn render(&self) -> &str {
        match self {
            Field::Known(v) => v.as_str(),
            Field::Unknown => "unknown",
        }
    }
}

/// One-line human verdict for a [`SwapProvisionState`].
fn state_verdict(state: &SwapProvisionState) -> String {
    match state {
        SwapProvisionState::Active { size: Some(sz) } => {
            format!("swap active ({sz}) — NoSwap for pods")
        }
        SwapProvisionState::Active { size: None } => "swap active — NoSwap for pods".to_string(),
        SwapProvisionState::SkippedByEnv => {
            format!("swap skipped by env ({SKIP_NODE_SWAP_ENV}) — node runs cushionless by request")
        }
        SwapProvisionState::Ineligible { detail } => {
            format!("ineligible ({detail}) — upgrade k3s to ≥1.34, then run `apprafter node prep`")
        }
        SwapProvisionState::EligibleNotApplied => {
            "eligible, not applied — run `apprafter node prep`".to_string()
        }
        SwapProvisionState::ProvisionFailed { detail } => {
            format!("swap step failed at provision ({detail}) — node started cushionless; re-run `apprafter node prep`")
        }
        SwapProvisionState::OrphanSwapfile => {
            "orphan /swapfile (present but not active and not in fstab) — `apprafter node prep` removes it before a clean re-provision".to_string()
        }
        SwapProvisionState::Unknown => {
            "state unknown — could not reach the node over SSH and no other signal".to_string()
        }
    }
}

/// The PURE renderer (design decision 6): a [`NodeSwapState`] → a
/// human-readable report. Every field line is labelled with its SOURCE
/// (`[api]` / `[ssh]`) so a partial (SSH-down) result reads cleanly; the
/// SSH-derived fields print `unknown` on degradation, with a leading banner
/// noting SSH was unavailable. No IO — unit-testable in full.
pub(crate) fn render_status(s: &NodeSwapState) -> String {
    let mut out = String::new();
    let node = s.node_name.as_deref().unwrap_or("<unknown>");
    out.push_str(&format!("Node swap status for {node}\n"));
    out.push_str(&format!("  {}\n", state_verdict(&s.state)));
    if !s.ssh_available {
        out.push_str(
            "  ⚠ SSH unavailable — the [ssh] fields below could not be read (shown as `unknown`); \
             the [api] fields are still authoritative.\n",
        );
    }
    out.push('\n');
    // kube-API fields (available without SSH).
    out.push_str(&format!(
        "  [api] kubeletVersion : {}\n",
        s.kubelet_version.render()
    ));
    out.push_str(&format!(
        "  [api] failSwapOn     : {}\n",
        s.fail_swap_on.render()
    ));
    out.push_str(&format!(
        "  [api] swapBehavior   : {}\n",
        s.swap_behavior.render()
    ));
    out.push_str(&format!(
        "  [api] swap.capacity  : {}\n",
        s.swap_capacity.render()
    ));
    // SSH fields (unknown when degraded).
    out.push_str(&format!("  [ssh] swapon         : {}\n", s.swapon.render()));
    out.push_str(&format!(
        "  [ssh] vm.swappiness  : {}\n",
        s.swappiness.render()
    ));
    out.push_str(&format!(
        "  [ssh] GOMEMLIMIT     : {}\n",
        s.gomemlimit.render()
    ));
    out.push_str(&format!(
        "  [ssh] provision      : {}\n",
        s.provision_breadcrumb.render()
    ));
    out
}

/// The one `[ssh]` reason the CLI prints (D.5-f, critic round: never mask a limit): each probe
/// is bounded by the request timeout and a 2 s grace (Deviation 9), and a node that hits the
/// bound says so on stderr. Every other reason stays unprinted, as before the core (B5); the
/// desktop words each.
pub(crate) fn bound_warning(why: Option<&SshUnread>) -> Option<String> {
    match why {
        Some(SshUnread::NoAnswer { secs }) => Some(format!(
            "warning: the node did not answer over SSH within {secs} s (the request timeout and \
             a 2 s grace); the [ssh] fields it did not answer read `unknown`"
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- (d) node status pure renderer (design decision 6) --------------

    /// A fully-populated (SSH-up) `NodeSwapState` in a given `state`.
    fn full_state(state: SwapProvisionState) -> NodeSwapState {
        NodeSwapState {
            node_name: Some("node-1".into()),
            ssh_available: true,
            state,
            fail_swap_on: Field::Known("false".into()),
            swap_behavior: Field::Known("NoSwap".into()),
            swap_capacity: Field::Known("4294967296".into()),
            kubelet_version: Field::Known("v1.35.5+k3s1".into()),
            swapon: Field::Known("/swapfile file 4G 0B -2".into()),
            swappiness: Field::Known("10".into()),
            gomemlimit: Field::Known("2GiB".into()),
            provision_breadcrumb: Field::Known("applied: swap 4096 MiB".into()),
        }
    }

    #[test]
    fn render_status_labels_every_field_with_its_source() {
        let out = render_status(&full_state(SwapProvisionState::Active {
            size: Some("4G".into()),
        }));
        // kube-API fields are `[api]`, SSH fields `[ssh]`.
        assert!(out.contains("[api] kubeletVersion"), "{out}");
        assert!(out.contains("[api] failSwapOn"), "{out}");
        assert!(out.contains("[api] swapBehavior"), "{out}");
        assert!(out.contains("[api] swap.capacity"), "{out}");
        assert!(out.contains("[ssh] swapon"), "{out}");
        assert!(out.contains("[ssh] vm.swappiness"), "{out}");
        assert!(out.contains("[ssh] GOMEMLIMIT"), "{out}");
        assert!(out.contains("[ssh] provision"), "{out}");
    }

    #[test]
    fn render_status_active_states_size() {
        let out = render_status(&full_state(SwapProvisionState::Active {
            size: Some("4G".into()),
        }));
        assert!(out.contains("swap active (4G)"), "{out}");
        assert!(out.contains("NoSwap for pods"), "{out}");
    }

    #[test]
    fn render_status_skipped_by_env_names_the_hook() {
        let out = render_status(&full_state(SwapProvisionState::SkippedByEnv));
        assert!(out.contains("swap skipped by env"), "{out}");
        assert!(out.contains(SKIP_NODE_SWAP_ENV), "{out}");
    }

    #[test]
    fn render_status_ineligible_tells_upgrade() {
        let out = render_status(&full_state(SwapProvisionState::Ineligible {
            detail: "k8s <1.34".into(),
        }));
        assert!(out.contains("ineligible"), "{out}");
        assert!(out.contains("1.34"), "{out}");
        assert!(
            out.to_lowercase().contains("upgrade"),
            "ineligible verdict must tell the user to UPGRADE k3s: {out}"
        );
    }

    #[test]
    fn render_status_eligible_not_applied_points_at_node_prep() {
        let out = render_status(&full_state(SwapProvisionState::EligibleNotApplied));
        assert!(out.contains("eligible, not applied"), "{out}");
        assert!(out.contains("apprafter node prep"), "{out}");
    }

    #[test]
    fn render_status_provision_failed_verdict() {
        let out = render_status(&full_state(SwapProvisionState::ProvisionFailed {
            detail: "swap step errored at provision".into(),
        }));
        assert!(out.contains("swap step failed at provision"), "{out}");
        assert!(out.contains("cushionless"), "{out}");
    }

    #[test]
    fn render_status_orphan_verdict() {
        let out = render_status(&full_state(SwapProvisionState::OrphanSwapfile));
        assert!(out.to_lowercase().contains("orphan"), "{out}");
        assert!(out.contains("/swapfile"), "{out}");
    }

    #[test]
    fn render_status_degrades_when_ssh_unavailable() {
        // SSH down: the [api] fields still render (they are Known), every
        // [ssh] field is Unknown → `unknown`, and a banner flags it.
        let s = NodeSwapState {
            node_name: Some("node-1".into()),
            ssh_available: false,
            state: SwapProvisionState::Unknown,
            fail_swap_on: Field::Known("false".into()),
            swap_behavior: Field::Known("NoSwap".into()),
            swap_capacity: Field::Known("4294967296".into()),
            kubelet_version: Field::Known("v1.35.5+k3s1".into()),
            swapon: Field::Unknown,
            swappiness: Field::Unknown,
            gomemlimit: Field::Unknown,
            provision_breadcrumb: Field::Unknown,
        };
        let out = render_status(&s);
        // Degradation banner present.
        assert!(
            out.contains("SSH unavailable"),
            "a degraded result must banner that SSH was unavailable: {out}"
        );
        // [api] fields still authoritative.
        assert!(out.contains("v1.35.5+k3s1"), "{out}");
        assert!(out.contains("[api] failSwapOn     : false"), "{out}");
        // Every [ssh] field renders `unknown`.
        assert!(out.contains("[ssh] swapon         : unknown"), "{out}");
        assert!(out.contains("[ssh] vm.swappiness  : unknown"), "{out}");
        assert!(out.contains("[ssh] GOMEMLIMIT     : unknown"), "{out}");
        assert!(out.contains("[ssh] provision      : unknown"), "{out}");
    }

    #[test]
    fn render_api_known_ssh_unknown_shows_api_values_not_all_unknown() {
        // Q10 core: when the kube-API fields (read via the cached out-of-cluster
        // kubeconfig) are KNOWN but SSH is DOWN, the report renders the api
        // values — SSH being down no longer forces the api fields unknown, so
        // the result is NOT all-unknown. This mirrors the shape
        // `probe_node_swap_state` assembles when the kubeconfig answered but the
        // SSH probe did not connect.
        let s = NodeSwapState {
            node_name: Some("node-1".into()),
            ssh_available: false,
            state: SwapProvisionState::Active {
                size: Some("4G".into()),
            },
            fail_swap_on: Field::Known("false".into()),
            swap_behavior: Field::Known("NoSwap".into()),
            swap_capacity: Field::Known("4294967296".into()),
            kubelet_version: Field::Known("v1.35.5+k3s1".into()),
            swapon: Field::Unknown,
            swappiness: Field::Unknown,
            gomemlimit: Field::Unknown,
            provision_breadcrumb: Field::Unknown,
        };
        let out = render_status(&s);
        // The [api] fields render their real values (NOT `unknown`).
        assert!(out.contains("[api] kubeletVersion : v1.35.5+k3s1"), "{out}");
        assert!(out.contains("[api] failSwapOn     : false"), "{out}");
        assert!(out.contains("[api] swapBehavior   : NoSwap"), "{out}");
        assert!(out.contains("[api] swap.capacity  : 4294967296"), "{out}");
        // No [api] line degraded to `unknown` (the whole point of Q10).
        assert!(
            !out.contains("[api] kubeletVersion : unknown"),
            "api kubeletVersion must NOT be unknown when SSH is down: {out}"
        );
        // The [ssh] fields, by contrast, ARE unknown (SSH genuinely down).
        assert!(out.contains("[ssh] swapon         : unknown"), "{out}");
        assert!(out.contains("SSH unavailable"), "{out}");
    }

    #[test]
    fn render_status_active_without_a_size_omits_the_parenthetical() {
        let out = render_status(&full_state(SwapProvisionState::Active { size: None }));
        assert!(out.contains("swap active — NoSwap for pods"), "{out}");
        assert!(
            !out.contains("swap active ("),
            "an unknown size must not render an empty parenthetical: {out}"
        );
    }

    /// B5: a node neither the kube API nor SSH named is `<unknown>` in the header, as before
    /// the core (the report carries `None`).
    #[test]
    fn render_status_names_a_node_nobody_named_unknown() {
        let mut s = full_state(SwapProvisionState::Unknown);
        s.node_name = None;
        let out = render_status(&s);
        assert!(out.starts_with("Node swap status for <unknown>\n"), "{out}");
    }

    /// Deviation 17 (never mask a limit): hitting the probe bound d5-f added says so on
    /// stderr; any other `[ssh]` reason prints nothing, as before the core (B5).
    #[test]
    fn the_probe_bound_is_named_when_hit_and_nothing_else_is() {
        let hit = bound_warning(Some(&SshUnread::NoAnswer { secs: 12 })).expect("a warning");
        assert!(
            hit.starts_with("warning: the node did not answer over SSH within 12 s"),
            "{hit}"
        );
        assert_eq!(bound_warning(Some(&SshUnread::HostUnknown)), None);
        assert_eq!(bound_warning(None), None);
    }
}
