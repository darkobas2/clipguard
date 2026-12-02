use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use std::env;
use std::io::{self, Read, Write};
use std::process::{Command, Stdio};

const SECRET_MIME_PATTERNS: &[&str] = &[
    "x-kde-passwordmanagerhint",
    "application/x-password",
    "application/x-keepass",
    "application/x-bitwarden",
    "x-secret",
    "password",
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum UnwrapMode {
    /// Smart shell/TUI unwrap: preserves spaces between args, joins broken URLs/paths/flags
    #[default]
    Smart,
    /// Join all lines with no spaces (ideal for wrapped URLs, hashes, tokens, long paths)
    Tight,
    /// Join all lines with a single space
    Space,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct UnwrapOptions {
    pub mode: UnwrapMode,
    pub primary: bool,
    pub stdin: bool,
    pub stdout: bool,
    pub preserve_scripts: bool,
}

pub fn run_unwrap(opts: UnwrapOptions) -> Result<()> {
    let raw = if opts.stdin {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .context("failed to read from stdin")?;
        buf
    } else {
        read_clipboard_guarded(opts.primary)?
    };

    let cleaned = if opts.preserve_scripts && looks_like_intentional_multiline_script(&raw) {
        raw.clone()
    } else {
        unwrap_text(&raw, opts.mode)
    };

    if opts.stdout {
        print!("{cleaned}");
        io::stdout().flush()?;
    } else {
        write_clipboard(&cleaned, opts.primary)?;
        if !opts.primary {
            // Best-effort sync to PRIMARY so middle-click paste in terminals like
            // Terminator also gets the unwrapped text.
            let _ = write_clipboard(&cleaned, true);
        }
        let target = if opts.primary {
            "PRIMARY"
        } else {
            "CLIPBOARD + PRIMARY"
        };
        let orig_lines = raw.lines().count();
        println!(
            "Unwrapped {target} ({orig_lines} lines -> {} chars).",
            cleaned.chars().count()
        );
    }

    Ok(())
}

/// Detect intentional multi-line scripts (shebangs or heredocs) that should not be flattened
/// during automatic bracketed-paste (middle-click / Ctrl+Shift+V) unwrapping.
pub fn looks_like_intentional_multiline_script(input: &str) -> bool {
    let trimmed = input.trim_start();
    if trimmed.starts_with("#!") {
        return true;
    }
    // Check for shell heredoc `<<EOF`, `<<-EOF`, `<<'EOF'`, `<<"EOF"` (but not `<<<` here-string)
    let bytes = input.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        let prev_is_lt = i > 0 && bytes[i - 1] == b'<';
        if !prev_is_lt && bytes[i] == b'<' && bytes[i + 1] == b'<' && bytes[i + 2] != b'<' {
            let mut j = i + 2;
            if j < bytes.len() && bytes[j] == b'-' {
                j += 1;
            }
            while j < bytes.len() && bytes[j] == b' ' {
                j += 1;
            }
            if j < bytes.len() && matches!(bytes[j], b'\'' | b'"' | b'\\') {
                j += 1;
            }
            if j < bytes.len() && (bytes[j].is_ascii_alphabetic() || bytes[j] == b'_') {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Inspect offered MIME types before reading; refuse password-manager secrets or non-text buffers.
fn check_clipboard_mime_types(mime_types: &[String]) -> Result<()> {
    if mime_types.is_empty() {
        bail!("clipboard is empty");
    }

    for mime in mime_types {
        let lower = mime.to_ascii_lowercase();
        if SECRET_MIME_PATTERNS.iter().any(|pat| lower.contains(pat)) {
            bail!(
                "refusing to read clipboard: secret/password-manager MIME type ({mime}) detected"
            );
        }
    }

    let has_text = mime_types.iter().any(|m| {
        let lower = m.to_ascii_lowercase();
        lower.starts_with("text/") || lower == "utf8_string" || lower == "string"
    });
    if !has_text {
        bail!(
            "clipboard does not contain text (offered: {})",
            mime_types.first().map(String::as_str).unwrap_or("unknown")
        );
    }

    Ok(())
}

fn read_clipboard_guarded(primary: bool) -> Result<String> {
    let mut list_cmd = Command::new("wl-paste");
    if primary {
        list_cmd.arg("--primary");
    }
    list_cmd.arg("--list-types");

    let list_out = list_cmd
        .output()
        .context("failed to run `wl-paste --list-types` (is wl-clipboard installed?)")?;
    if !list_out.status.success() {
        let stderr = String::from_utf8_lossy(&list_out.stderr);
        bail!("wl-paste --list-types failed: {}", stderr.trim());
    }

    let mime_types: Vec<String> = String::from_utf8_lossy(&list_out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToString::to_string)
        .collect();
    check_clipboard_mime_types(&mime_types)?;

    let mut read_cmd = Command::new("wl-paste");
    if primary {
        read_cmd.arg("--primary");
    }
    read_cmd.arg("--no-newline");

    let out = read_cmd
        .output()
        .context("failed to run `wl-paste --no-newline`")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("wl-paste failed: {}", stderr.trim());
    }

    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn write_clipboard(text: &str, primary: bool) -> Result<()> {
    let mut cmd = Command::new("wl-copy");
    if primary {
        cmd.arg("--primary");
    }
    // Redirect stdout/stderr to null so wl-copy's forked Wayland selection server
    // does not inherit open pipes and block our wait().
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let mut child = cmd
        .spawn()
        .context("failed to run `wl-copy` (is wl-clipboard installed?)")?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .context("failed to write to wl-copy stdin")?;
    }

    let status = child.wait().context("failed waiting for wl-copy")?;
    if !status.success() {
        bail!("wl-copy exited with status {status}");
    }
    Ok(())
}

fn is_box_drawing_char(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{257F}' | '\u{2580}'..='\u{259F}')
}

fn is_vertical_gutter_char(c: char) -> bool {
    matches!(
        c,
        '│' | '┃' | '║' | '┆' | '┇' | '┊' | '┋' | '╎' | '╏' | '▏' | '▎' | '▍' | '▌'
    )
}

fn is_divider_or_frame_line(trimmed: &str) -> bool {
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.chars().all(|c| c.is_whitespace() || is_box_drawing_char(c)) {
        return true;
    }
    // ASCII horizontal rules like "---", "===", "___" (length >= 3 so "--" CLI flag is preserved)
    if trimmed.len() >= 3
        && trimmed
            .chars()
            .all(|c| matches!(c, '-' | '=' | '_' | '~' | '─' | '━' | '═'))
    {
        return true;
    }
    // Markdown fenced code block delimiters (e.g. ``` or ```bash)
    if let Some(rest) = trimmed.strip_prefix("```")
        && !rest.contains(char::is_whitespace)
    {
        return true;
    }
    false
}

/// Strip TUI box/gutter characters from the left and right edges of a single line,
/// returning `(leading_indent_after_gutter, trimmed_content)`.
fn clean_line_with_indent(raw_line: &str) -> (usize, String) {
    // Normalize NBSP (often emitted by TUI cell grids) to regular space.
    let normalized = raw_line.replace('\u{00A0}', " ");
    let mut s = normalized.trim_end();

    // Strip right-hand box border (e.g. "│ cmd │")
    if let Some(last) = s.chars().last()
        && is_vertical_gutter_char(last)
    {
        s = s[..s.len() - last.len_utf8()].trim_end();
    }

    // Strip left-hand box/gutter border (e.g. "  │ cmd" or "▎ cmd")
    let trimmed_start = s.trim_start();
    let after_gutter = if let Some(first) = trimmed_start.chars().next()
        && is_vertical_gutter_char(first)
    {
        &trimmed_start[first.len_utf8()..]
    } else {
        s
    };

    let indent = after_gutter.chars().take_while(|c| *c == ' ' || *c == '\t').count();
    (indent, after_gutter.trim().to_string())
}

fn is_shell_comment_line(trimmed: &str) -> bool {
    trimmed.starts_with('#') && !trimmed.starts_with("#!")
}

fn has_unclosed_delimiters(s: &str) -> bool {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut paren_depth: i32 = 0;
    let mut brace_depth: i32 = 0;

    for c in s.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' && !in_single {
            escaped = true;
            continue;
        }
        if c == '\'' && !in_double {
            in_single = !in_single;
            continue;
        }
        if c == '"' && !in_single {
            in_double = !in_double;
            continue;
        }
        if !in_single && !in_double {
            match c {
                '(' => paren_depth += 1,
                ')' => paren_depth = (paren_depth - 1).max(0),
                '{' => brace_depth += 1,
                '}' => brace_depth = (brace_depth - 1).max(0),
                _ => {}
            }
        }
    }

    in_single || in_double || paren_depth > 0 || brace_depth > 0
}

fn is_env_assignment(token: &str) -> bool {
    let Some((lhs, _)) = token.split_once('=') else {
        return false;
    };
    let mut chars = lhs.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn command_in_path(bin: &str) -> bool {
    if bin.is_empty() || bin.contains('/') {
        return false;
    }
    let Some(paths) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&paths).any(|dir| dir.join(bin).is_file())
}

const SHELL_BUILTINS_AND_KEYWORDS: &[&str] = &[
    "alias", "bg", "break", "builtin", "case", "cd", "command", "continue", "declare", "echo",
    "eval", "exec", "exit", "export", "fg", "for", "function", "if", "jobs", "kill", "local",
    "popd", "printf", "pushd", "pwd", "read", "readonly", "return", "set", "shift", "shopt",
    "source", "time", "trap", "type", "typeset", "ulimit", "umask", "unalias", "unset", "until",
    "wait", "while",
];

const COMMON_CLI_COMMANDS: &[&str] = &[
    "apt", "awk", "cargo", "cat", "chmod", "chown", "clipguard", "cp", "curl", "docker", "dnf",
    "env", "find", "gh", "git", "gnome-extensions", "go", "grep", "helm", "kubectl", "ln", "ls",
    "make", "mkdir", "mv", "nix", "npm", "npx", "pacman", "pip", "pnpm", "podman", "python",
    "python3", "rg", "rm", "rsync", "rustc", "rustup", "scp", "sed", "ssh", "sudo", "systemctl",
    "tar", "tee", "tmux", "touch", "uv", "wget", "wl-copy", "wl-paste", "zypper",
];

const STANDALONE_NO_ARG_COMMANDS: &[&str] = &[
    "clear", "exit", "ls", "pwd", "reset", "return", "whoami",
];

fn is_clause_separator_keyword(first_word: &str) -> bool {
    matches!(
        first_word,
        "then" | "do" | "else" | "elif" | "fi" | "done" | "esac"
    )
}

fn prev_expects_continuation_without_semicolon(prev: &str) -> bool {
    let trimmed = prev.trim_end();
    if matches!(
        trimmed.chars().last(),
        Some('|' | ';' | '&' | '(' | '{' | ',')
    ) {
        return true;
    }
    let last_word = trimmed.split_whitespace().last().unwrap_or("");
    matches!(last_word, "then" | "do" | "else" | "in" | "elif")
}

fn looks_like_new_command(next: &str) -> bool {
    let mut parts = next.split_whitespace();
    let Some(first) = parts.next() else {
        return false;
    };
    let has_args = parts.next().is_some();

    if is_env_assignment(first) {
        return true;
    }
    if first == "." && has_args {
        return true;
    }
    if STANDALONE_NO_ARG_COMMANDS.contains(&first) {
        return true;
    }
    if !has_args {
        return false;
    }

    SHELL_BUILTINS_AND_KEYWORDS.contains(&first)
        || COMMON_CLI_COMMANDS.contains(&first)
        || command_in_path(first)
}

fn should_join_without_space(prev: &str, next: &str) -> bool {
    let Some(prev_last) = prev.chars().last() else {
        return true;
    };
    let Some(next_first) = next.chars().next() else {
        return true;
    };

    let prev_last_token = prev.split_whitespace().last().unwrap_or("");
    let prev_ends_shell_op = matches!(prev_last, '|' | ';' | '>' | '<')
        || prev.ends_with("&&")
        || prev.ends_with("||");
    if prev_ends_shell_op {
        return false;
    }

    // Previous line ends with a URL/path/assignment/query separator
    if matches!(prev_last, '/' | '=' | '?' | '#' | '@' | '~') {
        return true;
    }

    // Single '&' inside a URL query string (not '&&' and not standalone background '&')
    if prev_last == '&' && !prev.ends_with("&&") && !prev.ends_with(" &") && prev_last_token.contains("://") {
        return true;
    }

    // Colon inside a URL, host:port, or image:tag
    if prev_last == ':'
        && (prev_last_token.contains("://")
            || prev_last_token.contains('/')
            || prev_last_token.contains('.'))
    {
        return true;
    }

    // Hyphenated flag/identifier broken across lines (e.g. "--copy-on-" + "select" or "my-long-" + "pkg"),
    // but NOT standalone "-" or "--"
    if prev_last == '-'
        && prev_last_token.len() >= 2
        && prev_last_token != "--"
        && next_first.is_ascii_alphanumeric()
    {
        return true;
    }

    // Next line continues a URL/path/extension/port (e.g. ".tar.gz", ":8080", "?foo=1", "&bar=2", "=val")
    if matches!(next_first, '?' | '&' | '=' | ':') && !next.starts_with("&&") {
        return true;
    }
    if next_first == '.'
        && next.len() > 1
        && !next.starts_with("./")
        && !next.starts_with("../")
        && prev_last.is_ascii_alphanumeric()
    {
        return true;
    }

    // Next line starts with '/' and previous token already looks like a path or URL
    if next_first == '/'
        && (prev_last_token.starts_with('/')
            || prev_last_token.starts_with("./")
            || prev_last_token.starts_with("../")
            || prev_last_token.starts_with("~/")
            || prev_last_token.contains("://"))
    {
        return true;
    }

    false
}

/// Unwrap TUI/terminal multi-line clipboard text into a clean single-line command/string.
pub fn unwrap_text(input: &str, mode: UnwrapMode) -> String {
    let normalized = input.replace("\r\n", "\n").replace(['\r', '\x0c'], "\n");

    let mut lines: Vec<(usize, String)> = Vec::new();
    for raw in normalized.split('\n') {
        let trimmed = raw.trim();
        if is_divider_or_frame_line(trimmed) {
            continue;
        }
        let (indent, cleaned) = clean_line_with_indent(raw);
        if cleaned.is_empty()
            || is_divider_or_frame_line(&cleaned)
            || is_shell_comment_line(&cleaned)
        {
            continue;
        }
        lines.push((indent, cleaned));
    }

    if lines.is_empty() {
        return String::new();
    }

    match mode {
        UnwrapMode::Tight => {
            let mut out = String::new();
            for (_, line) in lines {
                let piece = line.strip_suffix('\\').unwrap_or(&line).trim();
                out.push_str(piece);
            }
            out
        }
        UnwrapMode::Space => {
            let mut out = String::new();
            for (_, line) in lines {
                let piece = line.strip_suffix('\\').unwrap_or(&line).trim();
                if piece.is_empty() {
                    continue;
                }
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(piece);
            }
            out
        }
        UnwrapMode::Smart => {
            let mut out = String::new();
            let mut prev_had_backslash_no_space = false;
            let mut prev_had_backslash_with_space = false;
            let mut prev_indent: usize = 0;

            for (indent, line) in lines {
                let (piece, bs_with_space, bs_no_space) =
                    if let Some(before) = line.strip_suffix('\\') {
                        let had_space = before.chars().last().is_some_and(char::is_whitespace);
                        (before.trim_end(), had_space, !had_space)
                    } else {
                        (line.as_str(), false, false)
                    };

                if !out.is_empty() && !piece.is_empty() {
                    if prev_had_backslash_no_space {
                        // POSIX: `foo\` + newline + `bar` => `foobar`
                    } else if prev_had_backslash_with_space {
                        out.push(' ');
                    } else if should_join_without_space(&out, piece) {
                        // Broken URL, path, flag, or query string
                    } else {
                        let first_word = piece.split_whitespace().next().unwrap_or("");
                        let starts_continuation_punct = matches!(
                            piece.chars().next(),
                            Some('|' | '&' | ';' | '>' | '<' | '-' | ')' | '}' | ']')
                        );

                        let needs_semicolon = !has_unclosed_delimiters(&out)
                            && !prev_expects_continuation_without_semicolon(&out)
                            && !starts_continuation_punct
                            && (is_clause_separator_keyword(first_word)
                                || (indent <= prev_indent && looks_like_new_command(piece)));

                        if needs_semicolon {
                            out.push_str(" ; ");
                        } else {
                            out.push(' ');
                        }
                    }
                }

                out.push_str(piece);
                prev_had_backslash_with_space = bs_with_space;
                prev_had_backslash_no_space = bs_no_space;
                prev_indent = indent;
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwraps_tui_gutter_and_backslash_continuations() {
        let input = "\
            ╭────────────────────────────────────╮\n\
            │ kubectl --namespace prod \\         │\n\
            │                                    │\n\
            │   get pods --selector app=bee \\    │\n\
            │   -o wide                          │\n\
            ╰────────────────────────────────────╯\n";
        assert_eq!(
            unwrap_text(input, UnwrapMode::Smart),
            "kubectl --namespace prod get pods --selector app=bee -o wide"
        );
    }

    #[test]
    fn unwraps_page_breaks_and_dividers() {
        let input = "helm template my-release ./chart\n────────────\n\x0c| kubectl diff -f -\n";
        assert_eq!(
            unwrap_text(input, UnwrapMode::Smart),
            "helm template my-release ./chart | kubectl diff -f -"
        );
    }

    #[test]
    fn joins_broken_urls_and_flags_without_extra_spaces() {
        let input = "\
            curl -sS -X POST\n\
              https://api.example.com/v1/\n\
              items?limit=100&\n\
              offset=200\n\
              --copy-on-\n\
              select=both\n";
        assert_eq!(
            unwrap_text(input, UnwrapMode::Smart),
            "curl -sS -X POST https://api.example.com/v1/items?limit=100&offset=200 --copy-on-select=both"
        );
    }

    #[test]
    fn preserves_space_before_separate_path_argument() {
        let input = "cp foo.txt\n/tmp/bar.txt\n";
        assert_eq!(unwrap_text(input, UnwrapMode::Smart), "cp foo.txt /tmp/bar.txt");
    }

    #[test]
    fn joins_broken_absolute_path() {
        let input = "cat /home/user/projects\n/clipguard/src/main.rs\n";
        assert_eq!(
            unwrap_text(input, UnwrapMode::Smart),
            "cat /home/user/projects/clipguard/src/main.rs"
        );
    }

    #[test]
    fn preserves_double_dash_separator() {
        let input = "cargo test --all-targets\n--\n--nocapture\n";
        assert_eq!(
            unwrap_text(input, UnwrapMode::Smart),
            "cargo test --all-targets -- --nocapture"
        );
    }

    #[test]
    fn strips_markdown_code_fences() {
        let input = "```bash\ncargo install --path .\n```\n";
        assert_eq!(unwrap_text(input, UnwrapMode::Smart), "cargo install --path .");
    }

    #[test]
    fn tight_mode_joins_wrapped_token_or_url() {
        let input = "▎ https://example.com/very/long/to\n▎ ken/abc123def456\n";
        assert_eq!(
            unwrap_text(input, UnwrapMode::Tight),
            "https://example.com/very/long/token/abc123def456"
        );
    }

    #[test]
    fn space_mode_joins_with_single_spaces() {
        let input = "echo hello\nworld\n";
        assert_eq!(unwrap_text(input, UnwrapMode::Space), "echo hello world");
    }

    #[test]
    fn posix_backslash_without_space_joins_tight() {
        let input = "echo foo\\\nbar\n";
        assert_eq!(unwrap_text(input, UnwrapMode::Smart), "echo foobar");
    }

    #[test]
    fn refuses_secret_mime_types() {
        let mimes = vec![
            "text/plain".to_string(),
            "x-kde-passwordManagerHint".to_string(),
        ];
        let err = check_clipboard_mime_types(&mimes).unwrap_err();
        assert!(err.to_string().contains("secret"));
    }

    #[test]
    fn refuses_non_text_mime_types() {
        let mimes = vec!["image/png".to_string()];
        let err = check_clipboard_mime_types(&mimes).unwrap_err();
        assert!(err.to_string().contains("does not contain text"));
    }

    #[test]
    fn detects_heredocs_and_shebangs_for_script_preservation() {
        assert!(looks_like_intentional_multiline_script(
            "cat <<'EOF' > /tmp/a\nhello\nEOF\n"
        ));
        assert!(looks_like_intentional_multiline_script(
            "#!/usr/bin/env bash\necho hi\n"
        ));
        assert!(!looks_like_intentional_multiline_script(
            "grep foo <<< 'hello world'\n"
        ));
        assert!(!looks_like_intentional_multiline_script(
            "kubectl get pods \\\n  -n prod\n"
        ));
    }

    #[test]
    fn joins_separate_commands_with_semicolon() {
        let input = "cargo install --path .\nclipguard install --shell\n";
        assert_eq!(
            unwrap_text(input, UnwrapMode::Smart),
            "cargo install --path . ; clipguard install --shell"
        );
    }

    #[test]
    fn drops_shell_comments_and_joins_commands() {
        let input = "# Build and install\ncargo install --path .\n# Reload shell\nsource ~/.bashrc\n";
        assert_eq!(
            unwrap_text(input, UnwrapMode::Smart),
            "cargo install --path . ; source ~/.bashrc"
        );
    }

    #[test]
    fn formats_shell_loop_as_valid_one_liner() {
        let input = "for f in a b c\ndo\n  echo \"$f\"\ndone\n";
        assert_eq!(
            unwrap_text(input, UnwrapMode::Smart),
            "for f in a b c ; do echo \"$f\" ; done"
        );
    }

    #[test]
    fn does_not_insert_semicolon_inside_unclosed_quotes_or_indented_wrap() {
        let input = "echo \"hello\ngit status\"\n";
        assert_eq!(
            unwrap_text(input, UnwrapMode::Smart),
            "echo \"hello git status\""
        );
    }

    #[test]
    fn joins_long_command_followed_by_second_command_with_semicolon() {
        let input = "python3 /home/user/.cache/sessions/7447890e-f1e5-46c9-ba16-13ce33936551/scratch/migrate_policy.py\nclipguard status --json\n";
        assert_eq!(
            unwrap_text(input, UnwrapMode::Smart),
            "python3 /home/user/.cache/sessions/7447890e-f1e5-46c9-ba16-13ce33936551/scratch/migrate_policy.py ; clipguard status --json"
        );
    }
}
