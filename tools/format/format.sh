#!/usr/bin/env bash
# Formatter script using hermetic tools from Bazel runfiles.

# --- begin runfiles.bash initialization v2 ---
# Copy-pasted from the Bazel Bash runfiles library v2.
set -uo pipefail; f=bazel_tools/tools/bash/runfiles/runfiles.bash
source "${RUNFILES_DIR:-/dev/null}/$f" 2>/dev/null || \
  source "$(grep -sm1 "^$f " "${RUNFILES_MANIFEST_FILE:-/dev/null}" | cut -f2- -d' ')" 2>/dev/null || \
  source "$0.runfiles/$f" 2>/dev/null || \
  source "$(grep -sm1 "^$f " "$0.runfiles_manifest" | cut -f2- -d' ')" 2>/dev/null || \
  source "$(dirname "$0")/$f" 2>/dev/null || \
  source "$(dirname "$0")/$0.runfiles/$f" 2>/dev/null || \
  { echo >&2 "ERROR: cannot find $f"; exit 1; }
# --- end runfiles.bash initialization v2 ---

resolve_opt() {
  local raw="$1"
  if [[ -z "$raw" || "$raw" == "-" ]]; then
    printf ''
    return 0
  fi
  rlocation "$raw"
}

RUSTFMT_PATH=$(resolve_opt "$1")
SLINT_FMT_PATH=$(resolve_opt "$2")
BUILDIFIER_PATH=$(resolve_opt "$3")
BUF_PATH=$(resolve_opt "$4")
shift 4

check_rustfmt() {
  if [[ -z "$RUSTFMT_PATH" ]] || [[ ! -f "$RUSTFMT_PATH" ]]; then
    echo "ERROR: Could not resolve hermetic rustfmt path" >&2
    exit 1
  fi
}

check_slint_fmt() {
  if [[ -z "$SLINT_FMT_PATH" ]] || [[ ! -f "$SLINT_FMT_PATH" ]]; then
    echo "ERROR: Could not resolve hermetic slint_fmt path" >&2
    exit 1
  fi
}

check_buildifier() {
  if [[ -z "$BUILDIFIER_PATH" ]] || [[ ! -f "$BUILDIFIER_PATH" ]]; then
    echo "ERROR: Could not resolve hermetic buildifier path" >&2
    exit 1
  fi
}

check_buf() {
  if [[ -z "$BUF_PATH" ]] || [[ ! -f "$BUF_PATH" ]]; then
    echo "ERROR: Could not resolve hermetic buf path" >&2
    exit 1
  fi
  chmod +x "$BUF_PATH" 2>/dev/null || true
}

# Get the root of the workspace
WORKSPACE_DIR="${BUILD_WORKSPACE_DIRECTORY:-$(pwd)}"
cd "$WORKSPACE_DIR" || exit

if [[ "${1:-}" = "--fix" ]]; then
  shift
  file="${1:-}"
  case "$file" in
    *.rs)
      check_rustfmt
      "$RUSTFMT_PATH" --edition 2024 --emit stdout
      ;;
    *.slint)
      check_slint_fmt
      TMP=$(mktemp --suffix=.slint)
      trap 'rm -f "$TMP"' EXIT
      cat > "$TMP"
      "$SLINT_FMT_PATH" format "$TMP"
      ;;
    *BUILD|*BUILD.bazel|*WORKSPACE|*WORKSPACE.bazel|*MODULE.bazel|*.bzl|*.bazel)
      check_buildifier
      "$BUILDIFIER_PATH" -path "$file"
      ;;
    *.proto)
      check_buf
      TMPDIR=$(mktemp -d)
      trap 'rm -rf "$TMPDIR"' EXIT
      TMP="$TMPDIR/$(basename "$file")"
      cat > "$TMP"
      "$BUF_PATH" format "$TMP"
      ;;
    *)
      cat
      ;;
  esac
  exit 0
fi

if [[ $# -gt 0 ]]; then
  for file in "$@"; do
    if [[ -f "$file" ]]; then
      case "$file" in
        *.rs)
          check_rustfmt
          echo "Formatting $file..."
          "$RUSTFMT_PATH" --edition 2024 "$file"
          ;;
        *.slint)
          check_slint_fmt
          echo "Formatting $file..."
          "$SLINT_FMT_PATH" format -i "$file"
          ;;
        *BUILD|*BUILD.bazel|*WORKSPACE|*WORKSPACE.bazel|*MODULE.bazel|*.bzl|*.bazel)
          check_buildifier
          echo "Formatting $file..."
          "$BUILDIFIER_PATH" "$file"
          ;;
        *.proto)
          check_buf
          echo "Formatting $file..."
          "$BUF_PATH" format -w "$file"
          ;;
      esac
    fi
  done
else
  if [[ -n "$RUSTFMT_PATH" ]]; then
    check_rustfmt
    echo "Formatting all Rust files..."
    find . -type f -name "*.rs" \
      -not -path "*/bazel-*" \
      -not -path "*/target/*" \
      -not -path "*/.git/*" \
      -print0 | xargs -0 "$RUSTFMT_PATH" --edition 2024
  fi

  if [[ -n "$SLINT_FMT_PATH" ]]; then
    check_slint_fmt
    echo "Formatting all Slint files..."
    find . -type f -name "*.slint" \
      -not -path "*/bazel-*" \
      -not -path "*/.git/*" \
      -print0 | xargs -0 -n 1 "$SLINT_FMT_PATH" format -i
  fi

  if [[ -n "$BUILDIFIER_PATH" ]]; then
    check_buildifier
    echo "Formatting all Bazel files..."
    find . -type f \( -name "BUILD" -o -name "BUILD.bazel" -o -name "WORKSPACE" -o -name "WORKSPACE.bazel" -o -name "MODULE.bazel" -o -name "*.MODULE.bazel" -o -name "*.bzl" -o -name "*.bazel" \) \
      -not -path "*/bazel-*" \
      -not -path "*/target/*" \
      -not -path "*/.git/*" \
      -print0 | xargs -0 "$BUILDIFIER_PATH"
  fi

  if [[ -n "$BUF_PATH" ]]; then
    check_buf
    echo "Formatting all Proto files..."
    find . -type f -name "*.proto" \
      -not -path "*/bazel-*" \
      -not -path "*/target/*" \
      -not -path "*/.git/*" \
      -print0 | xargs -0 -n 1 "$BUF_PATH" format -w
  fi
fi

echo "Formatting completed."
