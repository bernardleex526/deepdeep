//! Shell command signature normalization and command-to-stage classification
//! (DESIGN.md Section 5.2).
//!
//! Strips file paths, test filter arguments, environment variable prefixes, shell wrappers,
//! and runner wrappers so historical command benchmarks group stably under `(repo_id, command_sig)`.

use std::path::Path;

use crate::event::StageKind;

/// Environment / wrapper commands that transparently delegate to a trailing command.
const WRAPPER_COMMANDS: &[&str] = &["sudo", "time", "nohup", "command", "builtin", "env"];

/// Trivial navigation/setup commands skipped when splitting chained shell pipelines (`&&`, `;`).
const TRIVIAL_PREFIX_COMMANDS: &[&str] = &[
    "cd", "pushd", "popd", "export", "unset", "set", "source", ".", "true", "pwd", "mkdir",
];

/// Single-token test/lint/typecheck tools whose trailing positional arguments are always paths or filters.
const SINGLE_COMMAND_TOOLS: &[&str] = &[
    "pytest",
    "jest",
    "vitest",
    "mocha",
    "ava",
    "tap",
    "tsc",
    "eslint",
    "prettier",
    "mypy",
    "pyright",
    "flake8",
    "pylint",
    "black",
    "isort",
    "tox",
    "nox",
    "rspec",
    "ctest",
    "ninja",
    "cmake",
    "rustfmt",
    "playwright",
    "cypress",
    "rg",
    "grep",
    "fd",
    "find",
    "ls",
    "cat",
    "head",
    "tail",
    "wc",
    "tree",
    "patch",
];

/// Normalizes a raw shell command into a stable command signature (e.g. `"cargo test"`,
/// `"pytest"`, `"pnpm build"`, `"npm run lint"`).
pub fn normalize_command(raw_cmd: &str) -> Option<String> {
    let trimmed = raw_cmd.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Unwrap outer `sh -c '...'`, `bash -lc "..."`, `zsh -c "..."` invocations.
    let unwrapped = unwrap_shell_dash_c(trimmed);

    // Split chained segments (`&&`, `;`) and pick the primary substantive segment.
    let segments = split_shell_segments(&unwrapped);
    let mut normalized_candidates = Vec::new();

    for seg in segments {
        // For pipelines (`cmd1 | tee out.log`), keep the producer on the left side of the pipe.
        let left_of_pipe = split_first_pipe(&seg);
        let tokens = tokenize_shell(left_of_pipe);
        if tokens.is_empty() {
            continue;
        }
        if let Some(sig) = normalize_tokens(&tokens) {
            let head = sig.split_whitespace().next().unwrap_or("");
            if TRIVIAL_PREFIX_COMMANDS.contains(&head) {
                continue;
            }
            normalized_candidates.push(sig);
        }
    }

    if normalized_candidates.is_empty() {
        // Fall back to the very first non-empty segment if all were trivial (e.g. standalone `pwd`).
        let first_pipe = split_first_pipe(&unwrapped);
        let tokens = tokenize_shell(first_pipe);
        return normalize_tokens(&tokens);
    }

    // Prefer a verification/build command if chained (e.g. `rm -rf dist && pnpm build`).
    if let Some(verify_sig) = normalized_candidates
        .iter()
        .find(|sig| classify_command_stage(sig) == Some(StageKind::Verifying))
    {
        return Some(verify_sig.clone());
    }

    normalized_candidates.into_iter().next()
}

