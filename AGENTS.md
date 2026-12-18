# Moosync Project Agents and Skills

## Overview

Moosync is a cross-platform music player written in Rust, built entirely with **Bazel** using `rules_rust`. All build operations must go through Bazel — never use Cargo directly. The workspace uses bzlmod (`MODULE.bazel`) for dependency management.

Don't try to explore the entire project. Understand the context of the task and refer to the moosync skill to determine which files to read.

If the user has Jujutsu (`jj`) installed on their system, prefer using `.agents/skills/jj/SKILL.md`. Before starting any new work, create a new workspace and start working there. Once done, merge the new workspace into the original one. Every new `jj` workspace or git worktree MUST share the main repository's Bazel cache (see **Build System** rule 6) so the Bazel cache is never duplicated.

---

## Skill References

| Skill               | Purpose                                                                                           | When to Use                                                                                               |
| ------------------- | ------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------- |
| **rust**            | Hermetic Rust crate building, testing, and formatting via Bazel targets.                          | Any Rust code changes — build, test, format. See `.agents/skills/rust/SKILL.md`.                          |
| **bazel**           | Hermetic build/test/package commands; dependency management with bzlmod. Patching external rules. | Cross-project builds, packaging (`@pkg//:all`), adding dependencies. See `.agents/skills/bazel/SKILL.md`. |
| **moosync**         | Project structure — crate boundaries, UI layout, plugin system, platform-specific code patterns.  | Adding new features; understanding where to put new code. See `.agents/skills/moosync/SKILL.md`.          |
| **instrumentation** | Tracing instrumentation rules and validation tools.                                               | Any function changes or additions requiring observability. See `.agents/skills/instrumentation/SKILL.md`. |
| **tests**           | Unit and smoke testing rules, 3-section test layout, and hermetic execution.                      | Writing or refactoring tests. See `.agents/skills/tests/SKILL.md`.                                        |
| **problem-solving** | Bug replication, TDD bug fixing, and minimal diff troubleshooting.                                | Investigating bugs, fixing regressions, or reproducing unexpected behaviors. See `.agents/skills/problem-solving/SKILL.md`. |

---

### Problem Solving Guidance

Always activate and follow the **problem-solving** skill (`.agents/skills/problem-solving/SKILL.md`) whenever diagnosing, reproducing, or fixing an issue, bug, or regression:
- **Reproduce First with Tests**: Always replicate the issue with an automated test (unit or integration test, whichever is simpler) before modifying code.
- **Preserve Existing Tests**: Never alter the behavior, setup, or assertions of existing tests to make a fix pass.
- **TDD Bug Fixing**: Write the failing test first, then fix the code without altering the new test's behavior or expectations.
- **Minimal Diffs**: Keep changes minimal and surgical. Avoid large, speculative refactors or touching unrelated code.
- **Prune Dead Code**: Immediately delete any code rendered unused by changes. No backwards compatibility is needed unless explicitly requested.

---

## Core Rules

### Mandatory rules

- When fixing bugs or solving problems, follow `.agents/skills/problem-solving/SKILL.md`: reproduce with a test first, keep existing tests intact, ensure diffs are minimal, and delete unused code.
- Donot try to manually format files while editing. If Bazel skips a test, thats because nothing was changed. You can ignore that test.
- If you want to format a file, use bazel run //tools:format
- Never add comments to tests unless performing an obscure action that is unrelated to the test or too complicated to understand in layman terms.
- Never manually implement cryptographic algorithms or hash functions (e.g., MD5, SHA). Always use an established third-party crate.

### Build System

1. **Always use Bazel** — never invoke Cargo directly. Use `bazel build //path/to/target` and `bazel test //path/to/target_test`.
2. **All builds must be hermetic** — no environment variables or system libraries unless explicitly declared in a `BUILD.bazel` file.
3. If a Bazel target fails, the issue is with your code or missing dependencies — not with Bazel itself.
4. **NEVER run `bazel clean`** unless explicitly instructed by user. It invalidates cached outputs and masks real build issues.
5. **No `local_path_override` in `MODULE.bazel`**: Never commit `local_path_override` or `local_repository` for `moosync` or `extensions_sdk`; always use `git_override` pointing to `https://github.com/Moosync/...` and verify with `bazel run //tools:check_git_override`.
6. **Share the Bazel cache across all worktrees and `jj` workspaces**: Never let a new git worktree or `jj` workspace create its own default path-hashed Bazel `output_base` (which duplicates `external/` and `execroot/` on disk). Before running any `bazel` command in a new worktree/workspace:
   - Symlink (or copy) `.bazelrc.local` from the main repository if it exists so local overrides (remote cache, `--repository_cache`, toolchains, JVM limits) are reused.
   - Query the main repository's `output_base` (`bazel info output_base` from the main workspace) and configure the worktree to share it by adding `startup --output_base=<main_output_base>` to the worktree's gitignored `.bazelrc.user` (or pass `--output_base=<main_output_base>` to `bazel`).
   - Never commit `.bazelrc.local` or `.bazelrc.user` (both are gitignored). Because Bazel locks `output_base`, avoid running concurrent Bazel builds across worktrees sharing the same `output_base`.

### Rust Operations

