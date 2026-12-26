#!/usr/bin/env python3
import os
import re
import sys

# Regex to match function declarations
# Handles: pub fn, fn, async fn, pub async fn, pub(crate) fn, etc.
FN_RE = re.compile(r'^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:const\s+)?fn\s+(\w+)')

# Regex to match async blocks / async closures (not async fn)
ASYNC_BLOCK_RE = re.compile(r'\basync\b(?:\s+move)?(?:\s*\|[^|]*\|)?\s*\{')
FS_WRITE_RE = re.compile(r'\bfs::write\s*\(')
ALLOW_FS_WRITE_RE = re.compile(r'//\s*instrument:\s*ignore\b')
SLINT_CALLBACK_DECL_RE = re.compile(r'\bcallback\s+([a-zA-Z0-9_-]+)\s*(?:\(|;)')
GLOBAL_BIND_RE = re.compile(r'\blet\s+(?:mut\s+)?(\w+)\s*=\s*[^;]*\.(?:global::<[^>]+>|window)\s*\(\s*\)\s*;')
SLINT_ON_CALL_RE = re.compile(r'(\w+|\))\s*(?:\n\s*)?\.on_(\w+)\s*\(')

try:
    from tools.lint.instrument_common import is_valid_rs_file, get_all_rs_files, IGNORE_DIRECTIVE_RE
except ImportError:
    from instrument_common import is_valid_rs_file, get_all_rs_files, IGNORE_DIRECTIVE_RE

def skip_line_comment(content, pos, length):
    newline_pos = content.find('\n', pos)
    return newline_pos if newline_pos != -1 else length

def skip_block_comment(content, pos, length):
    end_pos = content.find('*/', pos)
    return end_pos + 1 if end_pos != -1 else length

def skip_quoted_literal(content, pos, length, quote_char):
    pos += 1
    while pos < length:
        if content[pos] == '\\':
            pos += 2
        elif content[pos] == quote_char:
            return pos
        else:
            pos += 1
    return length

def find_matching_brace(content, brace_pos, length):
    depth = 0
    pos = brace_pos
    while pos < length:
        ch = content[pos]
        if ch == '/' and pos + 1 < length:
            if content[pos + 1] == '/':
                pos = skip_line_comment(content, pos + 2, length)
            elif content[pos + 1] == '*':
                pos = skip_block_comment(content, pos + 2, length)
        elif ch in ('"', "'"):
            pos = skip_quoted_literal(content, pos, length, ch)
        elif ch == '{':
            depth += 1
        elif ch == '}':
            depth -= 1
            if depth == 0:
                return pos
        pos += 1
    return -1

def clean_leading_comments(text):
    after_close = text.lstrip()
    while after_close.startswith(("//", "/*")):
        if after_close.startswith("//"):
            newline_idx = after_close.find("\n")
            if newline_idx == -1:
                return ""
            after_close = after_close[newline_idx + 1:].lstrip()
        elif after_close.startswith("/*"):
            end_comment = after_close.find("*/")
            if end_comment == -1:
                return ""
            after_close = after_close[end_comment + 2:].lstrip()
    return after_close

def check_async_blocks(content, lines):
    """
    Finds all async blocks/closures (e.g. `async move { ... }` or `async { ... }`)
    and verifies that `.in_current_span()` or `.instrument(...)` is chained on them.
    """
    errors = []
    idx = 0
    length = len(content)

    while idx < length:
        match = re.search(r'\basync\b', content[idx:])
        if not match:
            break

        async_start = idx + match.start()
        idx = async_start + 5

        after_async = content[idx:].lstrip()
        if after_async.startswith(("fn ", "fn\t", "fn\n")):
            continue

        block_match = ASYNC_BLOCK_RE.match(content[async_start:])
        if not block_match:
            continue

        brace_pos = async_start + block_match.end() - 1
        line_num = content[:async_start].count('\n') + 1

        closing_brace_pos = find_matching_brace(content, brace_pos, length)
        if closing_brace_pos == -1:
            continue

        after_close = clean_leading_comments(content[closing_brace_pos + 1:])
        has_instrument = bool(
            re.match(r'^\.(in_current_span\s*\(\s*\)|instrument\s*\()', after_close)
        )

        if not has_instrument:
            snippet = lines[line_num - 1].strip() if line_num - 1 < len(lines) else "async block"
            errors.append((line_num, "async block/closure", snippet, "Missing '.in_current_span()' or '.instrument(...)' on async block"))

        idx = closing_brace_pos + 1

    return errors

