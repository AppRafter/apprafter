// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! WI-1159's diagnostics projections over pinned diagnostic VALUES, not rows: the pod-age
//! words, the three-way secret-rotation freshness (the same-second truncation included),
//! the public URLs the CR's own `expose` yields, the effective probe settings (defaults,
//! per-field env overrides, the derived startup, the disabled probe), the VPA sizing
//! recommendation as the CLI renders it, and the wire shapes the Desktop serialises.
//!
//! Pure over fixture CRs: no cluster, no clock (the two age-bearing seams take an
//! injected `now`), no environment.

use serde_json::{json, Value};

use super::diagnostics::{
    config_freshness, cr_diagnostics, format_pod_age, held_reconcile_facts,
    pod_predates_config_change, probe_facts, probe_facts_bounded, public_url_facts, public_urls,
    recommendation_facts, recommendation_facts_bounded, ConfigFreshness, CrDiagnostics, ProbeFact,
};

/// A pinned clock.
fn at(s: &str) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339(s)
        .unwrap()
        .with_timezone(&chrono::Utc)
}

// --- pod age words ---------------------------------------------------------------------------

#[test]
fn pod_age_words_use_the_kubectl_shorthand_at_every_scale() {
    let now = at("2026-09-03T02:00:00+00:00");
    assert_eq!(
        format_pod_age("2026-09-03T01:59:15+00:00", &now),
        "45s",
        "under a minute is seconds"
    );
    assert_eq!(
        format_pod_age("2026-09-03T01:58:30+00:00", &now),
        "1m",
        "90s is one minute, never rounded to two"
    );
    assert_eq!(
        format_pod_age("2026-09-03T01:00:00+00:00", &now),
        "1h",
        "a whole hour carries no minutes"
    );
    assert_eq!(
        format_pod_age("2026-09-03T00:59:00+00:00", &now),
        "1h1m",
        "past an hour the minutes come back"
    );
    assert_eq!(
        format_pod_age("2026-09-02T02:00:00+00:00", &now),
        "1d",
        "a whole day carries no hours"
    );
    assert_eq!(
        format_pod_age("2026-09-02T00:59:00+00:00", &now),
        "1d1h",
        "past a day the hours come back"
    );
}

#[test]
fn pod_age_words_defend_against_shape_drift_and_time_travel() {
    let now = at("2026-09-03T02:00:00+00:00");
    // An unparseable stamp echoes verbatim — the caller omits, never invents.
    assert_eq!(format_pod_age("not-a-time", &now), "not-a-time");
    // A stamp in the future clamps to zero: an age is never negative.
    assert_eq!(format_pod_age("2026-09-03T02:00:10+00:00", &now), "0s");
}

// --- the secret-rotation staleness comparison ------------------------------------------------

#[test]
fn the_staleness_comparison_answers_three_distinct_facts() {
    // Old: the pod started before the configuration last changed — it is serving the
    // previous secret values.
    assert_eq!(
        config_freshness(
            Some("2026-09-03T01:18:29Z"),
            Some("2026-09-03T01:20:00+00:00")
        ),
        ConfigFreshness::Old
    );
    // Current: started after the change.
    assert_eq!(
        config_freshness(
            Some("2026-09-03T01:20:01Z"),
            Some("2026-09-03T01:20:00+00:00")
        ),
        ConfigFreshness::Current
    );
    // Unknown — each missing side, and each unparseable side, is the conservative
    // unknown that never reads as stale:
    assert_eq!(
        config_freshness(None, Some("2026-09-03T01:20:00Z")),
        ConfigFreshness::Unknown
    );
    assert_eq!(
        config_freshness(Some("2026-09-03T01:18:29Z"), None),
        ConfigFreshness::Unknown
    );
    assert_eq!(config_freshness(None, None), ConfigFreshness::Unknown);
    assert_eq!(
        config_freshness(Some("nope"), Some("2026-09-03T01:20:00Z")),
        ConfigFreshness::Unknown
    );
    assert_eq!(
        config_freshness(Some("2026-09-03T01:18:29Z"), Some("also-nope")),
        ConfigFreshness::Unknown
    );
}

