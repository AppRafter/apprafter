// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Pure-Rust, read-only Linux ELF and PAM ABI preflight (`WI-638`).
//!
//! Before the app shows the system password field, reads public ELF metadata on
//! disk (`DT_NEEDED`, `DT_SONAME`, `DT_RPATH`, `DT_RUNPATH`, `.gnu.version_d`,
//! `.gnu.version_r`), `/proc/self/maps`, and the winning PAM auth stack (`auth`
//! rows only) to detect symbol-version incompatibilities — such as an app
//! whose resident `libc.so.6` defines up to `GLIBC_2.42` while a host PAM
//! module or one of its transitive dependencies requires `GLIBC_2.43` —
//! without calling `pam_start`, `pam_authenticate`, `dlopen`, `getpwuid_r`, or
//! spawning any subprocess.
//!
//! Fail-closed by construction: missing, deleted, unreadable, truncated,
//! malformed, cyclic, or otherwise unverifiable metadata is NEVER accepted as
//! compatibility and returns `Err(UnavailableReason::PamAbiIncompatible)`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use apprafter_desktop_ipc::UnavailableReason;

/// Maximum ELF bytes read from a single binary/shared library on disk (64 MiB).
const MAX_ELF_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum PAM config/include bytes read from disk (256 KiB).
const MAX_TEXT_BYTES: u64 = 256 * 1024;
/// Maximum `/proc/self/maps` bytes read (16 MiB).
const MAX_MAPS_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum recursive PAM `@include` / `include` / `substack` depth.
const MAX_INCLUDE_DEPTH: usize = 5;
/// Maximum transitive ELF objects walked per preflight check.
const MAX_OBJECTS_WALKED: usize = 256;
/// Maximum entries iterated inside any dynamic/version table.
const MAX_TABLE_ENTRIES: usize = 65_536;

const ELF_MAGIC: [u8; 4] = *b"\x7fELF";
const ELFCLASS32: u8 = 1;
const ELFCLASS64: u8 = 2;
const ELFDATA2LSB: u8 = 1;
const ELFDATA2MSB: u8 = 2;

const SHT_STRTAB: u32 = 3;
const SHT_DYNAMIC: u32 = 6;
const SHT_GNU_VERDEF: u32 = 0x6fff_fffd;
const SHT_GNU_VERNEED: u32 = 0x6fff_fffe;

const DT_NULL: u64 = 0;
const DT_NEEDED: u64 = 1;
const DT_SONAME: u64 = 14;
const DT_RPATH: u64 = 15;
const DT_RUNPATH: u64 = 29;

const VER_FLG_BASE: u16 = 0x1;

const PAM_TYPES: [&str; 4] = ["auth", "account", "session", "password"];

/// Default relative PAM module search directories under `root`.
const DEFAULT_PAM_MODULE_DIRS: &[&str] = &[
    "run/current-system/sw/lib/security",
    #[cfg(target_arch = "x86_64")]
    "usr/lib/x86_64-linux-gnu/security",
    #[cfg(target_arch = "x86_64")]
    "lib/x86_64-linux-gnu/security",
    #[cfg(target_arch = "aarch64")]
    "usr/lib/aarch64-linux-gnu/security",
    #[cfg(target_arch = "aarch64")]
    "lib/aarch64-linux-gnu/security",
    "usr/lib64/security",
    "lib64/security",
    "usr/lib/security",
    "lib/security",
];

/// Default relative library search directories under `root` for non-resident `DT_NEEDED` deps.
const DEFAULT_LIB_DIRS: &[&str] = &[
    "run/current-system/sw/lib",
    #[cfg(target_arch = "x86_64")]
    "usr/lib/x86_64-linux-gnu",
    #[cfg(target_arch = "x86_64")]
    "lib/x86_64-linux-gnu",
    #[cfg(target_arch = "aarch64")]
    "usr/lib/aarch64-linux-gnu",
    #[cfg(target_arch = "aarch64")]
    "lib/aarch64-linux-gnu",
    "usr/lib64",
    "lib64",
    "usr/lib",
    "lib",
];

/// Outcome of the static preflight (internal classification; both `Incompatible` and
/// `Unknown` fail closed as `Err(UnavailableReason::PamAbiIncompatible)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AbiVerdict {
    Compatible,
    Incompatible(String),
    Unknown(String),
}

/// Inputs for one preflight check.
pub(crate) struct PreflightInput<'a> {
    pub root: &'a Path,
    pub service: &'a str,
    pub maps_text: Option<&'a str>,
    pub ld_library_path: Option<&'a OsStr>,
    pub pam_module_dirs: &'a [&'a str],
}

/// Public entry point used by `Pam` in production: reads `/proc/self/maps` and the process's
/// `LD_LIBRARY_PATH` fresh on every check (never trusts any stale cached diagnostic).
pub(crate) fn check_system_pam_abi(root: &Path, service: &str) -> Result<(), UnavailableReason> {
    let maps = read_bounded_text(Path::new("/proc/self/maps"), MAX_MAPS_BYTES).ok();
    let ld_library_path = std::env::var_os("LD_LIBRARY_PATH");
    let verdict = check_pam_abi(PreflightInput {
        root,
        service,
        maps_text: maps.as_deref(),
        ld_library_path: ld_library_path.as_deref(),
        pam_module_dirs: DEFAULT_PAM_MODULE_DIRS,
    });
    match verdict {
        AbiVerdict::Compatible => Ok(()),
        AbiVerdict::Incompatible(detail) => {
            tracing::warn!(%service, %detail, "PAM ABI preflight rejected incompatible runtime");
            Err(UnavailableReason::PamAbiIncompatible)
        }
        AbiVerdict::Unknown(detail) => {
            tracing::warn!(%service, %detail, "PAM ABI preflight could not verify runtime compatibility (failing closed)");
            Err(UnavailableReason::PamAbiIncompatible)
        }
    }
}

/// Core preflight pipeline (pure over injected `maps_text` and owned `root` directory).
pub(crate) fn check_pam_abi(input: PreflightInput<'_>) -> AbiVerdict {
    let Some(maps_text) = input.maps_text else {
        return AbiVerdict::Unknown("resident library map (/proc/self/maps) unavailable".into());
    };
    let parsed_maps = parse_proc_maps(maps_text);
    if parsed_maps.deleted_libc {
        return AbiVerdict::Unknown(
            "process holds a deleted resident libc mapping; ABI compatibility cannot be trusted"
                .into(),
        );
    }
    let mut elf_cache: BTreeMap<PathBuf, Result<ElfMeta, String>> = BTreeMap::new();
    let resident_map = match build_resident_map(input.root, &parsed_maps.so_paths, &mut elf_cache) {
        Ok(map) => map,
        Err(reason) => return AbiVerdict::Unknown(reason),
    };
    if !resident_map
        .keys()
        .any(|soname| soname.starts_with("libc.so."))
    {
        return AbiVerdict::Unknown(
            "no readable libc.so.* provider in the resident library map".into(),
        );
    }

    let modules = match collect_auth_modules(input.root, input.service) {
        Ok(modules) => modules,
        Err(verdict) => return verdict,
    };

    let search_env = build_search_env(input.root, input.ld_library_path, &resident_map);
    let mut visited_files: BTreeSet<PathBuf> = BTreeSet::new();
    let mut queue: VecDeque<PathBuf> = VecDeque::new();

    for entry in modules {
        match resolve_pam_module(
            input.root,
            &entry.module,
            input.pam_module_dirs,
            &resident_map,
        ) {
            Some(path) => {
                if visited_files.insert(path.clone()) {
                    queue.push_back(path);
                }
            }
            None if entry.optional_if_missing => {}
            None => {
                return AbiVerdict::Incompatible(format!(
                    "PAM module {} required by {} not found",
                    entry.module, entry.source
                ));
            }
        }
    }

    let mut walked = 0_usize;
    while let Some(path) = queue.pop_front() {
        walked += 1;
        if walked > MAX_OBJECTS_WALKED {
            return AbiVerdict::Unknown(
                "PAM transitive dependency graph exceeded object cap".into(),
            );
        }
        let meta = match load_elf_cached(&path, &mut elf_cache) {
            Ok(meta) => meta.clone(),
            Err(err) => {
                return AbiVerdict::Unknown(format!(
                    "could not read ELF metadata of {}: {err}",
                    path.display()
                ));
            }
        };

        // Resolve non-resident DT_NEEDED dependencies of this object on disk.
        let mut local_map: BTreeMap<String, PathBuf> = BTreeMap::new();
        for soname in &meta.needed {
            if let Some(resident) = resident_map.get(soname) {
                local_map.insert(soname.clone(), resident.clone());
                continue;
            }
            let Some(found) = resolve_needed_library(input.root, soname, &path, &meta, &search_env)
            else {
                return AbiVerdict::Unknown(format!(
                    "dependency {soname} required by {} could not be resolved",
                    path.display()
                ));
            };
            local_map.insert(soname.clone(), found.clone());
            if visited_files.insert(found.clone()) {
                queue.push_back(found);
            }
        }

        // Check every required version token: resident provider map ALWAYS wins when the
        // process already loads that soname, so a newer libc alongside a PAM module cannot
        // hide an older resident libc (the false-negative trap).
        for (provider_soname, required_token) in &meta.needed_versions {
            let provider_path = resident_map
                .get(provider_soname)
                .or_else(|| local_map.get(provider_soname))
                .or_else(|| {
                    // Bare soname match against resident map if provider_soname has a directory.
                    Path::new(provider_soname)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .and_then(|base| resident_map.get(base))
                });
            let Some(provider_path) = provider_path else {
                return AbiVerdict::Unknown(format!(
                    "no provider found for {provider_soname} ({required_token}) required by {}",
                    path.display()
                ));
            };
            let provider_meta = match load_elf_cached(provider_path, &mut elf_cache) {
                Ok(meta) => meta,
                Err(err) => {
                    return AbiVerdict::Unknown(format!(
                        "could not read version definitions of {}: {err}",
                        provider_path.display()
                    ));
                }
            };
            // Exact symbol-version definition membership only — numeric >= would be unsound.
            if !provider_meta.defined_versions.contains(required_token) {
                return AbiVerdict::Incompatible(format!(
                    "{} requires {} ({}) which {} does not define",
                    path.display(),
                    required_token,
                    provider_soname,
                    provider_path.display()
                ));
            }
        }
    }

    AbiVerdict::Compatible
}

