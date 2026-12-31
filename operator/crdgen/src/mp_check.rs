// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Assertion R4-M3 (ADR 0074) — deny-by-default `@mp(...)` MigrationPlan
//! schema attributes on every field reachable from any CRD `spec:` in
//! `schemas/v1alpha1/*.cue`, plus a bidirectional cross-check against the
//! production `trigger_type` literals in
//! `operator/operator-controllers/migration/src/strategy.rs`.

use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

/// Every CRD root defined in `schemas/v1alpha1/` (the 9 generated CRDs plus
/// the 5 schema-only CRDs whose `spec` blocks still obey ADR 0074).
const CRD_ROOTS: &[&str] = &[
    "AccessGrant",
    "Application",
    "ExternalSurface",
    "Infrastructure",
    "InfrastructureProviderPlugin",
    "MigrationPlan",
    "PlatformStack",
    "ResourceClaim",
    "RetainedClaim",
    "ServiceProvider",
    "ServiceProviderPlugin",
    "SharedDatabase",
    "SharedVolume",
    "SourceCredential",
];

/// Valid `class` values for `@mp(gated, trigger="...", class="...")`.
const VALID_CLASSES: &[&str] = &[
    "safe",
    "requires-restart",
    "data-migration",
    "breaking",
    "security-boundary",
];

/// Triggers referenced by `@mp(gated, ...)` that are emitted outside
/// `operator/operator-controllers/migration/src/strategy.rs`. Each entry
/// carries its owning source location as a reason.
const NON_STRATEGY_TRIGGERS: &[(&str, &str)] = &[(
    "platform-classification",
    "emitted by operator/operator-controllers/platform-stack/src/reconcile.rs",
)];

/// Triggers emitted by `strategy.rs` that govern object lifecycle metadata
/// rather than a CUE `spec` field (so no `@mp(gated, ...)` field exists).
const LIFECYCLE_STRATEGY_TRIGGERS: &[(&str, &str)] = &[(
    "application-delete",
    "lifecycle gate on metadata.deletionTimestamp (WI-239), not a spec field",
)];

/// Top-level definitions reachable from CRD specs via `spec: #FooSpec` or
/// field type references.
#[derive(Debug, Clone)]
struct CueDef {
    /// Lines belonging to this definition body (excluding the `#Name:` line).
    body_lines: Vec<String>,
    /// True if the definition itself is a struct (or disjunction of structs).
    is_struct: bool,
}

/// Entry point called by `check::check()`.
pub fn check(repo_root: &Path) -> Result<Vec<String>> {
    let def_text = crate::cue::export_def_v1alpha1(repo_root)?;
    let strategy_path = repo_root.join("operator/operator-controllers/migration/src/strategy.rs");
    let strategy_text = std::fs::read_to_string(&strategy_path)
        .with_context(|| format!("read {}", strategy_path.display()))?;
    let strategy_triggers = extract_strategy_triggers(&strategy_text);
    Ok(validate_mp_attributes(&def_text, &strategy_triggers))
}

