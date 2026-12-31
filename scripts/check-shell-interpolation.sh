#!/usr/bin/env bash
# SPDX-License-Identifier: FSL-1.1-Apache-2.0
#
# check-shell-interpolation.sh — guard every production `sh -c` invocation
# against unquoted string interpolation.
#
# ## Why (WI-321)
#
# Helper pods run short `sh -c` scripts for JetStream stream dumps/restores
# and Dragonfly snapshot loads. Today every interpolated value passes through
# `shell_single_quote(...)`, or the script is a constant/literal with no
# interpolation. This gate prevents a future edit from silently interpolating
# an unquoted stream name, claim name, or path into a shell command string.
#
# Usage:
#   scripts/check-shell-interpolation.sh
#   scripts/check-shell-interpolation.sh --self-test

set -euo pipefail

cd "$(dirname "$0")/.."

python3 - "$@" <<'PY'
import pathlib
import re
import subprocess
import sys
import tempfile

SELF_TEST = "--self-test" in sys.argv[1:]

# Match `["sh", "-c", <expr>]` or `["/bin/sh", "-c", <expr>]` in Rust slices/vecs.
SH_ARRAY_RE = re.compile(
    r'\[\s*"(?:/bin/)?sh"\s*,\s*"-c"\s*,\s*([^,\]]+)\s*[,\]]'
)
# Match `Command::new("sh")` / `Command::new("/bin/sh")` chained with `.arg("-c").arg(<expr>)`
# or `.args(["-c", <expr>])`.
CMD_SH_ARGS_RE = re.compile(
    r'Command::new\s*\(\s*"(?:/bin/)?sh"\s*\)(?:(?!;).){0,240}?\.args\s*\(\s*\[\s*"-c"\s*,\s*([^,\]]+)\s*[,\]]',
    re.S,
)
CMD_SH_ARG_RE = re.compile(
    r'Command::new\s*\(\s*"(?:/bin/)?sh"\s*\)(?:(?!;).){0,240}?\.arg\s*\(\s*"-c"\s*\)\s*\.arg\s*\(\s*([^)]+?)\s*\)',
    re.S,
)
FN_DEF_RE = re.compile(r'\bfn\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(')
CFG_TEST_RE = re.compile(r'#\[\s*cfg\s*\(\s*test\s*\)\s*\]')
# Strip line comments and block comments while keeping line numbers.
COMMENT_RE = re.compile(r'//[^\n]*|/\*.*?\*/', re.S)


def blank_comments(src: str) -> str:
    def repl(m: re.Match[str]) -> str:
        return re.sub(r'[^\n]', ' ', m.group(0))
    return COMMENT_RE.sub(repl, src)


def mask_cfg_test_items(src: str) -> str:
    """Replace `#[cfg(test)] mod ... { ... }` and `#[cfg(test)] fn ... { ... }` bodies with spaces."""
    chars = list(src)
    n = len(chars)
    for m in CFG_TEST_RE.finditer(src):
        pos = m.end()
        # Skip whitespace and additional attributes (#[...]).
        while pos < n:
            while pos < n and chars[pos] in " \t\r\n":
                pos += 1
            if src.startswith("#[", pos):
                depth = 1
                pos += 2
                while pos < n and depth > 0:
                    if chars[pos] == "[":
                        depth += 1
                    elif chars[pos] == "]":
                        depth -= 1
                    pos += 1
            else:
                break
        # Find the opening brace of this test item (if any; stop at ';' for `mod foo;`).
        semi = src.find(";", pos)
        brace = src.find("{", pos)
        if brace == -1 or (semi != -1 and semi < brace):
            continue
        depth = 1
        i = brace + 1
        while i < n and depth > 0:
            if chars[i] == "{":
                depth += 1
            elif chars[i] == "}":
                depth -= 1
            if chars[i] != "\n":
                chars[i] = " "
            i += 1
    return "".join(chars)


def enclosing_fn_body(src: str, pos: int) -> str:
    start = src.rfind("\nfn ", 0, pos)
    if start == -1:
        start = src.rfind("\npub fn ", 0, pos)
    if start == -1:
        start = src.rfind("\npub(crate) fn ", 0, pos)
    if start == -1:
        start = max(0, pos - 4000)
    return src[start:pos + 200]