// ---------------------------------------------------------------------------
// /proc/self/maps and resident provider indexing
// ---------------------------------------------------------------------------

#[derive(Debug, Default, PartialEq, Eq)]
struct ParsedMaps {
    so_paths: Vec<PathBuf>,
    deleted_libc: bool,
}

fn is_shared_object_name(name: &str) -> bool {
    name.ends_with(".so") || name.contains(".so.")
}

fn is_libc_name(name: &str) -> bool {
    name.starts_with("libc.so.")
}

fn parse_proc_maps(text: &str) -> ParsedMaps {
    let mut seen = BTreeSet::new();
    let mut so_paths = Vec::new();
    let mut deleted_libc = false;

    for raw in text.lines() {
        let mut fields = raw.split_whitespace();
        // /proc/<pid>/maps has 5 fixed columns before an optional pathname.
        for _ in 0..5 {
            if fields.next().is_none() {
                continue;
            }
        }
        let rest: Vec<&str> = fields.collect();
        if rest.is_empty() {
            continue;
        }
        let path_str = rest.join(" ");
        if !path_str.starts_with('/') {
            continue;
        }
        if let Some(clean) = path_str.strip_suffix(" (deleted)") {
            if let Some(base) = Path::new(clean).file_name().and_then(|s| s.to_str()) {
                if is_libc_name(base) {
                    deleted_libc = true;
                }
            }
            continue;
        }
        let Some(base) = Path::new(&path_str).file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !is_shared_object_name(base) {
            continue;
        }
        if seen.insert(path_str.clone()) {
            so_paths.push(PathBuf::from(path_str));
        }
    }

    ParsedMaps {
        so_paths,
        deleted_libc,
    }
}

fn build_resident_map(
    root: &Path,
    raw_paths: &[PathBuf],
    elf_cache: &mut BTreeMap<PathBuf, Result<ElfMeta, String>>,
) -> Result<BTreeMap<String, PathBuf>, String> {
    let mut map = BTreeMap::new();
    for raw in raw_paths {
        let Some(confined) = confine_existing_file(root, raw) else {
            if raw
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(is_libc_name)
            {
                return Err(format!(
                    "resident libc {} is missing or outside root",
                    raw.display()
                ));
            }
            continue;
        };
        let meta = match load_elf_cached(&confined, elf_cache) {
            Ok(meta) => meta.clone(),
            Err(err) => {
                if raw
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(is_libc_name)
                {
                    return Err(format!(
                        "resident libc {} metadata unreadable: {err}",
                        confined.display()
                    ));
                }
                continue;
            }
        };
        if let Some(soname) = &meta.soname {
            map.entry(soname.clone())
                .or_insert_with(|| confined.clone());
        }
        if let Some(base) = confined.file_name().and_then(|s| s.to_str()) {
            map.entry(base.to_owned()).or_insert(confined);
        }
    }
    Ok(map)
}