/// Pure validation entry point (directly unit-testable without shelling out).
pub fn validate_mp_attributes(def_text: &str, strategy_triggers: &BTreeSet<String>) -> Vec<String> {
    let defs = parse_top_level_defs(def_text);
    let mut errs = Vec::new();
    let mut seen_triggers: BTreeSet<String> = BTreeSet::new();

    // 1. Seed reachability queue with the `spec` body of every CRD root.
    let mut visited_defs: BTreeSet<String> = BTreeSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();

    for root in CRD_ROOTS {
        let Some(def) = defs.get(*root) else {
            errs.push(format!(
                "missing CRD definition #{root} in schemas/v1alpha1"
            ));
            continue;
        };
        if let Some((spec_inline, spec_block)) = extract_spec_field(&def.body_lines) {
            if let Some(inline) = spec_inline {
                enqueue_refs(&inline, &defs, &visited_defs, &mut queue);
            } else if let Some(block) = spec_block {
                check_struct_lines(
                    &format!("#{root}.spec"),
                    &block,
                    &defs,
                    &visited_defs,
                    &mut queue,
                    &mut seen_triggers,
                    &mut errs,
                );
            }
        } else {
            errs.push(format!("#{root} has no `spec` field"));
        }
    }

    // 2. Walk every `#Definition` transitively referenced from any `spec`.
    while let Some(def_name) = queue.pop_front() {
        if !visited_defs.insert(def_name.clone()) {
            continue;
        }
        let Some(def) = defs.get(&def_name) else {
            continue;
        };
        if !def.is_struct {
            // Alias / scalar union like `#EnvValue: string | #EnvRef` — just follow refs.
            for line in &def.body_lines {
                enqueue_refs(line, &defs, &visited_defs, &mut queue);
            }
            continue;
        }
        check_struct_lines(
            &format!("#{def_name}"),
            &def.body_lines,
            &defs,
            &visited_defs,
            &mut queue,
            &mut seen_triggers,
            &mut errs,
        );
    }

    // 3. Bidirectional trigger cross-check against `strategy.rs`.
    let non_strategy: BTreeSet<&str> = NON_STRATEGY_TRIGGERS.iter().map(|(t, _)| *t).collect();
    for trig in &seen_triggers {
        if !strategy_triggers.contains(trig) && !non_strategy.contains(trig.as_str()) {
            errs.push(format!(
                "@mp(gated) trigger `{trig}` does not exist as a production `trigger_type` in strategy.rs"
            ));
        }
    }
    let lifecycle: BTreeSet<&str> = LIFECYCLE_STRATEGY_TRIGGERS
        .iter()
        .map(|(t, _)| *t)
        .collect();
    for trig in strategy_triggers {
        if !seen_triggers.contains(trig) && !lifecycle.contains(trig.as_str()) {
            errs.push(format!(
                "production trigger `{trig}` in strategy.rs is not referenced by any @mp(gated, ...) in schemas/v1alpha1"
            ));
        }
    }

    errs.sort();
    errs.dedup();
    errs
}

/// Extract production `trigger_type: "..."` literals from `strategy.rs`
/// (everything before the first `#[cfg(test)]`).
pub fn extract_strategy_triggers(strategy_text: &str) -> BTreeSet<String> {
    let mut triggers = BTreeSet::new();
    for line in strategy_text.lines() {
        if line.trim_start().starts_with("#[cfg(test)]") {
            break;
        }
        if let Some(idx) = line.find("trigger_type:") {
            let rest = line[idx + "trigger_type:".len()..].trim_start();
            if let Some(after_q) = rest.strip_prefix('"') {
                if let Some(end_q) = after_q.find('"') {
                    let name = &after_q[..end_q];
                    if !name.is_empty() {
                        triggers.insert(name.to_string());
                    }
                }
            }
        }
    }
    triggers
}

/// Strip `//` line comments outside double-quoted strings.
fn strip_comment(line: &str) -> &str {
    let mut in_str = false;
    let mut escaped = false;
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        let b = bytes[i];
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        if b == b'"' {
            in_str = true;
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            return &line[..i];
        }
    }
    line
}

/// Return net brace depth delta `(opens - closes)` outside strings/comments.
fn brace_delta(line: &str) -> isize {
    let code = strip_comment(line);
    let mut in_str = false;
    let mut escaped = false;
    let mut delta = 0isize;
    for b in code.bytes() {
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => delta += 1,
            b'}' => delta -= 1,
            _ => {}
        }
    }
    delta
}

/// Parse top-level `#Name: ...` definitions from `cue def` output.
fn parse_top_level_defs(def_text: &str) -> BTreeMap<String, CueDef> {
    let lines: Vec<&str> = def_text.lines().collect();
    let mut defs = BTreeMap::new();
    let mut i = 0;

    while i < lines.len() {
        let raw = lines[i];
        let trimmed = strip_comment(raw).trim();
        if raw.starts_with('#') {
            if let Some((lhs, rhs)) = trimmed.split_once(':') {
                let name = lhs.trim().trim_start_matches('#').to_string();
                let rhs = rhs.trim();
                if rhs.starts_with('{') {
                    let mut depth = brace_delta(raw);
                    let mut body = Vec::new();
                    i += 1;
                    while i < lines.len() {
                        let cur = lines[i];
                        let next_depth = depth + brace_delta(cur);
                        let cur_trimmed = strip_comment(cur).trim();
                        if next_depth == 0 {
                            if cur_trimmed.contains("} | {") {
                                // Disjunction branch separator inside the same #Def:
                                // record a marker so `check_struct_lines` resets cleanly.
                                body.push("__OR_BRANCH__".to_string());
                                depth = 1;
                                i += 1;
                                continue;
                            }
                            i += 1;
                            break;
                        }
                        if cur_trimmed == "} | {" {
                            body.push("__OR_BRANCH__".to_string());
                            depth = 1;
                        } else {
                            body.push(cur.to_string());
                            depth = next_depth;
                        }
                        i += 1;
                    }
                    defs.insert(
                        name,
                        CueDef {
                            body_lines: body,
                            is_struct: true,
                        },
                    );
                    continue;
                } else {
                    defs.insert(
                        name,
                        CueDef {
                            body_lines: vec![rhs.to_string()],
                            is_struct: false,
                        },
                    );
                }
            }
        }
        i += 1;
    }

    defs
}