/// Maps a normalized command signature (such as `"cargo test"`, `"pytest"`, `"git status"`)
/// to its semantic implicit [`StageKind`], if recognizable.
pub fn classify_command_stage(command_sig: &str) -> Option<StageKind> {
    let sig = command_sig.trim().to_ascii_lowercase();
    if sig.is_empty() {
        return None;
    }
    let parts: Vec<&str> = sig.split_whitespace().collect();
    let head = parts[0];
    let second = parts.get(1).copied().unwrap_or("");
    let third = parts.get(2).copied().unwrap_or("");

    // Verifying: tests, builds, typechecks, linters, format checks.
    if matches!(
        head,
        "pytest"
            | "unittest"
            | "jest"
            | "vitest"
            | "mocha"
            | "ava"
            | "tap"
            | "tsc"
            | "eslint"
            | "mypy"
            | "pyright"
            | "flake8"
            | "pylint"
            | "tox"
            | "nox"
            | "rspec"
            | "ctest"
            | "playwright"
            | "cypress"
            | "clippy"
            | "biome"
            | "ruff"
            | "ninja"
            | "cmake"
    ) {
        return Some(StageKind::Verifying);
    }

    if matches!(head, "cargo")
        && matches!(
            second,
            "test" | "nextest" | "check" | "clippy" | "build" | "bench" | "doc" | "fmt" | "audit"
        )
    {
        return Some(StageKind::Verifying);
    }

    if matches!(head, "go")
        && matches!(second, "test" | "vet" | "build" | "check" | "generate")
    {
        return Some(StageKind::Verifying);
    }

    if matches!(head, "npm" | "pnpm" | "yarn" | "bun") {
        let script = if second == "run" { third } else { second };
        if is_verify_script_name(script) {
            return Some(StageKind::Verifying);
        }
        if matches!(second, "install" | "ci" | "add" | "remove" | "update" | "i") {
            return Some(StageKind::Coding);
        }
    }

    if matches!(
        head,
        "make" | "just" | "bazel" | "gradle" | "gradlew" | "mvn" | "dotnet" | "swift" | "zig"
            | "flutter" | "mix" | "rake" | "xcodebuild"
    ) && (second.is_empty() || is_verify_script_name(second))
    {
        return Some(StageKind::Verifying);
    }

    // Exploring: read-only inspection & repository queries.
    if matches!(
        head,
        "ls" | "find" | "rg" | "grep" | "ag" | "fd" | "cat" | "head" | "tail" | "wc" | "tree"
            | "pwd" | "which" | "file" | "stat" | "du" | "df" | "env"
    ) {
        return Some(StageKind::Exploring);
    }

    if head == "git" {
        return match second {
            "status" | "log" | "diff" | "show" | "branch" | "rev-parse" | "ls-files" | "blame"
            | "grep" | "describe" | "tag" | "remote" => Some(StageKind::Exploring),
            "apply" | "checkout" | "switch" | "cherry-pick" | "merge" | "rebase" | "add"
            | "commit" | "mv" | "rm" => Some(StageKind::Coding),
            _ => None,
        };
    }

    // Coding: explicit code/dependency mutation commands.
    if matches!(
        head,
        "patch" | "prettier" | "black" | "isort" | "rustfmt" | "pip" | "uv" | "poetry"
    ) {
        return Some(StageKind::Coding);
    }

    None
}

fn is_verify_script_name(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    matches!(
        name,
        "test"
            | "tests"
            | "t"
            | "spec"
            | "unit"
            | "e2e"
            | "integration"
            | "build"
            | "compile"
            | "bundle"
            | "check"
            | "typecheck"
            | "types"
            | "tsc"
            | "lint"
            | "verify"
            | "validate"
            | "ci"
            | "package"
            | "coverage"
            | "fmt"
            | "format"
    ) || name.starts_with("test:")
        || name.starts_with("build:")
        || name.starts_with("lint:")
        || name.starts_with("check:")
        || name.ends_with(":test")
        || name.ends_with(":check")
        || name.ends_with(":lint")
}

/// Unwraps `bash -lc "..."`, `sh -c '...'`, `zsh -c "..."` when the whole command is a shell wrapper.
fn unwrap_shell_dash_c(input: &str) -> String {
    let tokens = tokenize_shell(input);
    if tokens.len() >= 3 {
        let bin = strip_binary_path(&tokens[0]);
        if matches!(bin.as_str(), "sh" | "bash" | "zsh" | "dash" | "fish") {
            // Find `-c` or combined short flag ending with `c` (e.g. `-lc`, `-ec`)
            for idx in 1..tokens.len() - 1 {
                let tok = &tokens[idx];
                if tok == "-c"
                    || (tok.starts_with('-')
                        && !tok.starts_with("--")
                        && tok.len() <= 4
                        && tok.ends_with('c'))
                {
                    let inner = tokens[idx + 1].trim();
                    if !inner.is_empty() {
                        return inner.to_string();
                    }
                }
            }
        }
    }
    input.to_string()
}

