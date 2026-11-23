// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The WI-982 mount guards: the Tauri tray controller exists exactly
//! where ADR 0073 plans it and nowhere else. The scan reads syntax
//! (`syn`) and structure (a strict section parser over `Cargo.toml`),
//! so a comment never counts and a string never hides a name. Nothing
//! here builds a tray, touches the session, or reaches any OS
//! resource: the checks are file text only, and they run on every
//! host, Linux included, because the things they guard are the cfg
//! boundaries themselves.

use std::fs;
use std::path::{Path, PathBuf};

use syn::{Attribute, Expr, Item, Stmt};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn parse_file(rel: &str) -> syn::File {
    let text = fs::read_to_string(root().join(rel)).expect(rel);
    syn::parse_str::<syn::File>(&text).expect(rel)
}

/// The attributes carried by one statement: locals and items keep their
/// own, an `#[cfg] if …` statement carries them on the inner `if`
/// expression, and everything else has none to guard.
fn stmt_attrs(stmt: &Stmt) -> Vec<&Attribute> {
    match stmt {
        Stmt::Local(local) => local.attrs.iter().collect(),
        Stmt::Item(item) => match item {
            Item::Const(item) => item.attrs.iter().collect(),
            Item::Fn(item) => item.attrs.iter().collect(),
            Item::Static(item) => item.attrs.iter().collect(),
            _ => Vec::new(),
        },
        Stmt::Expr(Expr::If(expr), _) => expr.attrs.iter().collect(),
        Stmt::Expr(Expr::Match(expr), _) => expr.attrs.iter().collect(),
        _ => Vec::new(),
    }
}

/// The attribute's `cfg` predicate as flat token text (the `cfg`'s own
/// list, spaces stripped), or `""` when the attribute is not a cfg with
/// a predicate list.
fn cfg_text(attr: &Attribute) -> String {
    if !attr.path().is_ident("cfg") {
        return String::new();
    }
    match &attr.meta {
        syn::Meta::List(list) => list.tokens.to_string().replace(' ', ""),
        _ => String::new(),
    }
}

/// Whether the statement is the install hunk's shape:
/// `#[cfg(…)] if let Err(refusal) = native_ui::install_native_backend(…) { … }` —
/// matched structurally, so a comment or a string never passes.
fn install_hunk(stmt: &Stmt) -> bool {
    let Stmt::Expr(Expr::If(if_statement), _) = stmt else {
        return false;
    };
    let Expr::Let(let_binding) = &*if_statement.cond else {
        return false;
    };
    let Expr::Call(call) = &*let_binding.expr else {
        return false;
    };
    let Expr::Path(path) = &*call.func else {
        return false;
    };
    let segments: Vec<String> = path
        .path
        .segments
        .iter()
        .map(|segment| segment.ident.to_string())
        .collect();
    path.path.leading_colon.is_none() && segments == ["native_ui", "install_native_backend"]
}

/// The tray module's own mount: `pub mod tauri;` sits behind exactly
/// the macOS-or-Windows cfg, plus `test` — the pure controller's
/// owned fixtures run on the Linux host, while the production mount
/// stays off Linux. Never a blanket `not(linux)`, never an
/// unconditional mount, never a Linux compile outside tests.
#[test]
fn the_tauri_tray_module_mounts_only_on_macos_and_windows_plus_tests() {
    let file = parse_file("src/tray.rs");
    let module = file
        .items
        .iter()
        .find_map(|item| match item {
            Item::Mod(module) if module.ident == "tauri" => Some(module),
            _ => None,
        })
        .expect("src/tray.rs declares the tauri tray module");
    let cfgs: Vec<String> = module
        .attrs
        .iter()
        .filter(|attr| attr.path().is_ident("cfg"))
        .map(cfg_text)
        .collect();
    assert_eq!(
        cfgs,
        vec!["any(target_os=\"macos\",target_os=\"windows\",test)".to_string()],
        "exactly one cfg gates the module: the platform list plus the test-only Linux \
         mount: {cfgs:?}"
    );
    for attr in &module.attrs {
        let text = cfg_text(attr);
        assert!(
            !text.contains("not(target_os=\"linux\")"),
            "the mount is the platform list, never a blanket non-Linux: {text}"
        );
    }
}