#[test]
fn a_pod_started_in_the_same_second_as_the_change_is_not_stale() {
    // THE measured corner (2.22c): `pod.status.startTime` is a metav1.Time truncated to
    // whole seconds, the operator's `changedAt` carries nanoseconds. A plain `<` reads
    // `.000000000` on the pod's side and flags every pod created in the change's own
    // second — i.e. every fresh deployment — as old. Both sides compare at the
    // resolution the apiserver actually provides, so the same second reads NOT stale.
    assert_eq!(
        config_freshness(
            Some("2026-09-03T01:18:29Z"),
            Some("2026-09-03T01:18:29.943066898+00:00")
        ),
        ConfigFreshness::Current,
        "the truncation must cost the flag, not the deployment"
    );
    // The boolean the CLI renders stays the Old arm of the same comparison.
    assert!(!pod_predates_config_change(
        Some("2026-09-03T01:18:29Z"),
        Some("2026-09-03T01:18:29.943066898+00:00")
    ));
    assert!(pod_predates_config_change(
        Some("2026-09-03T01:18:29Z"),
        Some("2026-09-03T01:20:00+00:00")
    ));
    // And unknown never reads as stale, whatever the CLI's boolean folds it to.
    assert!(!pod_predates_config_change(
        None,
        Some("2026-09-03T01:20:00+00:00")
    ));
    assert!(!pod_predates_config_change(
        Some("2026-09-03T01:18:29Z"),
        None
    ));
}

// --- public URLs -----------------------------------------------------------------------------

#[test]
fn public_urls_folds_the_effective_expose_of_a_public_workload() {
    let exposed = json!({
        "spec": {"base": {"expose": {
            "network": "public", "hostname": "app.example.com", "port": 8080
        }}}
    });
    // TLS defaults on: the platform terminates at the Gateway, and `http://` for a
    // site that answers on https reads as a misconfiguration.
    assert_eq!(
        public_urls(&exposed),
        vec!["https://app.example.com".to_string()]
    );

    // An explicit `tls: false` is the only downgrade.
    let plain = json!({
        "spec": {"base": {"expose": {
            "network": "public", "hostname": "app.example.com", "tls": false
        }}}
    });
    assert_eq!(
        public_urls(&plain),
        vec!["http://app.example.com".to_string()]
    );
}

#[test]
fn public_urls_read_every_hostname_shape_and_fold_environment_overrides() {
    // The OneOrMany union: `hostname` may be an array.
    let many = json!({
        "spec": {"base": {"expose": {
            "network": "public",
            "hostname": ["a.example.com", "b.example.com"]
        }}}
    });
    assert_eq!(
        public_urls(&many),
        vec![
            "https://a.example.com".to_string(),
            "https://b.example.com".to_string()
        ]
    );

    // Subfield override-wins: an environment naming only a hostname keeps the base
    // network, and the environment the OPERATOR selected is the one read.
    let overridden = json!({
        "status": {"environment": "prod"},
        "spec": {
            "base": {"expose": {"network": "public", "hostname": "base.example.com"}},
            "environments": {"prod": {"expose": {"hostname": "prod.example.com"}}}
        }
    });
    assert_eq!(
        public_urls(&overridden),
        vec!["https://prod.example.com".to_string()]
    );
}

#[test]
fn public_urls_serve_the_stamped_baseline_over_the_pending_spec() {
    // During a gated migration `spec` waits and `lastAppliedSpec` serves: the URL
    // reported is the one answering now.
    let cr = json!({
        "spec": {"base": {"expose": {"network": "public", "hostname": "pending.example.com"}}},
        "status": {"lastAppliedSpec": {"base": {"expose": {
            "network": "public", "hostname": "serving.example.com"
        }}}}
    });
    assert_eq!(
        public_urls(&cr),
        vec!["https://serving.example.com".to_string()]
    );
}

#[test]
fn nothing_public_yields_no_urls_and_nothing_is_invented() {
    // No expose at all.
    assert!(public_urls(&json!({})).is_empty());
    // Not public.
    assert!(public_urls(&json!({
        "spec": {"base": {"expose": {"network": "cluster", "hostname": "x.example.com"}}}
    }))
    .is_empty());
    // Public with no hostname — the webhook refuses it, so no URL exists to claim.
    assert!(public_urls(&json!({
        "spec": {"base": {"expose": {"network": "public"}}}
    }))
    .is_empty());
    // A blank hostname and a blank-array entry are the same no-hostname.
    assert!(public_urls(&json!({
        "spec": {"base": {"expose": {"network": "public", "hostname": ""}}}
    }))
    .is_empty());
    assert!(public_urls(&json!({
        "spec": {"base": {"expose": {"network": "public", "hostname": [""]}}}
    }))
    .is_empty());
    // A hostname in a shape the schema does not name is not read.
    assert!(public_urls(&json!({
        "spec": {"base": {"expose": {"network": "public", "hostname": 7}}}
    }))
    .is_empty());
}