/// Extract the `spec:` field from a CRD definition's body.
/// Returns `(Some(type_ref), None)` for `spec: #FooSpec`, or `(None, Some(inner_lines))`
/// for an inline `spec: { ... }` block.
fn extract_spec_field(body_lines: &[String]) -> Option<(Option<String>, Option<Vec<String>>)> {
    let mut depth = 0isize;
    let mut i = 0;
    while i < body_lines.len() {
        let raw = &body_lines[i];
        let trimmed = strip_comment(raw).trim();
        if depth == 0 {
            if let Some(rest) = trimmed.strip_prefix("spec:") {
                let rhs = rest.trim();
                if rhs.starts_with('{') {
                    let mut inner = Vec::new();
                    let mut bdepth = brace_delta(raw);
                    i += 1;
                    while i < body_lines.len() && bdepth > 0 {
                        let cur = &body_lines[i];
                        let next = bdepth + brace_delta(cur);
                        if next == 0 {
                            break;
                        }
                        inner.push(cur.clone());
                        bdepth = next;
                        i += 1;
                    }
                    return Some((None, Some(inner)));
                } else {
                    return Some((Some(rhs.to_string()), None));
                }
            }
        }
        depth += brace_delta(raw);
        i += 1;
    }
    None
}

/// Check every direct field inside a struct body (recursing into inline child
/// structs and array-of-struct elements).
fn check_struct_lines(
    scope: &str,
    lines: &[String],
    defs: &BTreeMap<String, CueDef>,
    visited_defs: &BTreeSet<String>,
    queue: &mut VecDeque<String>,
    seen_triggers: &mut BTreeSet<String>,
    errs: &mut Vec<String>,
) {
    let mut i = 0;
    while i < lines.len() {
        let raw = &lines[i];
        let trimmed = strip_comment(raw).trim();
        i += 1;

        if trimmed.is_empty()
            || trimmed == "..."
            || trimmed == "__OR_BRANCH__"
            || trimmed.starts_with('#')
            || trimmed.starts_with('_')
        {
            continue;
        }

        // Parse `<field>[?]: <rhs>` or `[string]: <rhs>`.
        let Some((field_key, rhs)) = split_field_decl(trimmed) else {
            continue;
        };
        let field_path = format!("{scope}.{field_key}");

        // Does this field open a `{ ... }` block on this line?
        let delta = brace_delta(raw);
        if delta > 0 {
            let mut inner = Vec::new();
            let mut depth = delta;
            let mut closing_line = String::new();
            while i < lines.len() && depth > 0 {
                let cur = &lines[i];
                let cur_trimmed = strip_comment(cur).trim();
                let next = depth + brace_delta(cur);
                i += 1;
                if next == 0 {
                    closing_line = cur_trimmed.to_string();
                    break;
                }
                inner.push(cur.clone());
                depth = next;
            }

            // `cue def` formats `foo?: [string]: T @mp(...)` as:
            //   foo?: {
            //       [string]: T @mp(...)
            //   }
            // If the closing line carries no `@mp`, check whether the block is
            // a single map-constraint entry whose own `@mp` satisfies the field.
            let is_open_empty = inner.iter().all(|l| {
                let t = strip_comment(l).trim();
                t.is_empty() || t == "..."
            });
            let is_single_map_constraint = is_single_map_constraint_block(&inner);

            if closing_line.contains("@mp(") {
                validate_attr_on_line(&field_path, &closing_line, seen_triggers, errs);
            } else if !is_single_map_constraint {
                errs.push(format!("{field_path}: missing @mp(...) attribute"));
            }

            // Enqueue any `#Ref` on the opening line (e.g. rarely used) and
            // recurse into inner fields (unless open empty struct `{...}`).
            enqueue_refs(rhs, defs, visited_defs, queue);
            if !is_open_empty {
                check_struct_lines(
                    &field_path,
                    &inner,
                    defs,
                    visited_defs,
                    queue,
                    seen_triggers,
                    errs,
                );
            }
        } else {
            // Single-line field declaration.
            if trimmed.contains("@mp(") {
                validate_attr_on_line(&field_path, trimmed, seen_triggers, errs);
            } else {
                errs.push(format!("{field_path}: missing @mp(...) attribute"));
            }
            enqueue_refs(rhs, defs, visited_defs, queue);
        }
    }
}