/// The native executor's own mount: `mod native;` inside the controller
/// names macOS and Windows EXACTLY — without `test` — so the Linux test
/// builds never compile the `tray-icon` code and the Linux fixtures run
/// against the recording stand-in alone.
#[test]
fn the_native_executor_mounts_on_macos_and_windows_only() {
    let file = parse_file("src/tray/tauri.rs");
    let module = file
        .items
        .iter()
        .find_map(|item| match item {
            Item::Mod(module) if module.ident == "native" => Some(module),
            _ => None,
        })
        .expect("src/tray/tauri.rs declares the native executor submodule");
    let cfgs: Vec<String> = module
        .attrs
        .iter()
        .filter(|attr| attr.path().is_ident("cfg"))
        .map(cfg_text)
        .collect();
    assert_eq!(
        cfgs,
        vec!["any(target_os=\"macos\",target_os=\"windows\")".to_string()],
        "the executor's mount is the platform list alone, never test, never Linux: {cfgs:?}"
    );
}

/// `run` installs the native tray once per platform leg: the Linux hunk
/// stays first and untouched in its meaning, the macOS/Windows hunk
/// rides the same entry with the platform-list cfg, and the two sit
/// adjacent — the AST-order tests inside `lib.rs` pin the surrounding
/// order, this test pins the cfg boundary of each hunk.
#[test]
fn run_carries_one_native_install_per_platform_leg() {
    let file = parse_file("src/lib.rs");
    let run = file
        .items
        .iter()
        .find_map(|item| match item {
            Item::Fn(function) if function.sig.ident == "run" => Some(function),
            _ => None,
        })
        .expect("lib.rs defines run");
    let installs: Vec<Option<String>> = run
        .block
        .stmts
        .iter()
        .filter(|stmt| install_hunk(stmt))
        .map(|stmt| {
            stmt_attrs(stmt)
                .into_iter()
                .find(|attr| !cfg_text(attr).is_empty())
                .map(cfg_text)
        })
        .collect();
    assert_eq!(
        installs.len(),
        2,
        "run carries exactly two cfg-gated install hunks, found {installs:?}"
    );
    let first = installs[0]
        .as_deref()
        .expect("the first install hunk carries a cfg");
    let second = installs[1]
        .as_deref()
        .expect("the second install hunk carries a cfg");
    assert!(
        first == "target_os=\"linux\"",
        "the first hunk stays the Linux one: {first}"
    );
    assert!(
        second == "any(target_os=\"macos\",target_os=\"windows\")",
        "the second hunk is the macOS/Windows one: {second}"
    );
}

/// The Cargo.toml section parser: comments stripped (outside quoted
/// strings), section headers kept with their body lines.
fn sections(text: &str) -> Vec<(String, Vec<String>)> {
    fn strip_comment(line: &str) -> String {
        let mut out = String::new();
        let mut quoted = false;
        for character in line.chars() {
            match character {
                '"' => {
                    quoted = !quoted;
                    out.push(character);
                }
                '#' if !quoted => break,
                _ => out.push(character),
            }
        }
        out.trim().to_string()
    }
    let mut sections: Vec<(String, Vec<String>)> = vec![(String::from("[root]"), Vec::new())];
    for line in text.lines() {
        let line = strip_comment(line);
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            sections.push((line.to_string(), Vec::new()));
        } else if let Some((_, body)) = sections.last_mut() {
            body.push(line);
        }
    }
    sections
}

/// Whether a section body names an entry with this exact key (a
/// `tauri` match never accepts `tauri-plugin-*`).
fn names_entry(body: &[String], key: &str) -> bool {
    let joined = body.join("\n");
    let mut search_from = 0;
    while let Some(pos) = joined[search_from..].find(key) {
        let absolute = search_from + pos;
        let after = joined[absolute + key.len()..].trim_start();
        if after.starts_with('=') {
            return true;
        }
        search_from = absolute + key.len();
    }
    false
}

/// The feature strings of one entry's `features = [...]`, read over the
/// entry's own lines only (an entry ends where the next `name =` line
/// begins, and a bracket left open on the entry's first line spans until
/// it closes); `None` when the body names no such entry, empty when it
/// names no features list.
fn entry_features(body: &[String], key: &str) -> Option<Vec<String>> {
    let entry_start = body.iter().position(|line| {
        let trimmed = line.trim_start();
        trimmed.starts_with(key) && trimmed[key.len()..].trim_start().starts_with('=')
    })?;
    let mut chunk: Vec<&str> = Vec::new();
    let mut open_brackets = 0usize;
    for line in &body[entry_start..] {
        let trimmed = line.trim_start();
        if !chunk.is_empty() {
            let is_new_entry = trimmed.find('=').is_some_and(|position| {
                let name = &trimmed[..position];
                !name.trim().is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            });
            if is_new_entry {
                break;
            }
        }
        open_brackets += trimmed.matches('[').count();
        open_brackets = open_brackets.saturating_sub(trimmed.matches(']').count());
        chunk.push(line);
        if chunk.len() > 1 && open_brackets == 0 && chunk.iter().any(|l| l.contains('[')) {
            break;
        }
    }
    let joined = chunk.join("\n");
    let feature_position = joined.find("features")?;
    let rest = &joined[feature_position..];
    let open = rest.find('[')?;
    let close = rest[open..].find(']')?;
    Some(
        rest[open + 1..open + close]
            .split('"')
            .filter(|part| !part.trim().is_empty() && !part.contains(','))
            .map(str::to_string)
            .collect(),
    )
}