// --- effective probes ------------------------------------------------------------------------

#[test]
fn the_probes_facts_carry_the_effective_settings_a_pod_actually_gets() {
    // One declared HTTP liveness, no readiness: the pod gets the liveness, the
    // platform's TCP readiness default (the renderer's 10s/3, renderer-side, stamped
    // nowhere), and the derived startup (the renderer's forced 5s × 60) off the
    // liveness TARGET.
    let cr = json!({
        "spec": {"base": {
            "expose": {"port": 8080},
            "probes": {"liveness": {"path": "/healthz"}}
        }}
    });
    assert_eq!(
        probe_facts(&cr),
        vec![
            ProbeFact {
                name: "liveness".into(),
                disabled: false,
                http_path: Some("/healthz".into()),
                port: Some(8080),
                period_seconds: Some(10),
                failure_threshold: Some(3),
                platform_default: false,
                derived: false,
            },
            ProbeFact {
                name: "readiness".into(),
                disabled: false,
                http_path: None,
                port: Some(8080),
                period_seconds: Some(10),
                failure_threshold: Some(3),
                platform_default: true,
                derived: false,
            },
            ProbeFact {
                name: "startup".into(),
                disabled: false,
                // The derived startup takes the LIVENESS target…
                http_path: Some("/healthz".into()),
                port: Some(8080),
                // …and neither of its two numbers: the renderer's forced pair.
                period_seconds: Some(5),
                failure_threshold: Some(60),
                platform_default: false,
                derived: true,
            },
        ]
    );
}

#[test]
fn the_probes_facts_say_disabled_and_merge_environment_fields_per_field() {
    // A declared-and-disabled liveness is SAID (`liveness disabled`), never silently
    // dropped — and a disabled liveness derives NO startup.
    let disabled = json!({
        "spec": {"base": {
            "expose": {"port": 8080},
            "probes": {"liveness": {"enabled": false}}
        }}
    });
    assert_eq!(
        probe_facts(&disabled),
        vec![
            ProbeFact {
                name: "liveness".into(),
                disabled: true,
                http_path: None,
                port: None,
                period_seconds: None,
                failure_threshold: None,
                platform_default: false,
                derived: false,
            },
            ProbeFact {
                name: "readiness".into(),
                disabled: false,
                http_path: None,
                port: Some(8080),
                period_seconds: Some(10),
                failure_threshold: Some(3),
                platform_default: true,
                derived: false,
            },
        ]
    );

    // Per-probe, per-field override-wins: the environment tunes ONE number and keeps
    // the base's path — a wholesale pick would report a path the pod does not have.
    let tuned = json!({
        "status": {"environment": "prod"},
        "spec": {
            "base": {
                "expose": {"port": 8080},
                "probes": {"liveness": {"path": "/healthz", "periodSeconds": 30}}
            },
            "environments": {"prod": {"probes": {"liveness": {"periodSeconds": 45}}}}
        }
    });
    let facts = probe_facts(&tuned);
    let liveness = facts
        .iter()
        .find(|p| p.name == "liveness")
        .expect("the liveness fact");
    assert_eq!(
        liveness.http_path.as_deref(),
        Some("/healthz"),
        "base path inherited"
    );
    assert_eq!(
        liveness.period_seconds,
        Some(45),
        "the environment's number wins"
    );
    assert_eq!(liveness.port, Some(8080));

    // A probe naming its OWN port keeps it.
    let own_port = json!({
        "spec": {"base": {
            "expose": {"port": 8080},
            "probes": {"liveness": {"port": 9090}}
        }}
    });
    let facts = probe_facts(&own_port);
    assert_eq!(facts[0].port, Some(9090));
}