def inspect_preceding_attributes(lines, idx, fn_name, striped):
    instrumented = False
    comment_lines = []
    for lookback in range(1, 8):
        prev_idx = idx - lookback
        if prev_idx < 0:
            break
        prev_line = lines[prev_idx].strip()
        if prev_line.startswith("//"):
            comment_lines.append(prev_line.lstrip("/").strip())
        elif "#[tracing::instrument" in prev_line or "#[instrument" in prev_line:
            instrumented = True
            break
        elif prev_line.startswith("#["):
            continue
        elif prev_line.endswith(";") or prev_line.endswith("}") or (prev_line.startswith("fn ") and not prev_line.endswith("{")):
            break

    joined_comments = " ".join(reversed(comment_lines))
    if "moosync::no_instrument" in joined_comments:
        directive_match = re.search(r'moosync::no_instrument\s*\(\s*reason\s*=\s*["\']([^"\']+)["\']\s*\)', joined_comments)
        if directive_match and directive_match.group(1).strip():
            return True, False, None
        invalid_err = (
            idx + 1,
            f"Function '{fn_name}'",
            striped,
            "Directive '// moosync::no_instrument' must specify a non-empty reason: // moosync::no_instrument(reason = \"...\")"
        )
        return False, False, invalid_err

    return False, instrumented, None

def has_function_body(lines, idx):
    f_idx = idx
    while ")" not in lines[f_idx] and f_idx + 1 < len(lines):
        f_idx += 1

    for lookahead in range(0, 5):
        if f_idx + lookahead < len(lines):
            ahead_line = lines[f_idx + lookahead].strip()
            if ";" in ahead_line:
                return False
            if "{" in ahead_line:
                return True
    return True

def should_skip_scope(line, scope_state):
    striped = line.strip()
    if "mod test" in striped or "mod tests" in striped:
        scope_state["in_test"] = True
    if striped.startswith(("pub trait ", "trait ")):
        scope_state["in_trait"] = True

    if "{" in line:
        scope_state["braces"] += line.count("{")
    if "}" in line:
        scope_state["braces"] -= line.count("}")
        if scope_state["braces"] <= 0:
            scope_state["in_test"] = False
            scope_state["in_trait"] = False
            scope_state["braces"] = 0

    return scope_state["in_test"] or scope_state["in_trait"]

def check_function_instrumentation(lines, idx, line):
    match = FN_RE.match(line)
    if not match:
        return None
    fn_name = match.group(1)
    if fn_name in ["main", "default", "from", "into", "try_from", "fmt", "clone", "drop"]:
        return None

    striped = line.strip()
    ignored, instrumented, invalid_err = inspect_preceding_attributes(lines, idx, fn_name, striped)
    if invalid_err:
        return invalid_err
    if ignored or instrumented:
        return None
    if has_function_body(lines, idx):
        return (idx + 1, f"Function '{fn_name}'", striped, "Function is missing #[tracing::instrument]")
    return None

def check_fs_write(rel_path, lines):
    normalized = rel_path.replace(os.sep, "/")
    if normalized.startswith("core/cache/"):
        return []
    errors = []
    scope_state = {"in_test": False, "in_trait": False, "braces": 0}
    for idx, line in enumerate(lines):
        if should_skip_scope(line, scope_state):
            continue
        if FS_WRITE_RE.search(line):
            prev_line = lines[idx - 1] if idx > 0 else ""
            if ALLOW_FS_WRITE_RE.search(line) or ALLOW_FS_WRITE_RE.search(prev_line):
                continue
            errors.append((
                idx + 1,
                "fs::write",
                line.strip(),
                "Direct fs::write is disallowed outside core/cache (use CacheManager::write or add // instrument: ignore)",
            ))
    return errors

def collect_slint_callbacks(project_root):
    callbacks = {"close_requested"}
    slint_root = os.path.join(project_root, "ui", "slint", "src")
    if not os.path.isdir(slint_root):
        return callbacks
    for root, _, files in os.walk(slint_root):
        for fname in files:
            if not fname.endswith(".slint"):
                continue
            fpath = os.path.join(root, fname)
            try:
                with open(fpath, "r") as f:
                    text = f.read()
                for m in SLINT_CALLBACK_DECL_RE.finditer(text):
                    callbacks.add(m.group(1).replace("-", "_"))
            except OSError:
                pass
    return callbacks