fn section_of<'a>(
    sections: &'a [(String, Vec<String>)],
    header: &str,
) -> &'a (String, Vec<String>) {
    sections
        .iter()
        .find(|(name, _)| name == header)
        .unwrap_or_else(|| panic!("Cargo.toml carries the {header} section"))
}

/// The `tray-icon` Tauri feature exists only in the macOS and Windows
/// target sections: the Linux graph — the app's `[dependencies]` tauri
/// line and the Linux target section here, and the workspace's own
/// tauri line beside them — stays exactly as ADR 0073 left it (KSNI
/// only, no AppIndicator, no Tauri dbus tray surface).
#[test]
fn the_tray_icon_feature_never_reaches_the_linux_graph() {
    let text = fs::read_to_string(root().join("Cargo.toml")).expect("Cargo.toml");
    let app_sections = sections(&text);

    let base = section_of(&app_sections, "[dependencies]");
    // Whatever the app's own tauri entry names, it must not name
    // tray-icon (the passthrough names no features at all).
    if let Some(features) = entry_features(&base.1, "tauri") {
        assert!(
            !features.contains(&"tray-icon".to_string()),
            "the app's tauri dependency stays without tray-icon: {features:?}"
        );
    }

    let linux = section_of(
        &app_sections,
        "[target.'cfg(target_os = \"linux\")'.dependencies]",
    );
    assert!(
        !names_entry(&linux.1, "tauri"),
        "the Linux target section names no tauri dependency of its own"
    );

    // The tray feature lives in ONE independent macOS-or-Windows table:
    // the platform-specific sections never name tauri, so a merge in
    // either platform's own table cannot collide with the tray.
    let shared = section_of(
        &app_sections,
        "[target.'cfg(any(target_os = \"macos\", target_os = \"windows\"))'.dependencies]",
    );
    let shared_features = entry_features(&shared.1, "tauri").expect("the shared table names tauri");
    assert_eq!(
        shared_features,
        ["tray-icon"],
        "the shared table's tauri entry adds exactly the tray-icon feature: {shared_features:?}"
    );
    for header in [
        "[target.'cfg(target_os = \"macos\")'.dependencies]",
        "[target.'cfg(windows)'.dependencies]",
    ] {
        let body = &section_of(&app_sections, header).1;
        assert!(
            !names_entry(body, "tauri"),
            "{header} names no tauri dependency of its own: the tray feature lives in the \
             shared macOS-or-Windows table"
        );
    }

    // The workspace's own tauri line is the Linux feature authority:
    // the tray-icon feature must not appear there either.
    let workspace =
        fs::read_to_string(root().join(Path::new("..").join("Cargo.toml"))).expect("../Cargo.toml");
    let workspace_dependencies = sections(&workspace)
        .into_iter()
        .find(|(name, _)| name == "[workspace.dependencies]")
        .map(|(_, body)| body)
        .unwrap_or_else(|| panic!("../Cargo.toml carries [workspace.dependencies]"));
    let workspace_features =
        entry_features(&workspace_dependencies, "tauri").expect("the workspace names tauri");
    assert!(
        !workspace_features.contains(&"tray-icon".to_string()),
        "the workspace tauri line stays without tray-icon: {workspace_features:?}"
    );
}

/// The executor lives in the gated submodule and builds Tauri's own
/// tray icon — the one place the real `tray-icon` APIs may appear.
#[test]
fn the_executor_lives_in_the_gated_submodule() {
    let path = root().join(Path::new("src/tray/tauri"));
    let entries = fs::read_dir(&path).expect("the tray/tauri fixture directory");
    let names: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        names.iter().any(|name| name == "native.rs"),
        "the production executor is src/tray/tauri/native.rs: {names:?}"
    );
    let native = fs::read_to_string(path.join("native.rs")).expect("native.rs");
    assert!(
        native.contains("TrayIconBuilder"),
        "the executor builds Tauri's own tray icon"
    );
}