def check_expr(path: pathlib.Path, cleaned: str, start: int, arg: str, errors: list[str]) -> None:
    line_no = cleaned.count("\n", 0, start) + 1

    # Static string literal (no interpolation).
    if arg.startswith('"') or arg.startswith('r#') or arg.startswith('r"'):
        return

    # Compile-time SCREAMING_SNAKE_CASE constant (e.g. DFLY_LOAD_SCRIPT).
    if re.fullmatch(r'[A-Z][A-Z0-9_]*', arg):
        return

    # Dynamic variable (e.g. `&script`).
    var = arg.lstrip("&").strip()
    if not re.fullmatch(r'[a-z_][a-z0-9_]*', var):
        errors.append(
            f"{path}:{line_no}: dynamic sh -c argument `{arg}` is not a static literal, "
            "constant, or checked local variable; quote interpolated values with shell_single_quote"
        )
        return

    ctx = enclosing_fn_body(cleaned, start)
    # Case 1: built by calling a helper `let script = some_fn(...)`.
    call_m = re.search(rf'\blet\s+{re.escape(var)}\s*=\s*([a-z_][a-z0-9_]*)\s*\(', ctx)
    if call_m:
        helper = call_m.group(1)
        fn_m = re.search(rf'\bfn\s+{re.escape(helper)}\s*\(', cleaned)
        if fn_m:
            # Inspect the helper body up to the matching closing brace.
            brace = cleaned.find("{", fn_m.end())
            if brace != -1:
                depth = 1
                i = brace + 1
                while i < len(cleaned) and depth > 0:
                    if cleaned[i] == "{":
                        depth += 1
                    elif cleaned[i] == "}":
                        depth -= 1
                    i += 1
                helper_body = cleaned[brace:i]
                if "format!" in helper_body and "shell_single_quote" not in helper_body:
                    errors.append(
                        f"{path}:{line_no}: `{var}` is built by `{helper}()` using format! "
                        "without shell_single_quote"
                    )
                    return
        elif "format!" in ctx and "shell_single_quote" not in ctx:
            errors.append(
                f"{path}:{line_no}: `{var}` is built without visible shell_single_quote"
            )
            return
    else:
        # Case 2: built inline in the same function with format!.
        if re.search(rf'\blet\s+{re.escape(var)}\s*=\s*format!\s*\(', ctx):
            if "shell_single_quote" not in ctx:
                errors.append(
                    f"{path}:{line_no}: `{var}` is built inline with format! "
                    "without shell_single_quote"
                )
                return
        else:
            errors.append(
                f"{path}:{line_no}: could not verify how sh -c variable `{var}` is constructed"
            )


def check_file(path: pathlib.Path, raw: str) -> list[str]:
    cleaned = mask_cfg_test_items(blank_comments(raw))
    errors: list[str] = []

    for m in SH_ARRAY_RE.finditer(cleaned):
        check_expr(path, cleaned, m.start(), m.group(1).strip(), errors)
    for m in CMD_SH_ARGS_RE.finditer(cleaned):
        check_expr(path, cleaned, m.start(), m.group(1).strip(), errors)
    for m in CMD_SH_ARG_RE.finditer(cleaned):
        check_expr(path, cleaned, m.start(), m.group(1).strip(), errors)
    return errors


def list_rust_files() -> list[pathlib.Path]:
    out = subprocess.check_output(
        ["git", "ls-files", "cli/*.rs", "operator/*.rs", "desktop/*.rs"],
        text=True,
    )
    files = []
    for line in out.splitlines():
        p = pathlib.Path(line)
        parts = p.parts
        if "tests" in parts:
            continue
        if p.name.endswith("_tests.rs") or p.name.endswith("_test.rs"):
            continue
        files.append(p)
    return files


def run_self_test() -> int:
    sample_ok = '''
fn jetstream_dump_script(stream: &str) -> String {
    let q = shell_single_quote(stream);
    format!("nats stream backup {q} -")
}
fn run() {
    let script = jetstream_dump_script("orders");
    let argv: Vec<&str> = vec!["sh", "-c", &script];
    let _ = argv;
}
'''
    sample_bad = '''
fn jetstream_dump_script(stream: &str) -> String {
    format!("nats stream backup {stream} -")
}
fn run() {
    let script = jetstream_dump_script("orders");
    let argv: Vec<&str> = vec!["sh", "-c", &script];
    let _ = argv;
}
'''
    sample_inline_bad = '''
fn run(name: &str) {
    let script = format!("echo {name}");
    let _ = &["sh", "-c", &script];
}
'''
    sample_const_ok = '''
const DFLY_LOAD_SCRIPT: &str = "set -e; tar x";
fn run() {
    let argv: Vec<&str> = vec!["sh", "-c", DFLY_LOAD_SCRIPT];
    let _ = argv;
}
'''
    sample_cmd_bad = '''
fn run(name: &str) {
    let script = format!("rm -rf {name}");
    let _ = Command::new("/bin/sh").args(["-c", &script]);
}
'''
    p = pathlib.Path("synthetic.rs")
    assert check_file(p, sample_ok) == [], f"expected ok: {check_file(p, sample_ok)}"
    assert check_file(p, sample_const_ok) == [], f"expected ok: {check_file(p, sample_const_ok)}"
    bad1 = check_file(p, sample_bad)
    assert len(bad1) == 1 and "jetstream_dump_script" in bad1[0], f"expected failure: {bad1}"
    bad2 = check_file(p, sample_inline_bad)
    assert len(bad2) == 1 and "format!" in bad2[0], f"expected inline failure: {bad2}"
    bad3 = check_file(p, sample_cmd_bad)
    assert len(bad3) == 1 and "format!" in bad3[0], f"expected Command::new failure: {bad3}"
    print("check-shell-interpolation.sh --self-test: OK (5/5 cases)")
    return 0


def main() -> int:
    if SELF_TEST:
        return run_self_test()
    files = list_rust_files()
    all_errors: list[str] = []
    for f in files:
        all_errors.extend(check_file(f, f.read_text(encoding="utf-8")))
    if all_errors:
        print("check-shell-interpolation.sh: unquoted sh -c interpolation detected:\n", file=sys.stderr)
        for err in all_errors:
            print(f"  {err}", file=sys.stderr)
        print(
            "\nEvery dynamic value interpolated into a `sh -c` script must pass through "
            "`shell_single_quote(...)` (or use a static literal / constant script).",
            file=sys.stderr,
        )
        return 1
    print(f"OK: no unquoted sh -c interpolation across {len(files)} production Rust file(s)")
    return 0


sys.exit(main())
PY