#[test]
fn the_probes_facts_serve_the_stamped_baseline_and_omit_unresolvable_targets() {
    // lastAppliedSpec first: what serves is what the pod got.
    let cr = json!({
        "spec": {"base": {"expose": {"port": 8080},
                          "probes": {"liveness": {"path": "/new"}}}},
        "status": {"lastAppliedSpec": {"base": {"expose": {"port": 8080},
                                                "probes": {"liveness": {"path": "/old"}}}}}
    });
    let facts = probe_facts(&cr);
    assert_eq!(facts.len(), 3, "{facts:?}");
    assert_eq!(facts[0].http_path.as_deref(), Some("/old"), "{facts:?}");
    assert!(
        !format!("{facts:?}").contains("/new"),
        "the pending spec's path must not leak into the facts: {facts:?}"
    );

    // No expose port anywhere and no probe-declared port: the enabled liveness has no
    // target to name and is OMITTED, as is the readiness default (it needs the port
    // too) — nothing claims a probe the pod does not have.
    let portless = json!({
        "spec": {"base": {"probes": {"liveness": {"path": "/healthz"}}}}
    });
    assert!(probe_facts(&portless).is_empty());
    // No spec at all: no probes.
    assert!(probe_facts(&json!({})).is_empty());
}

// --- the VPA sizing recommendation -----------------------------------------------------------

#[test]
fn the_recommendation_renders_each_resource_the_way_it_is_read() {
    let cr = json!({"status": {"recommendedResources": {"recommendation": {
        "target": {"memory": "512Mi", "cpu": "500m"},
        "uncappedTarget": {"memory": "900Mi", "cpu": "500m"}
    }}}});
    let fact = recommendation_facts(&cr).expect("a recommendation");
    assert_eq!(fact.entries.len(), 2, "{fact:?}");
    let memory = fact
        .entries
        .iter()
        .find(|e| e.display_key == "limits.memory")
        .expect("the memory entry");
    assert_eq!(memory.target, "512Mi", "a declared quantity round-trips");
    assert_eq!(
        memory.uncapped.as_deref(),
        Some("900Mi"),
        "the uncapped value rides only when it differs"
    );
    let cpu = fact
        .entries
        .iter()
        .find(|e| e.display_key == "limits.cpu")
        .expect("the cpu entry");
    assert_eq!(cpu.target, "500m", "cpu renders in millicores below a core");
    assert_eq!(cpu.uncapped, None, "equal target and uncapped name no cap");
    assert_eq!(fact.not_applied, None);
}

#[test]
fn the_recommendation_humanises_bare_quantities_and_keeps_unparseable_ones() {
    let cr = json!({"status": {"recommendedResources": {"recommendation": {
        "target": {"memory": "183046954", "cpu": "412500000n", "gpu": "abc"}
    }}}});
    let fact = recommendation_facts(&cr).expect("a recommendation");
    let memory = fact
        .entries
        .iter()
        .find(|e| e.display_key == "limits.memory")
        .expect("the memory entry");
    assert_eq!(
        memory.target, "175Mi",
        "a bare byte count never reaches the reader raw"
    );
    let cpu = fact
        .entries
        .iter()
        .find(|e| e.display_key == "limits.cpu")
        .expect("the cpu entry");
    assert_eq!(
        cpu.target, "413m",
        "nanocores read as millicores, never as nothing"
    );
    let other = fact
        .entries
        .iter()
        .find(|e| e.display_key == "gpu")
        .expect("the unparsed entry");
    assert_eq!(
        other.target, "abc",
        "an unparseable quantity is verbatim — the only record of what VPA said"
    );
}

#[test]
fn the_recommendation_carries_the_not_applied_reason_and_absent_is_none() {
    let cr = json!({"status": {"recommendedResources": {
        "recommendation": {"target": {"memory": "512Mi"}},
        "notApplied": "autoscale off"
    }}});
    let fact = recommendation_facts(&cr).expect("a recommendation");
    assert_eq!(fact.not_applied.as_deref(), Some("autoscale off"));

    // Absent field: no recommendation, never an invented one.
    assert_eq!(recommendation_facts(&json!({})), None);
    assert_eq!(recommendation_facts(&json!({"status": {}})), None);
    // A target object with no entries: no recommendation.
    assert_eq!(
        recommendation_facts(&json!({"status": {"recommendedResources": {
            "recommendation": {"target": {}}
        }}})),
        None
    );
}

// --- the diagnostics block and its wire shape ------------------------------------------------