def check_slint_callbacks(rel_path, content, lines, slint_callbacks):
    normalized = rel_path.replace(os.sep, "/")
    if not normalized.startswith("ui/slint/src/") or normalized.endswith("_test.rs") or "/integration_tests/" in normalized or normalized == "ui/slint/src/test_utils.rs":
        return []

    bound_globals = {m.group(1) for m in GLOBAL_BIND_RE.finditer(content)}
    errors = []
    length = len(content)

    for match in SLINT_ON_CALL_RE.finditer(content):
        receiver = match.group(1)
        cb_name = match.group(2)
        if cb_name not in slint_callbacks:
            continue

        # Must be chained off .global::<...>() / .window() (receiver == ')') or a bound global/window var
        is_slint_receiver = False
        if receiver == ')':
            prefix = content[max(0, match.start() - 120):match.start() + 1]
            if ".global::<" in prefix or ".window()" in prefix:
                is_slint_receiver = True
        elif receiver in bound_globals:
            is_slint_receiver = True

        if not is_slint_receiver:
            continue

        line_num = content[:match.start()].count('\n') + 1
        prev_line = lines[line_num - 2] if line_num >= 2 else ""
        curr_line = lines[line_num - 1] if line_num >= 1 else ""
        if "moosync::no_instrument" in prev_line or "moosync::no_instrument" in curr_line:
            continue

        errors.append((
            line_num,
            f"Slint callback 'on_{cb_name}'",
            curr_line.strip(),
            f"Direct '.on_{cb_name}(...)' is disallowed; use crate::slint_cb!(<global>, on_{cb_name}, ...)",
        ))

    return errors


def check_file(filepath, rel_path="", slint_callbacks=None):
    if not os.path.exists(filepath):
        return []

    with open(filepath, 'r') as f:
        content = f.read()

    lines = content.splitlines()
    missing = []
    scope_state = {"in_test": False, "in_trait": False, "braces": 0}

    for idx, line in enumerate(lines):
        if should_skip_scope(line, scope_state):
            continue
        err = check_function_instrumentation(lines, idx, line)
        if err:
            missing.append(err)

    missing.extend(check_async_blocks(content, lines))
    missing.extend(check_fs_write(rel_path, lines))
    if slint_callbacks is not None:
        missing.extend(check_slint_callbacks(rel_path, content, lines, slint_callbacks))
    missing.sort(key=lambda x: x[0])
    return missing

def resolve_target_files(project_root, cli_args):
    if not cli_args:
        return get_all_rs_files(project_root)

    target_files = []
    for raw_arg in cli_args:
        abs_path = raw_arg if os.path.isabs(raw_arg) else os.path.join(project_root, raw_arg)
        rel_path = os.path.relpath(abs_path, project_root)
        norm_rel = rel_path.replace(os.sep, "/")
        if not (norm_rel.startswith("core/") or norm_rel.startswith("ui/slint/src/")):
            continue
        root, file_name = os.path.split(abs_path)
        if is_valid_rs_file(root, file_name):
            target_files.append(rel_path)
    return target_files


def main():
    has_errors = False
    project_root = os.environ.get("BUILD_WORKSPACE_DIRECTORY", os.getcwd())
    slint_callbacks = collect_slint_callbacks(project_root)
    cli_args = sys.argv[1:]

    if cli_args:
        target_files = resolve_target_files(project_root, cli_args)
        if not target_files:
            print("Success: No checkable .rs files specified.")
            sys.exit(0)
        print(f"Checking {len(target_files)} .rs file(s) for #[tracing::instrument], .in_current_span(), .instrument(), and slint_cb!()...")
    else:
        print("Checking recursively all .rs files for #[tracing::instrument], .in_current_span(), .instrument(), and slint_cb!()...")
        target_files = get_all_rs_files(project_root)
    
    for rel_path in target_files:
        full_path = os.path.join(project_root, rel_path)
        missing = check_file(full_path, rel_path, slint_callbacks)
        if missing:
            has_errors = True
            for line_num, item_name, decl, reason in missing:
                print(f"{rel_path}:{line_num}: {reason}")
                print(f"  Code: {decl}")
                
    if has_errors:
        print("\nError: Instrumentation checks failed.")
        sys.exit(1)
    else:
        print("\nSuccess: All check targets are properly instrumented.")
        sys.exit(0)

if __name__ == '__main__':
    main()