// ---------------------------------------------------------------------------
// PAM auth-stack parser and include expander
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct AuthModuleRef {
    module: String,
    optional_if_missing: bool,
    source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ParsedStackItem {
    Module {
        module: String,
        optional_if_missing: bool,
        line: usize,
        source: String,
    },
    Include {
        target: String,
        line: usize,
        source: String,
    },
    Malformed {
        line: usize,
        source: String,
        detail: String,
    },
}

fn logical_pam_lines(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut acc = String::new();
    let mut start_line = 0_usize;

    for (idx, raw) in text.lines().enumerate() {
        let lineno = idx + 1;
        let trimmed_start = raw.trim_start();
        if acc.is_empty() && (trimmed_start.is_empty() || trimmed_start.starts_with('#')) {
            continue;
        }
        if acc.is_empty() {
            start_line = lineno;
        }
        // Strip inline comments only when they do not carry a trailing line continuation,
        // or strip comments after joining: standard pam.conf treats trailing `\` outside `#`
        // comments as line continuation.
        let no_cr = raw.strip_suffix('\r').unwrap_or(raw);
        let without_comment = no_cr.split('#').next().unwrap_or("");
        let trimmed_end = without_comment.trim_end();
        if let Some(prefix) = trimmed_end.strip_suffix('\\') {
            acc.push_str(prefix);
            acc.push(' ');
        } else {
            acc.push_str(trimmed_end);
            let final_line = acc.trim().to_owned();
            acc.clear();
            if !final_line.is_empty() {
                out.push((start_line, final_line));
            }
        }
    }
    if !acc.trim().is_empty() {
        out.push((start_line, acc.trim().to_owned()));
    }
    out
}

fn parse_pam_stack(text: &str, source: &str) -> Vec<ParsedStackItem> {
    let mut items = Vec::new();
    for (lineno, line) in logical_pam_lines(text) {
        let mut fields: Vec<&str> = line.split_whitespace().collect();
        if fields.is_empty() {
            continue;
        }
        if fields[0] == "@include" {
            if fields.len() == 2 {
                items.push(ParsedStackItem::Include {
                    target: fields[1].to_owned(),
                    line: lineno,
                    source: source.to_owned(),
                });
            } else {
                items.push(ParsedStackItem::Malformed {
                    line: lineno,
                    source: source.to_owned(),
                    detail: "@include requires exactly one target".into(),
                });
            }
            continue;
        }

        // Handle leading `-auth` (suppress missing-module syslog) or standalone `- auth`.
        let mut optional_if_missing = false;
        if fields[0] == "-" {
            if fields.len() < 2 {
                items.push(ParsedStackItem::Malformed {
                    line: lineno,
                    source: source.to_owned(),
                    detail: "standalone '-' marker without row type".into(),
                });
                continue;
            }
            optional_if_missing = true;
            fields.remove(0);
        } else if let Some(stripped) = fields[0].strip_prefix('-') {
            optional_if_missing = true;
            fields[0] = stripped;
        }

        if !PAM_TYPES.contains(&fields[0]) {
            items.push(ParsedStackItem::Malformed {
                line: lineno,
                source: source.to_owned(),
                detail: format!("unknown PAM row type '{}'", fields[0]),
            });
            continue;
        }
        // Only `auth` rows run during pam_authenticate; account/session/password are out of scope.
        if fields[0] != "auth" {
            continue;
        }

        let mut rest = fields[1..].to_vec();
        if rest.is_empty() {
            items.push(ParsedStackItem::Malformed {
                line: lineno,
                source: source.to_owned(),
                detail: "auth row without control or module".into(),
            });
            continue;
        }

        if matches!(rest[0], "include" | "substack") {
            if rest.len() == 2 {
                items.push(ParsedStackItem::Include {
                    target: rest[1].to_owned(),
                    line: lineno,
                    source: source.to_owned(),
                });
            } else {
                items.push(ParsedStackItem::Malformed {
                    line: lineno,
                    source: source.to_owned(),
                    detail: format!("{} requires a single target", rest[0]),
                });
            }
            continue;
        }

        if rest[0].starts_with('[') {
            let mut closed = false;
            while !rest.is_empty() {
                let tok = rest.remove(0);
                if tok.contains(']') {
                    closed = true;
                    break;
                }
            }
            if !closed {
                items.push(ParsedStackItem::Malformed {
                    line: lineno,
                    source: source.to_owned(),
                    detail: "unclosed bracketed PAM control expression".into(),
                });
                continue;
            }
        } else {
            rest.remove(0);
        }

        if rest.is_empty() {
            items.push(ParsedStackItem::Malformed {
                line: lineno,
                source: source.to_owned(),
                detail: "auth row without module path".into(),
            });
            continue;
        }

        items.push(ParsedStackItem::Module {
            module: rest[0].to_owned(),
            optional_if_missing,
            line: lineno,
            source: format!("{source}:{lineno}"),
        });
    }
    items
}

fn find_pam_stack_file(root: &Path, target: &str, relative_to: Option<&Path>) -> Option<PathBuf> {
    if target.is_empty() || target.contains('\0') {
        return None;
    }
    if Path::new(target).is_absolute() {
        return confine_existing_file(root, Path::new(target));
    }
    if let Some(dir) = relative_to {
        let candidate = dir.join(target);
        if let Some(confined) = confine_existing_file(root, &candidate) {
            return Some(confined);
        }
    }
    for dir in super::pam::SERVICE_DIRS {
        let candidate = root.join(dir).join(target);
        if let Some(confined) = confine_existing_file(root, &candidate) {
            return Some(confined);
        }
    }
    None
}

fn collect_auth_modules(root: &Path, service: &str) -> Result<Vec<AuthModuleRef>, AbiVerdict> {
    if service.is_empty()
        || service.contains('/')
        || service.contains('\\')
        || service == "."
        || service == ".."
    {
        return Err(AbiVerdict::Unknown(format!(
            "invalid PAM service name '{service}'"
        )));
    }
    let Some(stack_path) = find_pam_stack_file(root, service, None) else {
        return Err(AbiVerdict::Unknown(format!(
            "PAM service '{service}' not readable under {}",
            root.display()
        )));
    };
    let mut visited = BTreeSet::new();
    let mut modules = Vec::new();
    expand_stack_file(root, &stack_path, 0, &mut visited, &mut modules)?;
    if modules.is_empty() {
        return Err(AbiVerdict::Unknown(format!(
            "PAM auth stack for '{service}' expanded to zero auth modules"
        )));
    }
    Ok(modules)
}

fn expand_stack_file(
    root: &Path,
    stack_path: &Path,
    depth: usize,
    active_includes: &mut BTreeSet<PathBuf>,
    out: &mut Vec<AuthModuleRef>,
) -> Result<(), AbiVerdict> {
    if depth > MAX_INCLUDE_DEPTH {
        return Err(AbiVerdict::Unknown(format!(
            "PAM include depth exceeded at {}",
            stack_path.display()
        )));
    }
    let canonical = canonical_within_root(root, stack_path)
        .ok_or_else(|| AbiVerdict::Unknown(format!("unreadable stack {}", stack_path.display())))?;
    if !active_includes.insert(canonical.clone()) {
        return Err(AbiVerdict::Unknown(format!(
            "cyclic PAM include at {}",
            stack_path.display()
        )));
    }
    let text = read_bounded_text(&canonical, MAX_TEXT_BYTES).map_err(|e| {
        AbiVerdict::Unknown(format!(
            "could not read PAM stack {}: {e}",
            canonical.display()
        ))
    })?;
    let source = canonical.display().to_string();
    for item in parse_pam_stack(&text, &source) {
        match item {
            ParsedStackItem::Module {
                module,
                optional_if_missing,
                line: _,
                source,
            } => {
                out.push(AuthModuleRef {
                    module,
                    optional_if_missing,
                    source,
                });
            }
            ParsedStackItem::Include {
                target,
                line,
                source,
            } => {
                let Some(next_path) = find_pam_stack_file(root, &target, canonical.parent()) else {
                    return Err(AbiVerdict::Unknown(format!(
                        "{source}:{line}: included PAM stack '{target}' not found or unreadable"
                    )));
                };
                expand_stack_file(root, &next_path, depth + 1, active_includes, out)?;
            }
            ParsedStackItem::Malformed {
                line,
                source,
                detail,
            } => {
                return Err(AbiVerdict::Unknown(format!(
                    "{source}:{line}: malformed PAM auth row: {detail}"
                )));
            }
        }
    }
    active_includes.remove(&canonical);
    Ok(())
}

// ---------------------------------------------------------------------------
// Path confinement and search-path resolution
// ---------------------------------------------------------------------------

struct SearchEnv {
    ld_library_path: Vec<PathBuf>,
    resident_dirs: Vec<PathBuf>,
    ld_so_conf_dirs: Vec<PathBuf>,
    system_dirs: Vec<PathBuf>,
}

fn lexically_clean(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push("/"),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::Normal(s) => out.push(s),
        }
    }
    Some(out)
}

fn confine_path(root: &Path, raw: &Path) -> Option<PathBuf> {
    if root == Path::new("/") {
        let cleaned = lexically_clean(raw)?;
        return cleaned.is_absolute().then_some(cleaned);
    }
    let root_clean = lexically_clean(root)?;
    let candidate = if raw.starts_with(root) || raw.starts_with(&root_clean) {
        lexically_clean(raw)?
    } else if raw.is_absolute() {
        let stripped = raw.strip_prefix("/").ok()?;
        lexically_clean(&root_clean.join(stripped))?
    } else {
        lexically_clean(&root_clean.join(raw))?
    };
    candidate.starts_with(&root_clean).then_some(candidate)
}

fn canonical_within_root(root: &Path, candidate: &Path) -> Option<PathBuf> {
    let confined = confine_path(root, candidate)?;
    let meta = fs::metadata(&confined).ok()?;
    if !meta.is_file() {
        return None;
    }
    if root == Path::new("/") {
        return Some(confined);
    }
    // Check symlinks cannot escape an owned fixture root.
    let real_root = fs::canonicalize(root).ok()?;
    let real_path = fs::canonicalize(&confined).ok()?;
    real_path.starts_with(&real_root).then_some(confined)
}

fn confine_existing_file(root: &Path, candidate: &Path) -> Option<PathBuf> {
    canonical_within_root(root, candidate)
}

fn confine_existing_dir(root: &Path, candidate: &Path) -> Option<PathBuf> {
    let confined = confine_path(root, candidate)?;
    let meta = fs::metadata(&confined).ok()?;
    if !meta.is_dir() {
        return None;
    }
    if root == Path::new("/") {
        return Some(confined);
    }
    let real_root = fs::canonicalize(root).ok()?;
    let real_dir = fs::canonicalize(&confined).ok()?;
    real_dir.starts_with(&real_root).then_some(confined)
}

fn push_unique_dir(out: &mut Vec<PathBuf>, root: &Path, raw: &Path) {
    if let Some(dir) = confine_existing_dir(root, raw) {
        if !out.contains(&dir) {
            out.push(dir);
        }
    }
}

fn split_search_paths(root: &Path, spec: Option<&OsStr>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let Some(spec) = spec else {
        return dirs;
    };
    for part in spec.as_bytes().split(|&b| b == b':') {
        if part.is_empty() {
            continue;
        }
        let path = Path::new(OsStr::from_bytes(part));
        push_unique_dir(&mut dirs, root, path);
    }
    dirs
}

fn expand_rpath_list(root: &Path, entries: &[String], origin_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in entries {
        if entry.is_empty() {
            continue;
        }
        let mut expanded = entry.clone();
        if expanded.contains("$ORIGIN") || expanded.contains("${ORIGIN}") {
            let Some(origin) = origin_dir else {
                continue;
            };
            let origin_str = origin.to_string_lossy();
            expanded = expanded
                .replace("${ORIGIN}", &origin_str)
                .replace("$ORIGIN", &origin_str);
        }
        push_unique_dir(&mut out, root, Path::new(&expanded));
    }
    out
}