5. Use `bazel run //tools:format -- <files>` to format Rust (`.rs`), Slint (`.slint`), Bazel (`BUILD`, `MODULE.bazel`, `.bzl`), and Protobuf (`.proto`) files. This is wired as the git pre-commit hook via `.git/hooks/pre-commit`. Do not invoke rustfmt, slint-lsp, buildifier, or buf directly — they are resolved through Bazel runfiles.
6. No Clippy lints exist in this project. Use `bazel query` to discover available targets for a crate; test suites are defined under the root `BUILD` (e.g., `core_tests`).
7. Use `bazel run //tools:extract_translations` to extract translatable strings from Slint files into `ui/slint/locales/en_US/LC_MESSAGES/slint_app.po`.
8. **Nesting and Control Flow**: Conditions should not be deeply nested and an early return pattern should be preferred (e.g., using `let else` or flat early exits). Use `else` blocks when natural and clear, but avoid deep conditional branches and avoid using `continue` inside loops to maintain clear and readable control flow.
9. **Single Responsibility**: Each function must perform only one cohesive task. Split distinct logic paths into separate, single-purpose helper functions and have the caller function orchestrate using flat early returns.
10. **Simple & Obvious Naming**: Keep function names simple and obvious. Do not repeat context from the struct or module name inside function names (e.g., in `PlaylistContentPageHandler`, use `fetch_local` or `fetch_local_songs` instead of `fetch_local_playlist_songs`).

### Tracing Instrumentation

7. Every Rust function definition must be decorated with `#[tracing::instrument(level = "...", skip_all)]` to ensure stack traces are preserved. All parameters must be skipped using `skip_all` to avoid compiler failures with non-`Debug` types.
8. Validate instrumentation by running `bazel run //tools:check_instrument`. This check runs automatically in the Git pre-commit hook.
9. **Log Level Distinction (`info` vs `debug` vs `trace`)**:
   - **`info`**: Low-frequency, high-level lifecycle milestones and user-initiated or user-visible outcomes (e.g., app startup/shutdown, database migrations, extension activation, playback start/stop, preference updates). Must remain low-noise under default production logging.
   - **`debug`**: Diagnostic context for investigating feature behavior (e.g., page show/hide, search/fetch requests and result counts, extension/IPC command handling, cache lookups, state transitions).
   - **`trace`**: High-frequency, per-item, or hot-path operations that would flood logs at `debug` (e.g., Slint `Model`/`VecModel`/`LazySongVecModel` row accessors such as `row_data`, `row_count`, `set_row_data`, `update_from`, per-tick/per-frame callbacks, and fine-grained data conversions).

### Plugin System

9. New plugins are registered by adding types to the `generate_plugin_system!()` macro call in `core/state_manager/src/lib.rs`. The macro generates all registry code — do not create plugin registration boilerplate manually.
10. **Context pattern** for platform-specific code: each major crate has a `context/` submodule (`preferences/context/keyring_context.rs`, `mpris/context/mod.rs`). New platform implementations should follow this pattern.

### Code Style & UI Modals

- **No Fully-Qualified Inline Paths**: Always import types and functions at the top of the file (`use ...;`). Never use inline fully-qualified paths (e.g., `songs_proto::...`, `crate::utils::...`) in code bodies.
- **No Abbreviations**: Do not abbreviate domain objects or variables (e.g., use `state_manager`, never `sm`).
- **Avoid Unnecessary Cloning**: Mutate collections in place rather than cloning expensive structures (like `Song`).
- **Control Flow Simplicity**: Prefer simple, direct `if let Some(...) = ...` over awkward `let Some(...) = ... else { return; }` inversions. Prefer early returns and avoid `continue` inside loops.
- **Single Responsibility & Thin UI Handlers**: Split distinct logic paths into separate helper functions; keep page handlers thin by moving multi-step coordination logic into `utils.rs`.
- **Slint Naming Conventions**: All Slint variables, properties, callbacks, and functions must strictly use `snake_case` (never `kebab-case`).
- **Error Handling & Explicit Logging**: Never ignore errors silently (e.g. avoid unlogged `if let Ok(...)` or `let Ok(...) = ... else { return; }`). All errors must be logged at least once (e.g. using `tracing::error!`). Prefer explicit `match` statements for error handling and logging rather than `else` returns that drop error context.
- **Slint Modal Lifecycle**: Reusable modals inherit from `Modal` and live in `ui/slint/src/common/`. The parent controls visibility conditionally (`if show_modal: MyModal { close => { show_modal = false; } }`). Rely on `Modal`'s built-in `callback close();` — backdrop clicks and dialog action buttons trigger `root.close()`. Do not create custom `is_open` properties on modals.
- **Explicit `tokio::spawn`**: Do not import `spawn` from tokio (e.g. `use tokio::spawn;`). Always use `tokio::spawn(...)` explicitly to avoid confusion with `slint::spawn`.
- **No Dead Code**: Never use `#[allow(dead_code)]`. If a function or item is not used in production code, remove it completely. Do NOT keep dead or unused code just to satisfy tests.
- **Avoid Unnecessary Forwarding Wrappers**: Prefer exposing cohesive sub-handlers or state structs directly (e.g., `pub autoplay`, `pub player_data`) rather than duplicating every inner method as a trivial one-line forwarding wrapper on a parent handler unless a facade boundary is needed.
- **Encapsulate State & Persistence**: Keep raw `RwLock` state (`read()`, `write()`) and `persist()` private inside dedicated state structs (e.g., `PlayerDataState`). Expose domain mutation methods that persist and emit events internally.
- **Cohesive Sub-Handlers in Dedicated Files**: Group related state, listeners, and methods into their own struct in a separate module file rather than adding fields and listeners directly onto an existing top-level handler.
- **Unit Tests for Every New Function**: Every new function or method added must have unit test coverage in its corresponding `*_test.rs` file (see `.agents/skills/tests/SKILL.md`).
- **No Leftover Temporary Binaries**: Never leave ad-hoc debug or screenshot binaries/targets in `BUILD` or `src/bin/` after verification.

### Git & Version Control

11. Never use destructive git commands (`git reset`, `git checkout`). Only use `git diff` and `git status`.

---