/// Split a field declaration line (`foo?: bar`, `foo: bar`, `[string]: bar`)
/// into `(field_name, rhs)`. Returns `None` for non-field lines.
fn is_single_map_constraint_block(inner: &[String]) -> bool {
    let mut started = false;
    let mut depth = 0isize;
    for line in inner {
        let trimmed = strip_comment(line).trim();
        if trimmed.is_empty() {
            continue;
        }
        if !started {
            if !trimmed.starts_with("[string]:") {
                return false;
            }
            started = true;
            depth = brace_delta(line);
        } else {
            if depth == 0 {
                // A second direct field exists after the `[string]:` entry closed.
                return false;
            }
            depth += brace_delta(line);
        }
    }
    started && depth == 0
}

fn split_field_decl(line: &str) -> Option<(String, &str)> {
    // Do not split inside quotes or attribute strings.
    let before_attr = line.split("@mp(").next().unwrap_or(line).trim();
    let (lhs, rhs) = before_attr.split_once(':')?;
    let lhs = lhs.trim().trim_end_matches('?');
    if lhs.is_empty() {
        return None;
    }
    if lhs == "[string]" {
        return Some(("[*]".to_string(), rhs.trim()));
    }
    // Field names are identifier-like (letters, digits, underscore).
    if lhs.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        Some((lhs.to_string(), rhs.trim()))
    } else {
        None
    }
}