fn read_ld_so_conf_dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let conf_target = root.join("etc/ld.so.conf");
    let Some(conf_path) = confine_existing_file(root, &conf_target) else {
        return dirs;
    };
    let Ok(text) = read_bounded_text(&conf_path, MAX_TEXT_BYTES) else {
        return dirs;
    };
    let conf_dir = conf_path.parent().unwrap_or(root);
    parse_ld_so_conf(root, conf_dir, &text, &mut dirs, 0);
    dirs
}

fn parse_ld_so_conf(
    root: &Path,
    conf_dir: &Path,
    text: &str,
    dirs: &mut Vec<PathBuf>,
    depth: usize,
) {
    if depth > 2 {
        return;
    }
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(pattern) = line.strip_prefix("include ") {
            let pat = pattern.trim();
            if let Some(dir_part) = Path::new(pat).parent() {
                if let Some(suffix) = Path::new(pat).file_name().and_then(|s| s.to_str()) {
                    let base = if Path::new(pat).is_absolute() {
                        dir_part.to_path_buf()
                    } else {
                        conf_dir.join(dir_part)
                    };
                    if let Some(dir_path) = confine_existing_dir(root, &base) {
                        if let Ok(entries) = fs::read_dir(dir_path) {
                            let mut files: Vec<PathBuf> =
                                entries.flatten().map(|e| e.path()).collect();
                            files.sort();
                            for file in files {
                                let matches = if suffix == "*.conf" {
                                    file.extension().is_some_and(|e| e == "conf")
                                } else {
                                    file.file_name().and_then(|n| n.to_str()) == Some(suffix)
                                };
                                if matches && file.is_file() {
                                    if let Ok(sub) = read_bounded_text(&file, MAX_TEXT_BYTES) {
                                        let sub_dir = file.parent().unwrap_or(conf_dir);
                                        parse_ld_so_conf(root, sub_dir, &sub, dirs, depth + 1);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            continue;
        }
        push_unique_dir(dirs, root, Path::new(line));
    }
}

fn build_search_env(
    root: &Path,
    ld_library_path: Option<&OsStr>,
    resident_map: &BTreeMap<String, PathBuf>,
) -> SearchEnv {
    let mut resident_dirs = Vec::new();
    for path in resident_map.values() {
        if let Some(parent) = path.parent() {
            push_unique_dir(&mut resident_dirs, root, parent);
        }
    }
    let mut system_dirs = Vec::new();
    for rel in DEFAULT_LIB_DIRS {
        push_unique_dir(&mut system_dirs, root, &root.join(rel));
    }
    SearchEnv {
        ld_library_path: split_search_paths(root, ld_library_path),
        resident_dirs,
        ld_so_conf_dirs: read_ld_so_conf_dirs(root),
        system_dirs,
    }
}

fn resolve_pam_module(
    root: &Path,
    module: &str,
    pam_module_dirs: &[&str],
    resident_map: &BTreeMap<String, PathBuf>,
) -> Option<PathBuf> {
    if module.is_empty() || module.contains('\0') {
        return None;
    }
    if module.contains('/') {
        return confine_existing_file(root, Path::new(module));
    }
    for dir in pam_module_dirs {
        let candidate = root.join(dir.trim_start_matches('/')).join(module);
        if let Some(found) = confine_existing_file(root, &candidate) {
            return Some(found);
        }
    }
    // Check `<resident_libpam_dir>/security/<module>` (typical Nix/distribution layout).
    for (soname, lib_path) in resident_map {
        if soname.starts_with("libpam.so") {
            if let Some(parent) = lib_path.parent() {
                let candidate = parent.join("security").join(module);
                if let Some(found) = confine_existing_file(root, &candidate) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn resolve_needed_library(
    root: &Path,
    soname: &str,
    requester_path: &Path,
    requester_meta: &ElfMeta,
    search_env: &SearchEnv,
) -> Option<PathBuf> {
    if soname.contains('/') {
        return confine_existing_file(root, Path::new(soname));
    }
    let origin = requester_path.parent();
    // ELF search order:
    // 1. DT_RPATH (only when DT_RUNPATH is absent)
    if requester_meta.runpath.is_empty() {
        for dir in expand_rpath_list(root, &requester_meta.rpath, origin) {
            if let Some(found) = confine_existing_file(root, &dir.join(soname)) {
                return Some(found);
            }
        }
    }
    // 2. LD_LIBRARY_PATH
    for dir in &search_env.ld_library_path {
        if let Some(found) = confine_existing_file(root, &dir.join(soname)) {
            return Some(found);
        }
    }
    // 3. DT_RUNPATH
    for dir in expand_rpath_list(root, &requester_meta.runpath, origin) {
        if let Some(found) = confine_existing_file(root, &dir.join(soname)) {
            return Some(found);
        }
    }
    // 4. Resident library dirs + /etc/ld.so.conf + standard dirs
    for dirs in [
        &search_env.resident_dirs,
        &search_env.ld_so_conf_dirs,
        &search_env.system_dirs,
    ] {
        for dir in dirs {
            if let Some(found) = confine_existing_file(root, &dir.join(soname)) {
                return Some(found);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Bounded file reads and pure-Rust ELF32/ELF64 parser
// ---------------------------------------------------------------------------

fn read_bounded_bytes(path: &Path, max_bytes: u64) -> Result<Vec<u8>, String> {
    let meta = fs::metadata(path).map_err(|e| format!("metadata error: {e}"))?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    if meta.len() > max_bytes {
        return Err(format!("file exceeds {max_bytes} byte limit"));
    }
    let file = File::open(path).map_err(|e| format!("open error: {e}"))?;
    let mut buf = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    let n = file
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("read error: {e}"))?;
    if u64::try_from(n).unwrap_or(u64::MAX) > max_bytes {
        return Err(format!("file exceeds {max_bytes} byte limit"));
    }
    Ok(buf)
}

fn read_bounded_text(path: &Path, max_bytes: u64) -> Result<String, String> {
    let file = File::open(path).map_err(|e| format!("open error: {e}"))?;
    let mut buf = Vec::new();
    let n = file
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("read error: {e}"))?;
    if u64::try_from(n).unwrap_or(u64::MAX) > max_bytes {
        return Err(format!("file exceeds {max_bytes} byte limit"));
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn load_elf_cached<'a>(
    path: &Path,
    cache: &'a mut BTreeMap<PathBuf, Result<ElfMeta, String>>,
) -> Result<&'a ElfMeta, &'a str> {
    if !cache.contains_key(path) {
        let parsed = read_bounded_bytes(path, MAX_ELF_BYTES).and_then(|bytes| parse_elf(&bytes));
        cache.insert(path.to_path_buf(), parsed);
    }
    match cache.get(path) {
        Some(Ok(meta)) => Ok(meta),
        Some(Err(err)) => Err(err.as_str()),
        None => unreachable!(),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ElfMeta {
    pub soname: Option<String>,
    pub needed: Vec<String>,
    pub rpath: Vec<String>,
    pub runpath: Vec<String>,
    pub defined_versions: BTreeSet<String>,
    pub needed_versions: Vec<(String, String)>,
}

#[derive(Clone, Copy)]
struct Cursor<'a> {
    bytes: &'a [u8],
    little_endian: bool,
}

impl<'a> Cursor<'a> {
    fn slice(self, off: usize, len: usize) -> Result<&'a [u8], String> {
        let end = off.checked_add(len).ok_or("offset overflow")?;
        self.bytes
            .get(off..end)
            .ok_or_else(|| "truncated ELF".to_owned())
    }

    fn u16(self, off: usize) -> Result<u16, String> {
        let b: [u8; 2] = self
            .slice(off, 2)?
            .try_into()
            .map_err(|_| "truncated u16")?;
        Ok(if self.little_endian {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    }

    fn u32(self, off: usize) -> Result<u32, String> {
        let b: [u8; 4] = self
            .slice(off, 4)?
            .try_into()
            .map_err(|_| "truncated u32")?;
        Ok(if self.little_endian {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }

    fn u64(self, off: usize) -> Result<u64, String> {
        let b: [u8; 8] = self
            .slice(off, 8)?
            .try_into()
            .map_err(|_| "truncated u64")?;
        Ok(if self.little_endian {
            u64::from_le_bytes(b)
        } else {
            u64::from_be_bytes(b)
        })
    }
}

#[derive(Clone, Copy)]
struct SectionHeader {
    sh_type: u32,
    sh_offset: usize,
    sh_size: usize,
    sh_link: u32,
    sh_info: u32,
    sh_entsize: usize,
}

fn c_str_at(strtab: &[u8], off: u64) -> Result<String, String> {
    let start = usize::try_from(off).map_err(|_| "string offset overflow")?;
    let tail = strtab
        .get(start..)
        .ok_or_else(|| "string offset out of bounds".to_owned())?;
    let nul = tail
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| "unterminated ELF string".to_owned())?;
    Ok(String::from_utf8_lossy(&tail[..nul]).into_owned())
}

pub(crate) fn parse_elf<'a>(bytes: &'a [u8]) -> Result<ElfMeta, String> {
    if bytes.len() < 52 || bytes[0..4] != ELF_MAGIC {
        return Err("not an ELF file".into());
    }
    let class = bytes[4];
    let is_64 = match class {
        ELFCLASS64 => true,
        ELFCLASS32 => false,
        _ => return Err("unsupported ELF class".into()),
    };
    let little_endian = match bytes[5] {
        ELFDATA2LSB => true,
        ELFDATA2MSB => false,
        _ => return Err("unsupported ELF endianness".into()),
    };
    let header_len = if is_64 { 64 } else { 52 };
    if bytes.len() < header_len {
        return Err("truncated ELF header".into());
    }
    let cur = Cursor {
        bytes,
        little_endian,
    };

    let (e_shoff, e_shentsize, e_shnum_raw) = if is_64 {
        (
            usize::try_from(cur.u64(40)?).map_err(|_| "e_shoff overflow")?,
            usize::from(cur.u16(58)?),
            usize::from(cur.u16(60)?),
        )
    } else {
        (
            usize::try_from(cur.u32(32)?).map_err(|_| "e_shoff overflow")?,
            usize::from(cur.u16(46)?),
            usize::from(cur.u16(48)?),
        )
    };

    let mut sections = Vec::new();
    if e_shoff != 0 {
        let min_shentsize = if is_64 { 64 } else { 40 };
        if e_shentsize < min_shentsize {
            return Err("invalid e_shentsize".into());
        }
        let read_sh = |idx: usize| -> Result<SectionHeader, String> {
            let off = idx
                .checked_mul(e_shentsize)
                .and_then(|d| e_shoff.checked_add(d))
                .ok_or("section header offset overflow")?;
            if is_64 {
                Ok(SectionHeader {
                    sh_type: cur.u32(off + 4)?,
                    sh_offset: usize::try_from(cur.u64(off + 24)?)
                        .map_err(|_| "sh_offset overflow")?,
                    sh_size: usize::try_from(cur.u64(off + 32)?).map_err(|_| "sh_size overflow")?,
                    sh_link: cur.u32(off + 40)?,
                    sh_info: cur.u32(off + 44)?,
                    sh_entsize: usize::try_from(cur.u64(off + 56)?)
                        .map_err(|_| "sh_entsize overflow")?,
                })
            } else {
                Ok(SectionHeader {
                    sh_type: cur.u32(off + 4)?,
                    sh_offset: usize::try_from(cur.u32(off + 16)?)
                        .map_err(|_| "sh_offset overflow")?,
                    sh_size: usize::try_from(cur.u32(off + 20)?).map_err(|_| "sh_size overflow")?,
                    sh_link: cur.u32(off + 24)?,
                    sh_info: cur.u32(off + 28)?,
                    sh_entsize: usize::try_from(cur.u32(off + 36)?)
                        .map_err(|_| "sh_entsize overflow")?,
                })
            }
        };

        let e_shnum = if e_shnum_raw == 0 {
            let sh0 = read_sh(0)?;
            sh0.sh_size
        } else {
            e_shnum_raw
        };
        if e_shnum > MAX_TABLE_ENTRIES {
            return Err("excessive section header count".into());
        }
        sections.reserve(e_shnum);
        for idx in 0..e_shnum {
            sections.push(read_sh(idx)?);
        }
    }

    let get_strtab = |link: u32| -> Result<&'a [u8], String> {
        let idx = usize::try_from(link).map_err(|_| "sh_link overflow")?;
        let sh = sections
            .get(idx)
            .ok_or_else(|| "invalid sh_link section index".to_owned())?;
        if sh.sh_type != SHT_STRTAB {
            return Err("sh_link target is not SHT_STRTAB".into());
        }
        cur.slice(sh.sh_offset, sh.sh_size)
    };

    let mut meta = ElfMeta::default();

    for sh in &sections {
        match sh.sh_type {
            SHT_DYNAMIC => {
                let sec = cur.slice(sh.sh_offset, sh.sh_size)?;
                let strtab = get_strtab(sh.sh_link)?;
                let step = if sh.sh_entsize > 0 {
                    sh.sh_entsize
                } else if is_64 {
                    16
                } else {
                    8
                };
                if step < if is_64 { 16 } else { 8 } {
                    return Err("invalid dynamic entry size".into());
                }
                let mut pos = 0_usize;
                let mut count = 0_usize;
                while pos.checked_add(step).is_some_and(|end| end <= sec.len()) {
                    count += 1;
                    if count > MAX_TABLE_ENTRIES {
                        return Err("dynamic table exceeded cap".into());
                    }
                    let abs = sh.sh_offset + pos;
                    let (tag, val) = if is_64 {
                        (cur.u64(abs)?, cur.u64(abs + 8)?)
                    } else {
                        (u64::from(cur.u32(abs)?), u64::from(cur.u32(abs + 4)?))
                    };
                    if tag == DT_NULL {
                        break;
                    }
                    match tag {
                        DT_NEEDED => meta.needed.push(c_str_at(strtab, val)?),
                        DT_SONAME => meta.soname = Some(c_str_at(strtab, val)?),
                        DT_RPATH => {
                            for p in c_str_at(strtab, val)?.split(':') {
                                if !p.is_empty() {
                                    meta.rpath.push(p.to_owned());
                                }
                            }
                        }
                        DT_RUNPATH => {
                            for p in c_str_at(strtab, val)?.split(':') {
                                if !p.is_empty() {
                                    meta.runpath.push(p.to_owned());
                                }
                            }
                        }
                        _ => {}
                    }
                    pos += step;
                }
            }
            SHT_GNU_VERDEF => {
                let _sec = cur.slice(sh.sh_offset, sh.sh_size)?;
                let strtab = get_strtab(sh.sh_link)?;
                let sec_end = sh
                    .sh_offset
                    .checked_add(sh.sh_size)
                    .ok_or("verdef section overflow")?;
                let mut pos = 0_usize;
                let expected = usize::try_from(sh.sh_info).unwrap_or(MAX_TABLE_ENTRIES);
                let limit = expected.min(MAX_TABLE_ENTRIES);
                for _ in 0..limit {
                    let abs = sh
                        .sh_offset
                        .checked_add(pos)
                        .ok_or("verdef offset overflow")?;
                    if abs.checked_add(20).is_none_or(|e| e > sec_end) {
                        return Err("truncated Elfxx_Verdef".into());
                    }
                    let vd_version = cur.u16(abs)?;
                    if vd_version != 1 {
                        return Err("unsupported Verdef version".into());
                    }
                    let vd_flags = cur.u16(abs + 2)?;
                    let vd_cnt = cur.u16(abs + 6)?;
                    let vd_aux =
                        usize::try_from(cur.u32(abs + 12)?).map_err(|_| "vd_aux overflow")?;
                    let vd_next =
                        usize::try_from(cur.u32(abs + 16)?).map_err(|_| "vd_next overflow")?;
                    if vd_cnt > 0 {
                        let aux_abs = abs.checked_add(vd_aux).ok_or("vd_aux overflow")?;
                        if aux_abs.checked_add(8).is_none_or(|e| e > sec_end) {
                            return Err("truncated Elfxx_Verdaux".into());
                        }
                        let vda_name = u64::from(cur.u32(aux_abs)?);
                        let name = c_str_at(strtab, vda_name)?;
                        if (vd_flags & VER_FLG_BASE) == 0 && !name.is_empty() {
                            meta.defined_versions.insert(name);
                        }
                    }
                    if vd_next == 0 {
                        break;
                    }
                    pos = pos.checked_add(vd_next).ok_or("vd_next wrap")?;
                }
            }
            SHT_GNU_VERNEED => {
                let _sec = cur.slice(sh.sh_offset, sh.sh_size)?;
                let strtab = get_strtab(sh.sh_link)?;
                let sec_end = sh
                    .sh_offset
                    .checked_add(sh.sh_size)
                    .ok_or("verneed section overflow")?;
                let mut pos = 0_usize;
                let expected = usize::try_from(sh.sh_info).unwrap_or(MAX_TABLE_ENTRIES);
                let limit = expected.min(MAX_TABLE_ENTRIES);
                for _ in 0..limit {
                    let abs = sh
                        .sh_offset
                        .checked_add(pos)
                        .ok_or("verneed offset overflow")?;
                    if abs.checked_add(16).is_none_or(|e| e > sec_end) {
                        return Err("truncated Elfxx_Verneed".into());
                    }
                    let vn_version = cur.u16(abs)?;
                    if vn_version != 1 {
                        return Err("unsupported Verneed version".into());
                    }
                    let vn_cnt = usize::from(cur.u16(abs + 2)?);
                    let vn_file = u64::from(cur.u32(abs + 4)?);
                    let vn_aux =
                        usize::try_from(cur.u32(abs + 8)?).map_err(|_| "vn_aux overflow")?;
                    let vn_next =
                        usize::try_from(cur.u32(abs + 12)?).map_err(|_| "vn_next overflow")?;
                    let provider = c_str_at(strtab, vn_file)?;

                    if vn_cnt > MAX_TABLE_ENTRIES {
                        return Err("verneed aux count exceeded cap".into());
                    }
                    let mut aux_pos = abs.checked_add(vn_aux).ok_or("vn_aux overflow")?;
                    for _ in 0..vn_cnt {
                        if aux_pos.checked_add(16).is_none_or(|e| e > sec_end) {
                            return Err("truncated Elfxx_Vernaux".into());
                        }
                        let vna_name = u64::from(cur.u32(aux_pos + 8)?);
                        let vna_next = usize::try_from(cur.u32(aux_pos + 12)?)
                            .map_err(|_| "vna_next overflow")?;
                        let token = c_str_at(strtab, vna_name)?;
                        if !provider.is_empty() && !token.is_empty() {
                            meta.needed_versions.push((provider.clone(), token));
                        }
                        if vna_next == 0 {
                            break;
                        }
                        aux_pos = aux_pos.checked_add(vna_next).ok_or("vna_next wrap")?;
                    }
                    if vn_next == 0 {
                        break;
                    }
                    pos = pos.checked_add(vn_next).ok_or("vn_next wrap")?;
                }
            }
            _ => {}
        }
    }

    Ok(meta)
}

#[cfg(test)]
pub(crate) mod test_fixtures {
    use super::*;

    /// Owned minimal valid ELF64 fixture builder for unit and PAM preflight tests.
    /// Writes genuine `.dynamic`, `.gnu.version_d`, `.gnu.version_r`, and `.dynstr`
    /// sections parseable by [`parse_elf`] and standard binutils `readelf`.
    pub(crate) fn build_elf64(
        soname: Option<&str>,
        needed: &[&str],
        rpath: &[&str],
        runpath: &[&str],
        defined_versions: &[&str],
        needed_versions: &[(&str, &[&str])],
    ) -> Vec<u8> {
        let mut dynstr: Vec<u8> = vec![0];
        let mut add_str = |s: &str| -> u32 {
            let off = u32::try_from(dynstr.len()).unwrap();
            dynstr.extend_from_slice(s.as_bytes());
            dynstr.push(0);
            off
        };

        // Dynamic entries
        let mut dyn_entries: Vec<(u64, u64)> = Vec::new();
        for lib in needed {
            dyn_entries.push((DT_NEEDED, u64::from(add_str(lib))));
        }
        if let Some(s) = soname {
            dyn_entries.push((DT_SONAME, u64::from(add_str(s))));
        }
        if !rpath.is_empty() {
            dyn_entries.push((DT_RPATH, u64::from(add_str(&rpath.join(":")))));
        }
        if !runpath.is_empty() {
            dyn_entries.push((DT_RUNPATH, u64::from(add_str(&runpath.join(":")))));
        }
        dyn_entries.push((DT_NULL, 0));

        let mut dyn_bytes = Vec::new();
        for (tag, val) in dyn_entries {
            dyn_bytes.extend_from_slice(&tag.to_le_bytes());
            dyn_bytes.extend_from_slice(&val.to_le_bytes());
        }

        // SHT_GNU_verdef
        let mut verdef_bytes = Vec::new();
        let mut verdef_count = 0_u32;
        if !defined_versions.is_empty() {
            let mut entries: Vec<(u16, u32)> = Vec::new();
            let base_name = soname.unwrap_or("libfixture.so");
            entries.push((VER_FLG_BASE, add_str(base_name)));
            for ver in defined_versions {
                entries.push((0, add_str(ver)));
            }
            verdef_count = u32::try_from(entries.len()).unwrap();
            for (i, (flags, name_off)) in entries.iter().enumerate() {
                let is_last = i + 1 == entries.len();
                let vd_next: u32 = if is_last { 0 } else { 28 };
                // Verdef (20 bytes) + Verdaux (8 bytes) = 28 bytes
                verdef_bytes.extend_from_slice(&1_u16.to_le_bytes()); // vd_version
                verdef_bytes.extend_from_slice(&flags.to_le_bytes()); // vd_flags
                verdef_bytes.extend_from_slice(&(u16::try_from(i + 1).unwrap()).to_le_bytes()); // vd_ndx
                verdef_bytes.extend_from_slice(&1_u16.to_le_bytes()); // vd_cnt
                verdef_bytes.extend_from_slice(&0_u32.to_le_bytes()); // vd_hash
                verdef_bytes.extend_from_slice(&20_u32.to_le_bytes()); // vd_aux
                verdef_bytes.extend_from_slice(&vd_next.to_le_bytes()); // vd_next
                verdef_bytes.extend_from_slice(&name_off.to_le_bytes()); // vda_name
                verdef_bytes.extend_from_slice(&0_u32.to_le_bytes()); // vda_next
            }
        }

        // SHT_GNU_verneed
        let mut verneed_bytes = Vec::new();
        let verneed_count = u32::try_from(needed_versions.len()).unwrap();
        for (i, (provider, tokens)) in needed_versions.iter().enumerate() {
            let file_off = add_str(provider);
            let cnt = tokens.len();
            let entry_bytes = 16 + cnt * 16;
            let vn_next: u32 = if i + 1 == needed_versions.len() {
                0
            } else {
                u32::try_from(entry_bytes).unwrap()
            };
            verneed_bytes.extend_from_slice(&1_u16.to_le_bytes()); // vn_version
            verneed_bytes.extend_from_slice(&(u16::try_from(cnt).unwrap()).to_le_bytes()); // vn_cnt
            verneed_bytes.extend_from_slice(&file_off.to_le_bytes()); // vn_file
            verneed_bytes.extend_from_slice(&16_u32.to_le_bytes()); // vn_aux
            verneed_bytes.extend_from_slice(&vn_next.to_le_bytes()); // vn_next
            for (j, tok) in tokens.iter().enumerate() {
                let tok_off = add_str(tok);
                let vna_next: u32 = if j + 1 == cnt { 0 } else { 16 };
                verneed_bytes.extend_from_slice(&0_u32.to_le_bytes()); // vna_hash
                verneed_bytes.extend_from_slice(&0_u16.to_le_bytes()); // vna_flags
                verneed_bytes.extend_from_slice(&0_u16.to_le_bytes()); // vna_other
                verneed_bytes.extend_from_slice(&tok_off.to_le_bytes()); // vna_name
                verneed_bytes.extend_from_slice(&vna_next.to_le_bytes()); // vna_next
            }
        }

        // Assemble ELF64 sections:
        // 0: SHT_NULL
        // 1: .dynstr (SHT_STRTAB, sh_link=0)
        // 2: .dynamic (SHT_DYNAMIC, sh_link=1)
        // 3 (optional): .gnu.version_d (sh_link=1)
        // 4 (optional): .gnu.version_r (sh_link=1)
        struct Sec {
            sh_type: u32,
            data: Vec<u8>,
            sh_link: u32,
            sh_info: u32,
            sh_entsize: u64,
        }
        let mut secs = vec![
            Sec {
                sh_type: 0,
                data: Vec::new(),
                sh_link: 0,
                sh_info: 0,
                sh_entsize: 0,
            },
            Sec {
                sh_type: SHT_STRTAB,
                data: dynstr,
                sh_link: 0,
                sh_info: 0,
                sh_entsize: 0,
            },
            Sec {
                sh_type: SHT_DYNAMIC,
                data: dyn_bytes,
                sh_link: 1,
                sh_info: 0,
                sh_entsize: 16,
            },
        ];
        if !verdef_bytes.is_empty() {
            secs.push(Sec {
                sh_type: SHT_GNU_VERDEF,
                data: verdef_bytes,
                sh_link: 1,
                sh_info: verdef_count,
                sh_entsize: 0,
            });
        }
        if !verneed_bytes.is_empty() {
            secs.push(Sec {
                sh_type: SHT_GNU_VERNEED,
                data: verneed_bytes,
                sh_link: 1,
                sh_info: verneed_count,
                sh_entsize: 0,
            });
        }

        let mut body = vec![0_u8; 64]; // ELF64 header placeholder
        let mut offsets = Vec::with_capacity(secs.len());
        for s in &secs {
            offsets.push(body.len());
            body.extend_from_slice(&s.data);
        }
        let e_shoff = u64::try_from(body.len()).unwrap();
        let e_shnum = u16::try_from(secs.len()).unwrap();

        for (i, s) in secs.iter().enumerate() {
            let mut sh = [0_u8; 64];
            sh[4..8].copy_from_slice(&s.sh_type.to_le_bytes());
            sh[24..32].copy_from_slice(&(u64::try_from(offsets[i]).unwrap()).to_le_bytes());
            sh[32..40].copy_from_slice(&(u64::try_from(s.data.len()).unwrap()).to_le_bytes());
            sh[40..44].copy_from_slice(&s.sh_link.to_le_bytes());
            sh[44..48].copy_from_slice(&s.sh_info.to_le_bytes());
            sh[56..64].copy_from_slice(&s.sh_entsize.to_le_bytes());
            body.extend_from_slice(&sh);
        }

        // Write ELF64 header
        body[0..4].copy_from_slice(&ELF_MAGIC);
        body[4] = ELFCLASS64;
        body[5] = ELFDATA2LSB;
        body[6] = 1; // EV_CURRENT
        body[16..18].copy_from_slice(&3_u16.to_le_bytes()); // ET_DYN
        body[18..20].copy_from_slice(&62_u16.to_le_bytes()); // EM_X86_64
        body[20..24].copy_from_slice(&1_u32.to_le_bytes()); // EV_CURRENT
        body[40..48].copy_from_slice(&e_shoff.to_le_bytes());
        body[52..54].copy_from_slice(&64_u16.to_le_bytes()); // e_ehsize
        body[58..60].copy_from_slice(&64_u16.to_le_bytes()); // e_shentsize
        body[60..62].copy_from_slice(&e_shnum.to_le_bytes());
        body
    }
}

#[cfg(test)]
mod tests {
    use super::test_fixtures::build_elf64;
    use super::*;

    struct FixtureWorld {
        root: tempfile::TempDir,
        maps: String,
    }

    impl FixtureWorld {
        fn new() -> Self {
            Self {
                root: tempfile::tempdir().unwrap(),
                maps: String::new(),
            }
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.root.path().join(rel.trim_start_matches('/'))
        }

        fn write_bytes(&self, rel: &str, bytes: &[u8]) -> PathBuf {
            let full = self.path(rel);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(&full, bytes).unwrap();
            full
        }

        fn write_text(&self, rel: &str, text: &str) -> PathBuf {
            self.write_bytes(rel, text.as_bytes())
        }

        fn add_map(&mut self, rel: &str) {
            let full = self.path(rel);
            self.maps.push_str(&format!(
                "7f0000000000-7f0000001000 r-xp 00000000 08:01 12345 {}\n",
                full.display()
            ));
        }

        fn add_resident_so(
            &mut self,
            rel: &str,
            soname: &str,
            defined_versions: &[&str],
            needed_versions: &[(&str, &[&str])],
        ) -> PathBuf {
            let elf = build_elf64(
                Some(soname),
                &[],
                &[],
                &[],
                defined_versions,
                needed_versions,
            );
            let p = self.write_bytes(rel, &elf);
            self.add_map(rel);
            p
        }

        fn run(&self, service: &str, ld_library_path: Option<&str>) -> AbiVerdict {
            check_pam_abi(PreflightInput {
                root: self.root.path(),
                service,
                maps_text: Some(&self.maps),
                ld_library_path: ld_library_path.map(OsStr::new),
                pam_module_dirs: &["usr/lib/security"],
            })
        }
    }

    #[test]
    fn elf64_roundtrip_parses_soname_needed_rpath_runpath_and_versions() {
        let bytes = build_elf64(
            Some("pam_unix.so"),
            &["libpam.so.0", "libcrypt.so.1"],
            &["/opt/rpath"],
            &["$ORIGIN/extra"],
            &["PAM_UNIX_1.0"],
            &[
                ("libc.so.6", &["GLIBC_2.34", "GLIBC_2.43"]),
                ("libpam.so.0", &["LIBPAM_1.0"]),
            ],
        );
        let meta = parse_elf(&bytes).unwrap();
        assert_eq!(meta.soname.as_deref(), Some("pam_unix.so"));
        assert_eq!(meta.needed, vec!["libpam.so.0", "libcrypt.so.1"]);
        assert_eq!(meta.rpath, vec!["/opt/rpath"]);
        assert_eq!(meta.runpath, vec!["$ORIGIN/extra"]);
        assert!(meta.defined_versions.contains("PAM_UNIX_1.0"));
        assert!(!meta.defined_versions.contains("pam_unix.so")); // VER_FLG_BASE skipped
        assert_eq!(
            meta.needed_versions,
            vec![
                ("libc.so.6".to_owned(), "GLIBC_2.34".to_owned()),
                ("libc.so.6".to_owned(), "GLIBC_2.43".to_owned()),
                ("libpam.so.0".to_owned(), "LIBPAM_1.0".to_owned()),
            ]
        );
    }

    #[test]
    fn rejects_app_glibc_2_42_against_host_pam_unix_glibc_2_43() {
        let mut world = FixtureWorld::new();
        world.add_resident_so(
            "nix/store/app-glibc/lib/libc.so.6",
            "libc.so.6",
            &["GLIBC_2.2.5", "GLIBC_2.34", "GLIBC_2.42"],
            &[],
        );
        world.add_resident_so(
            "nix/store/app-pam/lib/libpam.so.0",
            "libpam.so.0",
            &["LIBPAM_1.0"],
            &[],
        );
        world.write_bytes(
            "usr/lib/security/pam_unix.so",
            &build_elf64(
                None,
                &["libc.so.6", "libpam.so.0"],
                &[],
                &[],
                &[],
                &[
                    ("libc.so.6", &["GLIBC_2.34", "GLIBC_2.43"]),
                    ("libpam.so.0", &["LIBPAM_1.0"]),
                ],
            ),
        );
        world.write_text("etc/pam.d/common-auth", "auth required pam_unix.so\n");

        let verdict = world.run("common-auth", None);
        assert!(
            matches!(verdict, AbiVerdict::Incompatible(ref msg) if msg.contains("GLIBC_2.43")),
            "{verdict:?}"
        );
    }

    #[test]
    fn rejects_transitive_dependency_requiring_newer_glibc() {
        let mut world = FixtureWorld::new();
        world.add_resident_so(
            "nix/store/app-glibc/lib/libc.so.6",
            "libc.so.6",
            &["GLIBC_2.2.5", "GLIBC_2.34", "GLIBC_2.42"],
            &[],
        );
        world.add_resident_so(
            "nix/store/app-pam/lib/libpam.so.0",
            "libpam.so.0",
            &["LIBPAM_1.0"],
            &[],
        );
        // pam_unix itself only needs GLIBC_2.34, plus DT_NEEDED libcrypt.so.1.
        world.write_bytes(
            "usr/lib/security/pam_unix.so",
            &build_elf64(
                None,
                &["libc.so.6", "libpam.so.0", "libcrypt.so.1"],
                &[],
                &[],
                &[],
                &[
                    ("libc.so.6", &["GLIBC_2.34"]),
                    ("libpam.so.0", &["LIBPAM_1.0"]),
                ],
            ),
        );
        // Host transitive libcrypt.so.1 needs GLIBC_2.43.
        world.write_bytes(
            "usr/lib/libcrypt.so.1",
            &build_elf64(
                Some("libcrypt.so.1"),
                &["libc.so.6"],
                &[],
                &[],
                &["XCRYPT_2.0"],
                &[("libc.so.6", &["GLIBC_2.43"])],
            ),
        );
        world.write_text("etc/pam.d/common-auth", "auth required pam_unix.so\n");

        let verdict = world.run("common-auth", None);
        assert!(
            matches!(verdict, AbiVerdict::Incompatible(ref msg) if msg.contains("GLIBC_2.43")),
            "{verdict:?}"
        );
    }

    #[test]
    fn resident_libc_wins_over_pam_module_runpath_newer_libc() {
        let mut world = FixtureWorld::new();
        world.add_resident_so(
            "nix/store/app-glibc/lib/libc.so.6",
            "libc.so.6",
            &["GLIBC_2.42"],
            &[],
        );
        // Host PAM directory holds a newer libc.so.6 in the module's RUNPATH, which MUST NOT
        // mask the process's already-loaded resident GLIBC_2.42 copy.
        world.write_bytes(
            "host/lib/libc.so.6",
            &build_elf64(
                Some("libc.so.6"),
                &[],
                &[],
                &[],
                &["GLIBC_2.42", "GLIBC_2.43"],
                &[],
            ),
        );
        world.write_bytes(
            "usr/lib/security/pam_unix.so",
            &build_elf64(
                None,
                &["libc.so.6"],
                &[],
                &["/host/lib"],
                &[],
                &[("libc.so.6", &["GLIBC_2.43"])],
            ),
        );
        world.write_text("etc/pam.d/common-auth", "auth required pam_unix.so\n");

        let verdict = world.run("common-auth", Some("/host/lib"));
        assert!(
            matches!(verdict, AbiVerdict::Incompatible(ref msg) if msg.contains("GLIBC_2.43")),
            "{verdict:?}"
        );
    }

    #[test]
    fn compatible_stack_with_transitive_dep_and_includes_passes() {
        let mut world = FixtureWorld::new();
        world.add_resident_so(
            "nix/store/app-glibc/lib/libc.so.6",
            "libc.so.6",
            &["GLIBC_2.34", "GLIBC_2.42", "GLIBC_2.43"],
            &[],
        );
        world.add_resident_so(
            "nix/store/app-pam/lib/libpam.so.0",
            "libpam.so.0",
            &["LIBPAM_1.0"],
            &[],
        );
        world.write_bytes(
            "usr/lib/security/pam_unix.so",
            &build_elf64(
                None,
                &["libc.so.6", "libpam.so.0", "libcrypt.so.1"],
                &[],
                &[],
                &[],
                &[
                    ("libc.so.6", &["GLIBC_2.43"]),
                    ("libpam.so.0", &["LIBPAM_1.0"]),
                ],
            ),
        );
        world.write_bytes(
            "usr/lib/libcrypt.so.1",
            &build_elf64(
                Some("libcrypt.so.1"),
                &["libc.so.6"],
                &[],
                &[],
                &[],
                &[("libc.so.6", &["GLIBC_2.42"])],
            ),
        );
        // Exercises `-auth` optional missing module, `@include`, bracket control, and non-auth ignore.
        world.write_text(
            "etc/pam.d/system-auth",
            "@include included-auth\n\
             session required pam_nonexistent_session.so\n",
        );
        world.write_text(
            "etc/pam.d/included-auth",
            "-auth optional pam_optional_missing.so\n\
             auth [success=1 default=ignore] pam_unix.so try_first_pass\n",
        );

        assert_eq!(world.run("system-auth", None), AbiVerdict::Compatible);
    }

    #[test]
    fn optional_dash_auth_module_present_with_bad_abi_still_fails() {
        let mut world = FixtureWorld::new();
        world.add_resident_so("lib/libc.so.6", "libc.so.6", &["GLIBC_2.42"], &[]);
        world.write_bytes(
            "usr/lib/security/pam_optional.so",
            &build_elf64(
                None,
                &["libc.so.6"],
                &[],
                &[],
                &[],
                &[("libc.so.6", &["GLIBC_2.43"])],
            ),
        );
        world.write_text("etc/pam.d/common-auth", "-auth optional pam_optional.so\n");
        assert!(matches!(
            world.run("common-auth", None),
            AbiVerdict::Incompatible(_)
        ));
    }

    #[test]
    fn exact_version_token_required_numeric_max_is_insufficient() {
        let mut world = FixtureWorld::new();
        // Defines GLIBC_2.44 ONLY (no GLIBC_2.43): exact ELF binding fails.
        world.add_resident_so("lib/libc.so.6", "libc.so.6", &["GLIBC_2.44"], &[]);
        world.write_bytes(
            "usr/lib/security/pam_unix.so",
            &build_elf64(
                None,
                &["libc.so.6"],
                &[],
                &[],
                &[],
                &[("libc.so.6", &["GLIBC_2.43"])],
            ),
        );
        world.write_text("etc/pam.d/common-auth", "auth required pam_unix.so\n");
        assert!(matches!(
            world.run("common-auth", None),
            AbiVerdict::Incompatible(_)
        ));
    }

    #[test]
    fn missing_stale_or_unparseable_diagnostics_never_pass() {
        // 1. Missing /proc/self/maps
        let world = FixtureWorld::new();
        world.write_text("etc/pam.d/common-auth", "auth required pam_unix.so\n");
        assert!(matches!(
            check_pam_abi(PreflightInput {
                root: world.root.path(),
                service: "common-auth",
                maps_text: None,
                ld_library_path: None,
                pam_module_dirs: &["usr/lib/security"],
            }),
            AbiVerdict::Unknown(_)
        ));

        // 2. Maps without libc.so.*
        let mut no_libc = FixtureWorld::new();
        no_libc.add_resident_so("lib/libz.so.1", "libz.so.1", &[], &[]);
        no_libc.write_text("etc/pam.d/common-auth", "auth required pam_unix.so\n");
        assert!(matches!(
            no_libc.run("common-auth", None),
            AbiVerdict::Unknown(_)
        ));

        // 3. Deleted resident libc
        let mut deleted = FixtureWorld::new();
        deleted.maps = "7f00-7f01 r-xp 0 00:00 1 /lib/libc.so.6 (deleted)\n".to_owned();
        deleted.write_text("etc/pam.d/common-auth", "auth required pam_unix.so\n");
        assert!(matches!(
            deleted.run("common-auth", None),
            AbiVerdict::Unknown(_)
        ));

        // 4. Corrupt module ELF
        let mut corrupt = FixtureWorld::new();
        corrupt.add_resident_so("lib/libc.so.6", "libc.so.6", &["GLIBC_2.42"], &[]);
        corrupt.write_bytes("usr/lib/security/pam_unix.so", b"not-an-elf");
        corrupt.write_text("etc/pam.d/common-auth", "auth required pam_unix.so\n");
        assert!(matches!(
            corrupt.run("common-auth", None),
            AbiVerdict::Unknown(_)
        ));

        // 5. Missing transitive library
        let mut missing_dep = FixtureWorld::new();
        missing_dep.add_resident_so("lib/libc.so.6", "libc.so.6", &["GLIBC_2.43"], &[]);
        missing_dep.write_bytes(
            "usr/lib/security/pam_unix.so",
            &build_elf64(None, &["libc.so.6", "libmissing.so.1"], &[], &[], &[], &[]),
        );
        missing_dep.write_text("etc/pam.d/common-auth", "auth required pam_unix.so\n");
        assert!(matches!(
            missing_dep.run("common-auth", None),
            AbiVerdict::Unknown(_)
        ));

        // 6. Cyclic include
        let mut cycle = FixtureWorld::new();
        cycle.add_resident_so("lib/libc.so.6", "libc.so.6", &["GLIBC_2.43"], &[]);
        cycle.write_text("etc/pam.d/common-auth", "@include inc-a\n");
        cycle.write_text("etc/pam.d/inc-a", "@include common-auth\n");
        assert!(matches!(
            cycle.run("common-auth", None),
            AbiVerdict::Unknown(_)
        ));

        // 7. Malformed stack row & unclosed bracket
        for bad in [
            "auth required\n",
            "auth [success=1 pam_unix.so\n",
            "@include\n",
            "session required pam_unix.so\n",
        ] {
            let mut m = FixtureWorld::new();
            m.add_resident_so("lib/libc.so.6", "libc.so.6", &["GLIBC_2.43"], &[]);
            m.write_text("etc/pam.d/common-auth", bad);
            assert!(
                matches!(m.run("common-auth", None), AbiVerdict::Unknown(_)),
                "{bad}"
            );
        }
    }
}