#[test]
fn an_empty_cr_answers_the_default_diagnostics_block() {
    // A found CR with none of the diagnostic fields present: the block EXISTS (a live
    // read always carries it) and every field is its measured absence — never an
    // invented hold, problem, recommendation, URL or probe.
    assert_eq!(
        CrDiagnostics::default(),
        CrDiagnostics {
            not_ready: None,
            problems: Vec::new(),
            recommendation: None,
            public_urls: Vec::new(),
            probes: Vec::new(),
            config_changed_at: None,
        }
    );
}

#[test]
fn the_diagnostics_wire_is_camel_case_typed_and_absent_stays_absent() {
    // The serde shape the Desktop serialises and its TypeScript reads: camelCase keys,
    // snake-case enum values — and the OLD answer's shape (no diagnostics field at all)
    // serialises to exactly the old bytes.
    let probe = ProbeFact {
        name: "startup".into(),
        disabled: false,
        http_path: Some("/healthz".into()),
        port: Some(8080),
        period_seconds: Some(5),
        failure_threshold: Some(60),
        platform_default: false,
        derived: true,
    };
    let wire = serde_json::to_value(&probe).unwrap();
    assert_eq!(wire["name"], json!("startup"));
    assert_eq!(wire["httpPath"], json!("/healthz"));
    assert_eq!(wire["port"], json!(8080));
    assert_eq!(wire["periodSeconds"], json!(5));
    assert_eq!(wire["failureThreshold"], json!(60));
    assert_eq!(wire["platformDefault"], json!(false));
    assert_eq!(wire["derived"], json!(true));

    assert_eq!(
        serde_json::to_value(ConfigFreshness::Old).unwrap(),
        json!("old"),
        "the three freshness values are stable words on the wire"
    );
    assert_eq!(
        serde_json::to_value(ConfigFreshness::Current).unwrap(),
        json!("current")
    );
    assert_eq!(
        serde_json::to_value(ConfigFreshness::Unknown).unwrap(),
        json!("unknown")
    );
}

/// The CR fixture the diagnostics projections run against: every field present, all
/// synthetic, nothing credential-shaped.
fn diagnostic_cr() -> Value {
    json!({
        "metadata": {"name": "web", "namespace": "team"},
        "spec": {"base": {"expose": {"network": "public", "hostname": "app.example.com"}}},
        "status": {
            "phase": "EnvSecretMissing",
            "conditions": [{"type": "Ready", "status": "False",
                            "reason": "EnvSecretMissing",
                            "message": "env STRIPE_KEY → secret \"appsecret/token\": no key"}],
            "recentProblems": [
                {"reason": "ReconcileFailed", "message": "render failed",
                 "firstSeen": "2026-09-01T10:00:00Z", "lastSeen": "2026-09-01T10:05:00Z",
                 "count": 3},
                {"reason": "TooOld", "message": "outside the horizon",
                 "firstSeen": "2026-08-01T10:00:00Z", "lastSeen": "2026-08-01T10:05:00Z",
                 "count": 1}
            ],
            "recommendedResources": {"recommendation": {"target": {"memory": "512Mi"}}},
            "image": {"tag": "ghcr.io/acme/web:live",
                      "resolved": "ghcr.io/acme/web@sha256:abcd",
                      "resolvedAt": "2026-09-03T01:20:00+00:00"},
            "envConfig": {"changedAt": "2026-09-03T01:20:00+00:00"}
        }
    })
}

#[test]
fn the_diagnostics_block_projects_every_field_from_one_cr() {
    let now = at("2026-09-01T10:06:00+00:00");
    let cr = diagnostic_cr();
    // Assembled exactly as the composed read assembles it.
    let d = cr_diagnostics(&cr, now); // The hold names the reason and the operator's own message.
    let hold = d.not_ready.expect("the CR is not Ready");
    assert_eq!(hold.reason, "EnvSecretMissing");
    assert!(
        hold.message.contains("appsecret/token"),
        "{:?}",
        hold.message
    );
    // The ledger's horizon applied: the in-horizon entry rides, the month-old one
    // does not (the one filter every surface shares).
    assert_eq!(d.problems.len(), 1, "{:?}", d.problems);
    assert_eq!(d.problems[0].reason, "ReconcileFailed");
    assert_eq!(d.problems[0].count, 3);
    // The recommendation rides rendered.
    let reco = d.recommendation.expect("a recommendation");
    assert_eq!(reco.entries.len(), 1);
    assert_eq!(reco.entries[0].target, "512Mi");
    // The URL the expose yields, and no probes (none declared, none expose port).
    assert_eq!(d.public_urls, vec!["https://app.example.com".to_string()]);
    assert!(d.probes.is_empty(), "{:?}", d.probes);
    // And the rotation boundary stamp the pods compare against.
    assert_eq!(
        d.config_changed_at.as_deref(),
        Some("2026-09-03T01:20:00+00:00")
    );
}