/// Splits top-level shell segments separated by `&&`, `||`, or `;` while respecting quotes.
fn split_shell_segments(input: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if escaped {
            current.push(c);
            escaped = false;
            i += 1;
            continue;
        }
        if c == '\\' && !in_single {
            current.push(c);
            escaped = true;
            i += 1;
            continue;
        }
        if c == '\'' && !in_double {
            in_single = !in_single;
            current.push(c);
            i += 1;
            continue;
        }
        if c == '"' && !in_single {
            in_double = !in_double;
            current.push(c);
            i += 1;
            continue;
        }
        if !in_single && !in_double {
            if c == ';' || c == '\n' {
                if !current.trim().is_empty() {
                    segments.push(current.trim().to_string());
                }
                current.clear();
                i += 1;
                continue;
            }
            if (c == '&' && chars.get(i + 1) == Some(&'&'))
                || (c == '|' && chars.get(i + 1) == Some(&'|'))
            {
                if !current.trim().is_empty() {
                    segments.push(current.trim().to_string());
                }
                current.clear();
                i += 2;
                continue;
            }
        }
        current.push(c);
        i += 1;
    }

    if !current.trim().is_empty() {
        segments.push(current.trim().to_string());
    }
    segments
}

/// Returns the substring before the first unquoted single pipe `|` (ignoring `||`).
fn split_first_pipe(segment: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let bytes = segment.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if b == b'\\' && !in_single {
            escaped = true;
            i += 1;
            continue;
        }
        if b == b'\'' && !in_double {
            in_single = !in_single;
            i += 1;
            continue;
        }
        if b == b'"' && !in_single {
            in_double = !in_double;
            i += 1;
            continue;
        }
        if !in_single && !in_double && b == b'|' {
            if bytes.get(i + 1) != Some(&b'|') {
                return segment[..i].trim();
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    segment.trim()
}

/// Shell-aware tokenizer that strips outer quotes and handles backslash escapes.
fn tokenize_shell(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut token_started = false;

    for c in input.chars() {
        if escaped {
            current.push(c);
            escaped = false;
            token_started = true;
            continue;
        }
        if c == '\\' && !in_single {
            escaped = true;
            token_started = true;
            continue;
        }
        if c == '\'' && !in_double {
            in_single = !in_single;
            token_started = true;
            continue;
        }
        if c == '"' && !in_single {
            in_double = !in_double;
            token_started = true;
            continue;
        }
        if !in_single && !in_double && c.is_whitespace() {
            if token_started {
                tokens.push(std::mem::take(&mut current));
                token_started = false;
            }
            continue;
        }
        current.push(c);
        token_started = true;
    }

    if token_started {
        tokens.push(current);
    }
    tokens
}

fn is_env_assignment(token: &str) -> bool {
    let Some((key, _val)) = token.split_once('=') else {
        return false;
    };
    !key.is_empty()
        && key
            .chars()
            .enumerate()
            .all(|(i, c)| (i == 0 && (c.is_ascii_alphabetic() || c == '_')) || (i > 0 && (c.is_ascii_alphanumeric() || c == '_')))
}

fn strip_binary_path(raw: &str) -> String {
    // Handle both Unix and Windows path separators.
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(raw)
        .to_ascii_lowercase();
    base.trim_end_matches(".exe")
        .trim_end_matches(".cmd")
        .trim_end_matches(".bat")
        .to_string()
}

fn is_clean_subcommand(token: &str) -> bool {
    if token.is_empty()
        || token.starts_with('-')
        || token.starts_with('~')
        || token.starts_with('$')
        || token.starts_with('.')
        || token.contains('/')
        || token.contains('\\')
        || token.contains('=')
        || token.contains(':')
        || token.contains('*')
        || token.len() > 32
    {
        return false;
    }
    // Reject tokens that look like filenames (e.g. `main.rs`, `test_auth.py`) or pure numbers.
    if token.contains('.') || token.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    token
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn normalize_tokens(tokens: &[String]) -> Option<String> {
    if tokens.is_empty() {
        return None;
    }

    // Strip leading env assignments (`FOO=bar`), wrapper commands (`sudo`, `env`, `timeout`, `nice`),
    // and redirection tokens.
    let mut idx = 0;
    while idx < tokens.len() {
        let tok = &tokens[idx];
        if is_env_assignment(tok) {
            idx += 1;
            continue;
        }
        let bin = strip_binary_path(tok);
        if WRAPPER_COMMANDS.contains(&bin.as_str()) {
            idx += 1;
            // Skip flags belonging to `env` / `sudo` / `time`
            while idx < tokens.len() && tokens[idx].starts_with('-') {
                let flag = &tokens[idx];
                idx += 1;
                if matches!(flag.as_str(), "-u" | "-C" | "-S" | "-g") && idx < tokens.len() {
                    idx += 1;
                }
            }
            continue;
        }
        if bin == "timeout" {
            idx += 1;
            while idx < tokens.len() && tokens[idx].starts_with('-') {
                let flag = &tokens[idx];
                idx += 1;
                if matches!(flag.as_str(), "-s" | "--signal" | "-k" | "--kill-after")
                    && idx < tokens.len()
                {
                    idx += 1;
                }
            }
            // Skip duration positional arg (e.g. `60`, `30s`)
            if idx < tokens.len() {
                idx += 1;
            }
            continue;
        }
        if bin == "nice" {
            idx += 1;
            if idx < tokens.len() && tokens[idx] == "-n" {
                idx += 2;
            } else if idx < tokens.len() && tokens[idx].starts_with('-') {
                idx += 1;
            }
            continue;
        }
        break;
    }

    if idx >= tokens.len() {
        return None;
    }

    let head = strip_binary_path(&tokens[idx]);
    if head.is_empty() {
        return None;
    }
    let rest = &tokens[idx + 1..];

    // Strip runner prefixes that delegate directly to another command.
    match head.as_str() {
        "npx" | "pnpx" | "bunx" => {
            let next_idx = skip_flags(
                rest,
                &["-p", "--package", "-c", "--call", "--userconfig"],
            );
            if next_idx < rest.len() {
                return normalize_tokens(&rest[next_idx..]);
            }
            return Some(head);
        }
        "uv" | "poetry" | "pipenv" | "pdm" => {
            let next_idx = skip_flags(rest, &["--directory", "-C", "--project", "--python"]);
            if let Some(sub) = rest.get(next_idx) {
                if sub == "run" && next_idx + 1 < rest.len() {
                    let after_run = skip_flags(
                        &rest[next_idx + 1..],
                        &["--with", "--python", "-p", "--extra", "--group"],
                    );
                    if next_idx + 1 + after_run < rest.len() {
                        return normalize_tokens(&rest[next_idx + 1 + after_run..]);
                    }
                }
                if is_clean_subcommand(sub) {
                    return Some(format!("{head} {}", sub.to_ascii_lowercase()));
                }
            }
            return Some(head);
        }
        "bundle" => {
            if rest.first().map(String::as_str) == Some("exec") && rest.len() > 1 {
                return normalize_tokens(&rest[1..]);
            }
            if let Some(sub) = rest.first().filter(|s| is_clean_subcommand(s)) {
                return Some(format!("bundle {}", sub.to_ascii_lowercase()));
            }
            return Some("bundle".to_string());
        }
        "python" | "python3" | "py" => {
            // `python -m pytest tests/a.py -k x` -> `pytest`
            let mut i = 0;
            while i < rest.len() {
                if rest[i] == "-m" {
                    if let Some(module) = rest.get(i + 1) {
                        let mut synthetic = Vec::with_capacity(rest.len() - i - 1);
                        synthetic.push(module.clone());
                        synthetic.extend_from_slice(&rest[i + 2..]);
                        return normalize_tokens(&synthetic);
                    }
                }
                if !rest[i].starts_with('-') {
                    break;
                }
                i += 1;
            }
            return Some("python".to_string());
        }
        "cargo" => return Some(normalize_cargo(rest)),
        "npm" => return Some(normalize_npm(rest)),
        "pnpm" => return Some(normalize_pnpm(rest)),
        "yarn" => return Some(normalize_yarn(rest)),
        "bun" => return Some(normalize_bun(rest)),
        "git" => return Some(normalize_git(rest)),
        "go" => return Some(normalize_go(rest)),
        "docker" | "podman" => return Some(normalize_docker(&head, rest)),
        "ruff" | "biome" => return Some(normalize_subcommand_linter(&head, rest)),
        "make" | "just" => return Some(normalize_make_like(&head, rest)),
        "dotnet" | "swift" | "bazel" | "gradle" | "gradlew" | "mvn" | "flutter" | "mix"
        | "zig" | "kubectl" | "pip" | "pip3" => {
            let sub_idx = skip_flags(
                rest,
                &[
                    "-f", "--file", "-C", "--dir", "--cwd", "-n", "--namespace", "-p",
                    "--project", "--configuration", "-c",
                ],
            );
            let canonical_head = if head == "pip3" { "pip" } else { head.as_str() };
            if let Some(sub) = rest.get(sub_idx).filter(|s| is_clean_subcommand(s)) {
                return Some(format!("{canonical_head} {}", sub.to_ascii_lowercase()));
            }
            return Some(canonical_head.to_string());
        }
        _ => {}
    }

    // Known single-command test/lint/explore binaries: strip all path/filter args.
    if SINGLE_COMMAND_TOOLS.contains(&head.as_str()) {
        return Some(head);
    }

    // Generic fallback: keep one clean subcommand if present before flags/paths.
    let sub_idx = skip_flags(rest, &["-C", "-f", "--file", "--dir", "--cwd", "-p"]);
    if let Some(sub) = rest.get(sub_idx) {
        if is_clean_subcommand(sub) && !looks_like_path(sub) {
            return Some(format!("{head} {}", sub.to_ascii_lowercase()));
        }
    }

    Some(head)
}

fn looks_like_path(s: &str) -> bool {
    Path::new(s).components().count() > 1 || s.contains('.')
}

/// Advances past flag tokens (and value arguments for flags in `flags_with_value`).
fn skip_flags(args: &[String], flags_with_value: &[&str]) -> usize {
    let mut i = 0;
    while i < args.len() {
        let tok = &args[i];
        if tok == "--" {
            return args.len();
        }
        if tok.starts_with('-') {
            if let Some((flag_name, _)) = tok.split_once('=') {
                let _ = flag_name;
                i += 1;
            } else if flags_with_value.contains(&tok.as_str()) {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        break;
    }
    i
}

fn normalize_cargo(rest: &[String]) -> String {
    let mut i = 0;
    // Skip optional `+nightly` / `+stable` toolchain specifier.
    if rest.get(i).is_some_and(|t| t.starts_with('+')) {
        i += 1;
    }
    let rel = skip_flags(
        &rest[i..],
        &["-C", "--config", "--color", "-Z", "--manifest-path", "--target-dir"],
    );
    i += rel;

    let Some(sub) = rest.get(i).filter(|s| is_clean_subcommand(s)) else {
        return "cargo".to_string();
    };
    let sub_lower = sub.to_ascii_lowercase();
    let after = &rest[i + 1..];

    // Preserve `--release` distinction for `cargo build --release` since release builds
    // have dramatically different historical latency distributions (DESIGN.md Section 4.2).
    if sub_lower == "build" && after.iter().any(|t| t == "--release" || t == "-r") {
        return "cargo build --release".to_string();
    }

    format!("cargo {sub_lower}")
}

fn normalize_npm(rest: &[String]) -> String {
    let i = skip_flags(rest, &["--prefix", "-C", "--workspace", "-w", "--loglevel"]);
    let Some(sub) = rest.get(i) else {
        return "npm".to_string();
    };
    let sub_lower = sub.to_ascii_lowercase();
    match sub_lower.as_str() {
        "run" | "run-script" => {
            let after = &rest[i + 1..];
            let s_idx = skip_flags(after, &["--prefix", "--workspace", "-w"]);
            if let Some(script) = after.get(s_idx) {
                if !script.starts_with('-') && !script.is_empty() {
                    return format!("npm run {}", script.to_ascii_lowercase());
                }
            }
            "npm run".to_string()
        }
        "t" | "tst" | "test" => "npm test".to_string(),
        "i" | "install" => "npm install".to_string(),
        "exec" => {
            let after = &rest[i + 1..];
            let s_idx = skip_flags(after, &["-p", "--package", "-w", "--workspace"]);
            if s_idx < after.len() {
                if let Some(norm) = normalize_tokens(&after[s_idx..]) {
                    return norm;
                }
            }
            "npm exec".to_string()
        }
        other if is_clean_subcommand(other) => format!("npm {other}"),
        _ => "npm".to_string(),
    }
}

fn normalize_pnpm(rest: &[String]) -> String {
    let flags_with_val = &[
        "--filter",
        "-F",
        "-C",
        "--dir",
        "--workspace-concurrency",
        "--reporter",
        "--loglevel",
        "--config",
    ];
    let i = skip_flags(rest, flags_with_val);
    let Some(sub) = rest.get(i) else {
        return "pnpm".to_string();
    };
    let sub_lower = sub.to_ascii_lowercase();
    match sub_lower.as_str() {
        "run" => {
            let after = &rest[i + 1..];
            let s_idx = skip_flags(after, flags_with_val);
            if let Some(script) = after.get(s_idx) {
                if !script.starts_with('-') && !script.is_empty() {
                    return format!("pnpm run {}", script.to_ascii_lowercase());
                }
            }
            "pnpm run".to_string()
        }
        "exec" | "dlx" => {
            let after = &rest[i + 1..];
            let s_idx = skip_flags(after, flags_with_val);
            if s_idx < after.len() {
                if let Some(norm) = normalize_tokens(&after[s_idx..]) {
                    return norm;
                }
            }
            format!("pnpm {sub_lower}")
        }
        "i" | "install" => "pnpm install".to_string(),
        other if is_clean_subcommand(other) => format!("pnpm {other}"),
        _ => "pnpm".to_string(),
    }
}

fn normalize_yarn(rest: &[String]) -> String {
    let flags_with_val = &["--cwd", "--mode", "--network-timeout"];
    let i = skip_flags(rest, flags_with_val);
    let Some(sub) = rest.get(i) else {
        return "yarn".to_string();
    };
    let sub_lower = sub.to_ascii_lowercase();
    match sub_lower.as_str() {
        "workspace" => {
            // `yarn workspace @app/web build` -> `yarn build`
            let after = rest.get(i + 2..).unwrap_or(&[]);
            normalize_yarn(after)
        }
        "run" => {
            let after = &rest[i + 1..];
            let s_idx = skip_flags(after, flags_with_val);
            if let Some(script) = after.get(s_idx) {
                if !script.starts_with('-') && !script.is_empty() {
                    return format!("yarn run {}", script.to_ascii_lowercase());
                }
            }
            "yarn run".to_string()
        }
        other if is_clean_subcommand(other) => format!("yarn {other}"),
        _ => "yarn".to_string(),
    }
}

fn normalize_bun(rest: &[String]) -> String {
    let flags_with_val = &["--cwd", "-c", "--config", "--env-file"];
    let i = skip_flags(rest, flags_with_val);
    let Some(sub) = rest.get(i) else {
        return "bun".to_string();
    };
    let sub_lower = sub.to_ascii_lowercase();
    match sub_lower.as_str() {
        "run" => {
            let after = &rest[i + 1..];
            let s_idx = skip_flags(after, flags_with_val);
            if let Some(script) = after.get(s_idx) {
                if !script.starts_with('-') && !script.is_empty() {
                    return format!("bun run {}", script.to_ascii_lowercase());
                }
            }
            "bun run".to_string()
        }
        "x" => {
            let after = &rest[i + 1..];
            if !after.is_empty() {
                if let Some(norm) = normalize_tokens(after) {
                    return norm;
                }
            }
            "bun".to_string()
        }
        "i" | "install" => "bun install".to_string(),
        other if is_clean_subcommand(other) => format!("bun {other}"),
        _ => "bun".to_string(),
    }
}

fn normalize_git(rest: &[String]) -> String {
    let i = skip_flags(
        rest,
        &[
            "-C",
            "-c",
            "--git-dir",
            "--work-tree",
            "--namespace",
            "--super-prefix",
        ],
    );
    if let Some(sub) = rest.get(i).filter(|s| is_clean_subcommand(s)) {
        return format!("git {}", sub.to_ascii_lowercase());
    }
    "git".to_string()
}

fn normalize_go(rest: &[String]) -> String {
    if let Some(sub) = rest.first().filter(|s| is_clean_subcommand(s)) {
        return format!("go {}", sub.to_ascii_lowercase());
    }
    "go".to_string()
}

fn normalize_docker(head: &str, rest: &[String]) -> String {
    let i = skip_flags(
        rest,
        &["-H", "--host", "-c", "--context", "--config", "-l", "--log-level"],
    );
    let Some(sub) = rest.get(i).filter(|s| is_clean_subcommand(s)) else {
        return head.to_string();
    };
    let sub_lower = sub.to_ascii_lowercase();
    if sub_lower == "compose" {
        let after = &rest[i + 1..];
        let j = skip_flags(after, &["-f", "--file", "-p", "--project-name", "--profile"]);
        if let Some(sub2) = after.get(j).filter(|s| is_clean_subcommand(s)) {
            return format!("{head} compose {}", sub2.to_ascii_lowercase());
        }
        return format!("{head} compose");
    }
    format!("{head} {sub_lower}")
}

fn normalize_subcommand_linter(head: &str, rest: &[String]) -> String {
    let i = skip_flags(rest, &["--config", "-c"]);
    if let Some(sub) = rest.get(i) {
        let lower = sub.to_ascii_lowercase();
        if matches!(lower.as_str(), "check" | "format" | "lint" | "ci" | "rule") {
            return format!("{head} {lower}");
        }
    }
    head.to_string()
}

fn normalize_make_like(head: &str, rest: &[String]) -> String {
    let mut i = 0;
    while i < rest.len() {
        let tok = &rest[i];
        if tok == "--" {
            break;
        }
        if is_env_assignment(tok) {
            i += 1;
            continue;
        }
        if tok.starts_with('-') {
            if matches!(
                tok.as_str(),
                "-f" | "--file" | "-C" | "--directory" | "-j" | "--jobs" | "-d"
            ) {
                i += 1;
                if tok == "-j" || tok == "--jobs" {
                    // `-j` may optionally take a numeric count
                    if rest.get(i).is_some_and(|n| n.chars().all(|c| c.is_ascii_digit())) {
                        i += 1;
                    }
                } else if i < rest.len() {
                    i += 1;
                }
            } else {
                i += 1;
            }
            continue;
        }
        if is_clean_subcommand(tok) {
            return format!("{head} {}", tok.to_ascii_lowercase());
        }
        break;
    }
    head.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_design_doc_canonical_examples() {
        assert_eq!(
            normalize_command("cargo test -p deepdeep-core survival::tests"),
            Some("cargo test".to_string())
        );
        assert_eq!(
            normalize_command("cargo test -p foo bar"),
            Some("cargo test".to_string())
        );
        assert_eq!(
            normalize_command("pytest tests/api/test_auth.py -k login"),
            Some("pytest".to_string())
        );
        assert_eq!(
            normalize_command("pytest tests/a.py -k x"),
            Some("pytest".to_string())
        );
        assert_eq!(
            normalize_command("pnpm --filter web build"),
            Some("pnpm build".to_string())
        );
        assert_eq!(
            normalize_command("npm run lint -- --fix"),
            Some("npm run lint".to_string())
        );
    }

    #[test]
    fn strips_env_prefixes_wrappers_paths_and_chains() {
        assert_eq!(
            normalize_command(r#"RUST_LOG=debug RUSTFLAGS="-D warnings" cargo clippy --all-targets"#),
            Some("cargo clippy".to_string())
        );
        assert_eq!(
            normalize_command("cd /workspace/app && env CI=1 /usr/local/bin/pytest tests/unit/ -q"),
            Some("pytest".to_string())
        );
        assert_eq!(
            normalize_command("bash -lc 'cd src && pnpm -F @deepdeep/hud test --watch=false'"),
            Some("pnpm test".to_string())
        );
        assert_eq!(
            normalize_command("python3 -m pytest tests/test_core.py -k smoke | tee out.log"),
            Some("pytest".to_string())
        );
        assert_eq!(
            normalize_command("uv run pytest tests/test_api.py"),
            Some("pytest".to_string())
        );
        assert_eq!(
            normalize_command("npx --yes tsc --noEmit -p tsconfig.json"),
            Some("tsc".to_string())
        );
        assert_eq!(
            normalize_command("cargo build --release -p deepdeep-core"),
            Some("cargo build --release".to_string())
        );
        assert_eq!(
            normalize_command("git -C /tmp/repo status --short"),
            Some("git status".to_string())
        );
        assert_eq!(
            normalize_command("make -j8 -C build test"),
            Some("make test".to_string())
        );
        assert_eq!(normalize_command("   "), None);
    }

    #[test]
    fn classifies_command_stages_accurately() {
        assert_eq!(classify_command_stage("cargo test"), Some(StageKind::Verifying));
        assert_eq!(classify_command_stage("pytest"), Some(StageKind::Verifying));
        assert_eq!(classify_command_stage("pnpm build"), Some(StageKind::Verifying));
        assert_eq!(classify_command_stage("npm run lint"), Some(StageKind::Verifying));
        assert_eq!(classify_command_stage("git status"), Some(StageKind::Exploring));
        assert_eq!(classify_command_stage("rg"), Some(StageKind::Exploring));
        assert_eq!(classify_command_stage("pnpm install"), Some(StageKind::Coding));
    }
}