/// Find `#Ident` tokens in a type expression and enqueue them if defined.
fn enqueue_refs(
    expr: &str,
    defs: &BTreeMap<String, CueDef>,
    visited: &BTreeSet<String>,
    queue: &mut VecDeque<String>,
) {
    let bytes = expr.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            if end > start {
                let name = &expr[start..end];
                if defs.contains_key(name) && !visited.contains(name) {
                    queue.push_back(name.to_string());
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
}

/// Parse and validate `@mp(...)` on a line.
fn validate_attr_on_line(
    field_path: &str,
    line: &str,
    seen_triggers: &mut BTreeSet<String>,
    errs: &mut Vec<String>,
) {
    let Some(start) = line.find("@mp(") else {
        errs.push(format!("{field_path}: missing @mp(...) attribute"));
        return;
    };
    let rest = &line[start + "@mp(".len()..];
    let Some(end) = find_attr_close(rest) else {
        errs.push(format!("{field_path}: unclosed @mp(...) attribute"));
        return;
    };
    let inside = rest[..end].trim();
    if inside.is_empty() {
        errs.push(format!("{field_path}: empty @mp() attribute"));
        return;
    }

    // Also forbid a second `@mp(` on the same line.
    if rest[end + 1..].contains("@mp(") {
        errs.push(format!(
            "{field_path}: multiple @mp(...) attributes on one field"
        ));
        return;
    }

    let parts = split_top_level_commas(inside);
    let mode = parts[0].trim();
    let mut kv: BTreeMap<String, String> = BTreeMap::new();
    for p in &parts[1..] {
        let p = p.trim();
        let Some((k, v)) = p.split_once('=') else {
            errs.push(format!(
                "{field_path}: invalid @mp argument `{p}` (expected key=\"value\")"
            ));
            return;
        };
        let k = k.trim();
        let v = v.trim();
        let Some(unquoted) = v.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
            errs.push(format!(
                "{field_path}: @mp argument `{k}` must be double-quoted"
            ));
            return;
        };
        kv.insert(k.to_string(), unquoted.to_string());
    }

    match mode {
        "safe" | "immutable" => {
            if !kv.is_empty() {
                errs.push(format!("{field_path}: @mp({mode}) takes no arguments"));
            }
        }
        "soft" => {
            for k in kv.keys() {
                if k != "reason" {
                    errs.push(format!("{field_path}: @mp(soft) does not accept `{k}`"));
                }
            }
            if let Some(reason) = kv.get("reason") {
                if reason.trim().is_empty() {
                    errs.push(format!("{field_path}: @mp(soft) reason must be non-empty"));
                }
            }
        }
        "defer" => {
            for k in kv.keys() {
                if k != "reason" {
                    errs.push(format!("{field_path}: @mp(defer) does not accept `{k}`"));
                }
            }
            match kv.get("reason") {
                Some(r) if !r.trim().is_empty() => {}
                _ => errs.push(format!(
                    "{field_path}: @mp(defer) requires non-empty reason=\"...\""
                )),
            }
        }
        "gated" => {
            for k in kv.keys() {
                if k != "trigger" && k != "class" {
                    errs.push(format!("{field_path}: @mp(gated) does not accept `{k}`"));
                }
            }
            match kv.get("trigger") {
                Some(tr) if !tr.trim().is_empty() => {
                    for t in tr.split('|') {
                        let t = t.trim();
                        if !is_kebab_case(t) {
                            errs.push(format!(
                                "{field_path}: @mp(gated) trigger `{t}` must be non-empty kebab-case"
                            ));
                        } else {
                            seen_triggers.insert(t.to_string());
                        }
                    }
                }
                _ => errs.push(format!(
                    "{field_path}: @mp(gated) requires non-empty trigger=\"...\""
                )),
            }
            match kv.get("class") {
                Some(cl) if !cl.trim().is_empty() => {
                    for c in cl.split('|') {
                        let c = c.trim();
                        if !VALID_CLASSES.contains(&c) {
                            errs.push(format!(
                                "{field_path}: @mp(gated) invalid class `{c}` (allowed: {VALID_CLASSES:?})"
                            ));
                        }
                    }
                }
                _ => errs.push(format!(
                    "{field_path}: @mp(gated) requires non-empty class=\"...\""
                )),
            }
        }
        other => {
            errs.push(format!(
                "{field_path}: unknown @mp mode `{other}` (expected safe|immutable|soft|gated|defer)"
            ));
        }
    }
}

fn find_attr_close(s: &str) -> Option<usize> {
    let mut in_str = false;
    let mut escaped = false;
    for (idx, b) in s.bytes().enumerate() {
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b')' => return Some(idx),
            _ => {}
        }
    }
    None
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut in_str = false;
    let mut escaped = false;
    let mut start = 0;
    for (idx, b) in s.bytes().enumerate() {
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b',' => {
                out.push(&s[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

fn is_kebab_case(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && !s.ends_with('-')
        && !s.contains("--")
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_cue_fixture(extra_field: &str) -> String {
        let mut s = String::new();
        for root in CRD_ROOTS {
            if *root == "Application" {
                s.push_str(&format!(
                    "#Application: {{\n\tkind: \"Application\"\n\tspec: {{\n\t\timage?: string @mp(gated, trigger=\"image-path-change\", class=\"security-boundary\")\n{extra_field}\t}}\n}}\n"
                ));
            } else {
                s.push_str(&format!(
                    "#{root}: {{\n\tkind: \"{root}\"\n\tspec: {{\n\t\tx?: string @mp(safe)\n\t}}\n}}\n"
                ));
            }
        }
        s
    }

    #[test]
    fn valid_fixture_passes() {
        let cue = minimal_cue_fixture("");
        let triggers = BTreeSet::from(["image-path-change".to_string()]);
        assert_eq!(
            validate_mp_attributes(&cue, &triggers),
            Vec::<String>::new()
        );
    }

    #[test]
    fn unannotated_field_fails() {
        let cue = minimal_cue_fixture("\t\treplicas?: int\n");
        let triggers = BTreeSet::from(["image-path-change".to_string()]);
        let errs = validate_mp_attributes(&cue, &triggers);
        assert!(
            errs.iter()
                .any(|e| e.contains("replicas") && e.contains("missing @mp")),
            "expected missing @mp error, got {errs:?}"
        );
    }

    #[test]
    fn invalid_mode_and_class_fail() {
        let cue = minimal_cue_fixture(
            "\t\ta?: string @mp(bogus)\n\t\tb?: string @mp(gated, trigger=\"image-path-change\", class=\"critical\")\n",
        );
        let triggers = BTreeSet::from(["image-path-change".to_string()]);
        let errs = validate_mp_attributes(&cue, &triggers);
        assert!(
            errs.iter().any(|e| e.contains("unknown @mp mode")),
            "{errs:?}"
        );
        assert!(errs.iter().any(|e| e.contains("invalid class")), "{errs:?}");
    }

    #[test]
    fn defer_requires_non_empty_reason() {
        let cue = minimal_cue_fixture("\t\ta?: string @mp(defer, reason=\"\")\n");
        let triggers = BTreeSet::from(["image-path-change".to_string()]);
        let errs = validate_mp_attributes(&cue, &triggers);
        assert!(
            errs.iter().any(|e| e.contains("requires non-empty reason")),
            "{errs:?}"
        );
    }

    #[test]
    fn bidirectional_trigger_mismatch_fails() {
        let cue = minimal_cue_fixture(
            "\t\ta?: string @mp(gated, trigger=\"ghost-trigger\", class=\"data-migration\")\n",
        );
        let triggers = BTreeSet::from([
            "image-path-change".to_string(),
            "orphan-strategy-trigger".to_string(),
        ]);
        let errs = validate_mp_attributes(&cue, &triggers);
        assert!(errs.iter().any(|e| e.contains("ghost-trigger")), "{errs:?}");
        assert!(
            errs.iter().any(|e| e.contains("orphan-strategy-trigger")),
            "{errs:?}"
        );
    }

    #[test]
    fn extract_strategy_triggers_stops_at_cfg_test() {
        let src = r#"
fn detect() {
    let a = DestructiveChange { trigger_type: "real-one".to_string() };
}
#[cfg(test)]
mod tests {
    let b = DestructiveChange { trigger_type: "test-only".to_string() };
}
"#;
        assert_eq!(
            extract_strategy_triggers(src),
            BTreeSet::from(["real-one".to_string()])
        );
    }

    #[test]
    fn map_constraint_satisfies_outer_field_and_disjunctions_are_checked() {
        let cue = minimal_cue_fixture(
            "\t\tlabels?: {\n\t\t\t[string]: string @mp(safe)\n\t\t}\n\t\tdisk?: #Disk\n",
        ) + "#Disk: {\n\tsize: string @mp(soft, reason=\"expand only\")\n} | {\n\tref: string\n}\n";
        let triggers = BTreeSet::from(["image-path-change".to_string()]);
        let errs = validate_mp_attributes(&cue, &triggers);
        assert!(
            errs.iter()
                .any(|e| e.contains("#Disk.ref") && e.contains("missing @mp")),
            "{errs:?}"
        );
        assert!(!errs.iter().any(|e| e.contains("labels")), "{errs:?}");
    }

    #[test]
    fn multiline_map_of_struct_is_accepted_when_annotated_and_rejected_when_missing() {
        let ok_cue = minimal_cue_fixture(
            "\t\toverrides?: {\n\t\t\t[string]: {\n\t\t\t\tpin?: string @mp(safe)\n\t\t\t} @mp(safe)\n\t\t}\n",
        );
        let triggers = BTreeSet::from(["image-path-change".to_string()]);
        assert_eq!(
            validate_mp_attributes(&ok_cue, &triggers),
            Vec::<String>::new()
        );

        let missing_cue = minimal_cue_fixture(
            "\t\toverrides?: {\n\t\t\t[string]: {\n\t\t\t\tpin?: string @mp(safe)\n\t\t\t}\n\t\t}\n",
        );
        let errs = validate_mp_attributes(&missing_cue, &triggers);
        assert!(
            errs.iter()
                .any(|e| e.contains("overrides.[*]") && e.contains("missing @mp")),
            "expected missing @mp on overrides.[*], got {errs:?}"
        );
    }
}