// --- the bounded Desktop boundary (the supervisor correction: 792ae432's redact) --------------

/// A historical CR whose persisted free text carries SYNTHETIC markers in every
/// credential-shaped slot. Nothing here is a real secret: each `MARKER*` token exists
/// only to prove it does not reach the Desktop payload, and the shapes around it
/// (userinfo, a signed query, a key: value pair, an unsuitable host, a probe query)
/// are the ordinary historical forms.
fn marked_cr() -> Value {
    json!({
        "metadata": {"name": "web", "namespace": "team"},
        "status": {
            "phase": "EnvSecretMissing",
            "conditions": [{"type": "Ready", "status": "False",
                            "reason": "EnvSecretMissing",
                            "message": "env DB_PASSWORD: MARKERPW; see \
                                        https://deploy:MARKERUSER@reg.example/acme?token=MARKERTOK"}],
            "recentProblems": [
                {"reason": "ReconcileFailed", "message": "render failed: cue export exited 1",
                 "firstSeen": "2026-09-01T10:00:00Z", "lastSeen": "2026-09-01T10:05:00Z",
                 "count": 3},
                {"reason": "HookRejected", "message": "webhook https://hook.example/x?sig=MARKERSIG rejected",
                 "firstSeen": "2026-09-01T10:01:00Z", "lastSeen": "2026-09-01T10:05:30Z",
                 "count": 1}
            ],
            "recommendedResources": {
                "notApplied": "upstream wrote token: MARKERNA",
                "recommendation": {
                "target": {"memory": "512Mi"}
            }},
            "lastAppliedSpec": {"base": {"expose": {
                "network": "public", "port": 8080,
                "hostname": ["app.example.com",
                             "MARKERUSER:pw@evil.example",
                             "evil.example/path?token=MARKERURL",
                             "*.wild.example",
                             "Evil.Upper.Example"]
            },
            "probes": {"liveness": {"path": "/health?token=MARKERPATH"},
                       "readiness": {"path": "/ok"}}}},
            "envConfig": {"changedAt": "2026-09-03T01:20:00+00:00"}
        }
    })
}

#[test]
fn marked_historical_free_text_is_bounded_and_ordinary_facts_stay() {
    let now = at("2026-09-01T10:06:00+00:00");
    let wire = serde_json::to_string(&cr_diagnostics(&marked_cr(), now))
        .expect("the diagnostics serialise");
    // NO marker — whatever its slot — reaches the Desktop payload.
    for marker in [
        "MARKERPW",
        "MARKERUSER",
        "MARKERTOK",
        "MARKERSIG",
        "MARKERNA",
        "MARKERPATH",
        "MARKERURL",
    ] {
        assert!(!wire.contains(marker), "{marker} rode the wire: {wire}");
    }
    // The hold's ordinary reason and its keyed prefix stay readable; the credential
    // value and everything after it are the one fail-closed marker.
    let hold = wire.contains(
        "\"notReady\":{\"reason\":\"EnvSecretMissing\",\"message\":\"env DB_PASSWORD: [redacted]\"",
    );
    assert!(hold, "the hold lost its ordinary words: {wire}");
    // The benign ledger entry rides byte-intact; the marked one keeps its ordinary
    // words and loses only the signed query.
    assert!(
        wire.contains("render failed: cue export exited 1"),
        "{wire}"
    );
    assert!(
        wire.contains("webhook https://hook.example/x?[redacted] rejected"),
        "{wire}"
    );
    // The recommendation's ordinary value stays; the not-applied reason is bounded.
    assert!(wire.contains("\"target\":\"512Mi\""), "{wire}");
    assert!(
        wire.contains("notApplied\":\"upstream wrote token: [redacted]"),
        "{wire}"
    );
    // The one suitable host rides; the probe's plain origin path stays.
    assert!(wire.contains("https://app.example.com"), "{wire}");
    assert!(wire.contains("\"httpPath\":\"/ok\""), "{wire}");
}

