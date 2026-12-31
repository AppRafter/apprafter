// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Run `cue` as a subprocess, mirroring `cli-providers/build.rs`:
//! the bare `cue` on PATH, falling back to `nix run nixpkgs#cue --`.
//! ADR 0047 R4: the generator + CI + the drift gate must agree on one
//! cue version for the byte-compare to be reproducible.

use anyhow::{bail, Context, Result};
use serde_json::{Map, Value};
use std::path::Path;
use std::process::{Command, Stdio};

fn run_cue(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let explicit = std::env::var_os("CUE").or_else(|| std::env::var_os("CUE_BIN"));
    let first = match &explicit {
        Some(bin) => Command::new(bin)
            .args(args)
            .current_dir(dir)
            .stdin(Stdio::null())
            .output(),
        None => Command::new("cue")
            .args(args)
            .current_dir(dir)
            .stdin(Stdio::null())
            .output(),
    };
    let out = match first {
        Ok(o) => o,
        Err(_) if explicit.is_some() => {
            bail!(
                "configured CUE/CUE_BIN ({:?}) failed to spawn",
                explicit.unwrap()
            );
        }
        Err(_) => {
            let mut nix: Vec<&str> = vec!["run", "nixpkgs#cue", "--"];
            nix.extend_from_slice(args);
            Command::new("nix")
                .args(&nix)
                .current_dir(dir)
                .stdin(Stdio::null())
                .output()
                .context(
                    "neither `cue` nor `nix run nixpkgs#cue` is on PATH \
                     (install cue v0.10+ or run under `nix develop`)",
                )?
        }
    };
    if !out.status.success() {
        bail!(
            "cue {:?} failed (exit {:?}):\n{}",
            args,
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(out.stdout)
}

/// Evaluate `cue def ./schemas/v1alpha1` so field attributes such as
/// `@mp(...)` are preserved (OpenAPI export strips them).
pub fn export_def_v1alpha1(repo_root: &Path) -> Result<String> {
    let bytes = run_cue(repo_root, &["def", "./schemas/v1alpha1"])?;
    String::from_utf8(bytes).context("cue def output is not valid UTF-8")
}

/// Export the `v1alpha1` package as OpenAPI; return `components.schemas`.
pub fn export_schemas(repo_root: &Path) -> Result<Map<String, Value>> {
    let bytes = run_cue(
        repo_root,
        &["export", "./schemas/v1alpha1", "--out", "openapi"],
    )?;
    let v: Value = serde_json::from_slice(&bytes).context("parse cue openapi output")?;
    v.get("components")
        .and_then(|c| c.get("schemas"))
        .and_then(Value::as_object)
        .cloned()
        .context("cue openapi output missing components.schemas")
}

/// Export the `_crdMetas` map (kind → CRD-envelope metadata). It lives in
/// `schemas/crdmeta`, NOT `schemas/v1alpha1`, so crdgen metadata never
/// reaches the cue-cmp-bundled schema (ADR 0047; schemas/crdmeta/meta.cue).
pub fn export_crd_metas(repo_root: &Path) -> Result<Map<String, Value>> {
    let bytes = run_cue(
        repo_root,
        &[
            "export",
            "./schemas/crdmeta",
            "-e",
            "_crdMetas",
            "--out",
            "json",
        ],
    )?;
    let v: Value = serde_json::from_slice(&bytes).context("parse _crdMetas")?;
    v.as_object().cloned().context("_crdMetas is not an object")
}