/// B101's platform boundary in the executor: the badge text rides the
/// menu-bar title and the Dock's string label on macOS only — through
/// Tauri's own `set_badge_label` on the main window, with NO custom
/// AppKit/objc2 dependency — and Windows keeps its tray count in the
/// icon and the tooltip, with NO taskbar overlay anywhere.
#[test]
fn the_badge_title_and_dock_label_are_macos_only_without_any_taskbar_overlay() {
    let native =
        fs::read_to_string(root().join(Path::new("src/tray/tauri/native.rs"))).expect("native.rs");
    let code: String = native
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .flat_map(str::split_whitespace)
        .collect();
    for gated in [
        "fnset_dock_badge(",
        "fnpublish_dock_badge(",
        "ifletSome(title)=apply.title.as_ref()",
        "self.publish_dock_badge(apply.title.clone());",
        "{ifletErr(error)=icon.set_title(",
        "Self::set_dock_badge(&app,None);",
    ] {
        assert!(
            code.contains(&format!("#[cfg(target_os=\"macos\")]{gated}")),
            "Mac-only operation is missing its platform gate: {gated}"
        );
    }
    // The label rides Tauri's own macOS API on the app's main window —
    // no AppKit binding of ours, no objc2 import anywhere in it.
    for custom in ["objc2", "NSApplication", "NSDockTile", "MainThreadMarker"] {
        assert!(
            !native.contains(custom),
            "no custom AppKit/objc2 dependency may appear: {custom}"
        );
    }
    assert!(
        native.contains("get_webview_window(crate::window::MAIN)"),
        "the dock label goes through the app's own main window"
    );
    assert!(
        native.contains("set_badge_label"),
        "the dock label is Tauri's own macOS-cfg set_badge_label"
    );
    for overlay in ["SetOverlayIcon", "ITaskbarList", "TaskbarList", "thumbbar"] {
        assert!(
            !native.contains(overlay),
            "no taskbar overlay API may appear: {overlay}"
        );
    }
    // The badge title is applied on the attempt's builder and the
    // apply's live icon only — never on Windows.
    assert!(
        native.matches("builder.title(").count() == 1,
        "the attempt sets the builder title once"
    );
    assert!(
        native.matches("icon.set_title(").count() == 1,
        "the apply sets the live icon title once"
    );
    assert!(code.contains("iflive.is_live(){Self::set_dock_badge(&app,label.as_deref());}"));
}

/// d6b2052f's ownership and late-action invariants in the executor: the
/// removal goes through the app's own `remove_tray_by_id` (dropping the
/// handles alone leaves the registered tray in the resource table), the
/// suppression bit flips before any cleanup, and no tray guard is held
/// across a synchronous main-thread hop or probe wait (the handle is
/// cloned out first).
#[test]
fn the_removal_deregisters_suppresses_first_and_never_holds_the_guard_across_hops() {
    let native =
        fs::read_to_string(root().join(Path::new("src/tray/tauri/native.rs"))).expect("native.rs");
    // The real removal, not a bare drop.
    assert!(
        native.contains("remove_tray_by_id(TRAY_ID)"),
        "the removal is the app's own remove_tray_by_id, never a bare drop"
    );
    // The suppression flips before the cleanup: the suppress call's
    // position precedes the removal call's.
    let suppress_at = native
        .find("self.live.suppress()")
        .expect("the removal suppresses");
    let removal_at = native
        .find("remove_tray_by_id(TRAY_ID)")
        .expect("the removal deregisters");
    assert!(
        suppress_at < removal_at,
        "the suppression bit flips before the deregistration"
    );
    // Both consumers take an owned handle from a short inner scope. The
    // independent lock used to publish the new icon at startup is irrelevant.
    for (method, next) in [("fn apply(", "fn probe("), ("fn probe(", "fn remove(")] {
        let body = native
            .split_once(method)
            .unwrap()
            .1
            .split_once(next)
            .unwrap()
            .0;
        let clone = body.find("icon.clone()").expect("an owned handle");
        let guard_end = body
            .find("let Some(icon) = icon")
            .expect("end of the borrow");
        assert!(body[..clone].contains("self.tray.lock()") && clone < guard_end);
    }
    // The live gate rides the closures and the two executor asks.
    for check in ["menu_live.is_live()", "click_live.is_live()"] {
        assert!(
            native.contains(check),
            "a removed tray must not dispatch: {check}"
        );
    }
}