#[test]
fn unsuitable_public_hosts_are_omitted_whole_and_never_mangled() {
    // Admission itself demands a concrete DNS-1123 subdomain and rejects the wildcard
    // ("the wildcard is the Gateway listener's, not the route's"), so there is no
    // documented wildcard form to preserve — the boundary mirrors the admission
    // verdict: userinfo, a path, a query, uppercase and the wildcard are all just
    // unsuitable hosts, and each omits its URL whole.
    let urls = public_url_facts(&marked_cr());
    assert_eq!(
        urls,
        vec!["https://app.example.com".to_string()],
        "{urls:?}"
    );
    let wire = serde_json::to_string(&urls).unwrap();
    assert!(!wire.contains("evil"), "{wire}");
    assert!(!wire.contains("wild"), "{wire}");
    assert!(!wire.contains("Upper"), "{wire}");
}

#[test]
fn probe_paths_that_are_not_plain_origin_paths_omit_their_segment() {
    let raw = probe_facts(&marked_cr());
    let bounded = probe_facts_bounded(&marked_cr());
    // The raw projection carries what the CR says (the CLI's own boundary); the
    // bounded one declines the query-shaped path WHOLE — never rewritten, never
    // re-dressed as tcp — and keeps the plain one and the readiness default.
    assert!(raw
        .iter()
        .any(|p| p.http_path.as_deref() == Some("/health?token=MARKERPATH")));
    assert!(bounded
        .iter()
        .all(|p| p.http_path.as_deref() != Some("/health?token=MARKERPATH")));
    assert!(bounded
        .iter()
        .any(|p| p.http_path.as_deref() == Some("/ok")));
    // The DECLARED readiness (a plain origin path) is the readiness fact here — a
    // declared probe has no platform default.
    assert!(bounded
        .iter()
        .any(|p| p.name == "readiness" && p.http_path.as_deref() == Some("/ok")));
    // A path with a space or control byte is equally unsuitable; a bare tcp probe
    // (no path at all) has nothing to bound and stays.
    let odd = json!({"spec": {"base": {"expose": {"port": 80},
        "probes": {"liveness": {"path": "/x y"}, "readiness": {}}}}});
    let bounded_odd = probe_facts_bounded(&odd);
    assert!(bounded_odd
        .iter()
        .all(|p| p.http_path.is_none() || p.http_path.as_deref() == Some("/ok")));
    assert!(
        bounded_odd.iter().any(|p| p.name == "readiness"),
        "{bounded_odd:?}"
    );
}

#[test]
fn the_boundary_is_desktop_only_the_clis_raw_projections_stay_whole() {
    // The SAME marked CR through the CLI's own projections: they carry what they always
    // carried — the CLI's terminal is the CLI's boundary, and its goldens are pinned.
    // Only the Desktop payload takes the bounded answers.
    assert_eq!(
        public_urls(&marked_cr()).len(),
        5,
        "raw keeps every fold URL"
    );
    assert!(public_url_facts(&marked_cr()).len() < public_urls(&marked_cr()).len());
    let raw_hold = crate::rollup::held_reconcile(&marked_cr()).expect("held");
    assert!(
        raw_hold.message.contains("MARKERPW"),
        "{:?}",
        raw_hold.message
    );
    let bounded_hold = held_reconcile_facts(&marked_cr()).expect("held");
    assert!(
        !bounded_hold.message.contains("MARKERPW"),
        "{:?}",
        bounded_hold.message
    );
    let raw_reco = recommendation_facts(&marked_cr()).expect("reco");
    assert!(raw_reco
        .not_applied
        .as_deref()
        .unwrap()
        .contains("MARKERNA"));
    let bounded_reco = recommendation_facts_bounded(&marked_cr()).expect("reco");
    assert!(!bounded_reco
        .not_applied
        .as_deref()
        .unwrap()
        .contains("MARKERNA"));
    // The bounded recommendation's ordinary value is byte-identical to the raw one.
    assert_eq!(
        bounded_reco.entries[0].target, raw_reco.entries[0].target,
        "an ordinary quantity is untouched by the boundary"
    );
}
