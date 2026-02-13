use std::path::Path;

use anyhow::{bail, Context, Result};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::models::{PRInfo, ReviewResult};

/// Build the full prompt to send to Claude.
pub fn build_prompt(pr: &PRInfo, diff: &str, prompt_template: &str) -> String {
    format!(
        "Please review this GitHub pull request.\n\n\
         ## PR Metadata\n\
         - **URL**: {url}\n\
         - **Title**: {title}\n\
         - **Author**: {author}\n\
         - **Repository**: {owner}/{repo}\n\
         - **Branch**: {head} → {base}\n\
         - **Changes**: +{add} -{del} across {files} files\n\n\
         ## PR Description\n\
         {desc}\n\n\
         ## Full Diff\n\
         ```diff\n\
         {diff}\n\
         ```\n\n\
         {prompt_template}\n\n\
         **CRITICAL REMINDER**: Respond with ONLY the JSON object. No additional text, analysis, or explanation.",
        url = pr.url,
        title = pr.title,
        author = pr.author,
        owner = pr.owner,
        repo = pr.repo,
        head = pr.head_branch,
        base = pr.base_branch,
        add = pr.additions,
        del = pr.deletions,
        files = pr.changed_files,
        desc = if pr.description.is_empty() {
            "(no description)".to_string()
        } else {
            pr.description.clone()
        },
    )
}

/// Run `claude --print` with the given prompt via stdin, streaming output to stderr
/// for user visibility, and returning the full captured output.
pub async fn run_claude(prompt: &str, timeout_secs: u64, verbose: bool) -> Result<String> {
    let mut child = Command::new("claude")
        .args(["--print"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("failed to spawn `claude --print` — is claude CLI installed?")?;

    // Write prompt to stdin
    {
        use tokio::io::AsyncWriteExt;
        let mut stdin = child.stdin.take().context("failed to open stdin")?;
        stdin
            .write_all(prompt.as_bytes())
            .await
            .context("failed to write prompt")?;
        stdin.shutdown().await.context("failed to close stdin")?;
    }

    let stdout = child.stdout.take().context("failed to open stdout")?;
    let stderr = child.stderr.take().context("failed to open stderr")?;

    let stdout_handle = tokio::spawn(async move {
        let mut reader = BufReader::new(stdout);
        let mut lines = Vec::new();
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) => break,
                Ok(_) => {
                    if verbose {
                        eprint!("{line}");
                    }
                    lines.push(line.clone());
                }
                Err(e) => {
                    eprintln!("error reading stdout: {e}");
                    break;
                }
            }
        }
        lines
    });

    let stderr_handle = tokio::spawn(async move {
        let mut reader = BufReader::new(stderr);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) => break,
                Ok(_) => {
                    if verbose {
                        eprint!("{line}");
                    }
                }
                Err(e) => {
                    eprintln!("error reading stderr: {e}");
                    break;
                }
            }
        }
    });

    let timeout_result = tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        child.wait(),
    )
    .await;

    let status = match timeout_result {
        Ok(result) => result.context("failed to wait on claude process")?,
        Err(_) => {
            child.kill().await.ok();
            bail!("claude --print timed out after {timeout_secs}s");
        }
    };

    let lines = stdout_handle.await.context("stdout reader panicked")?;
    stderr_handle.await.context("stderr reader panicked")?;

    if !status.success() {
        bail!("claude --print exited with status {status}");
    }

    Ok(lines.join(""))
}

/// Parse Claude's output into a ReviewResult, using multiple strategies.
pub fn parse_review_output(raw: &str) -> Result<ReviewResult> {
    let cleaned = strip_markdown_fences(raw);

    // Strategy 1: parse entire cleaned output as JSON
    if let Ok(result) = serde_json::from_str::<ReviewResult>(cleaned.trim()) {
        return Ok(result);
    }

    // Strategy 2: extract JSON objects by matching braces
    for candidate in extract_json_objects(&cleaned) {
        if let Ok(result) = serde_json::from_str::<ReviewResult>(&candidate) {
            return Ok(result);
        }
    }

    // Strategy 3: line-by-line for single-line JSON
    for line in cleaned.lines() {
        let line = line.trim();
        if line.starts_with('{') && line.ends_with('}') {
            if let Ok(result) = serde_json::from_str::<ReviewResult>(line) {
                return Ok(result);
            }
        }
    }

    bail!(
        "Could not parse Claude output as JSON (output length: {} chars)",
        raw.len()
    );
}

/// Strip markdown code fences if present.
fn strip_markdown_fences(text: &str) -> String {
    let fence_re = regex::Regex::new(r"```(?:json)?\s*\n([\s\S]*?)\n```").unwrap();
    if let Some(caps) = fence_re.captures(text) {
        return caps[1].to_string();
    }
    text.to_string()
}

/// Extract complete JSON objects from text by matching braces,
/// handling nesting and string escaping.
fn extract_json_objects(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut candidates = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '{' {
            let start = i;
            let mut brace_count = 0i64;
            let mut in_string = false;
            let mut escape_next = false;
            let mut j = i;

            while j < chars.len() {
                let ch = chars[j];

                if escape_next {
                    escape_next = false;
                    j += 1;
                    continue;
                }

                if ch == '\\' {
                    escape_next = true;
                    j += 1;
                    continue;
                }

                if ch == '"' {
                    in_string = !in_string;
                } else if !in_string {
                    if ch == '{' {
                        brace_count += 1;
                    } else if ch == '}' {
                        brace_count -= 1;
                        if brace_count == 0 {
                            let s: String = chars[start..=j].iter().collect();
                            candidates.push(s);
                            i = j + 1;
                            break;
                        }
                    }
                }

                j += 1;
            }

            if brace_count != 0 {
                i += 1;
            }
        } else {
            i += 1;
        }
    }

    candidates
}

/// Load a prompt template from a file, falling back to the embedded default.
pub fn load_prompt_template(prompt_path: Option<&Path>) -> Result<String> {
    match prompt_path {
        Some(path) => {
            std::fs::read_to_string(path).with_context(|| format!("failed to read prompt file: {}", path.display()))
        }
        None => {
            // Look for the default prompt relative to the executable
            let exe_dir = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|p| p.to_path_buf()));

            // Try paths relative to exe, then relative to cwd
            let candidates = [
                exe_dir
                    .as_ref()
                    .map(|d| d.join("../prompts/default_review_prompt.md")),
                exe_dir
                    .as_ref()
                    .map(|d| d.join("../../prompts/default_review_prompt.md")),
                Some(std::path::PathBuf::from("prompts/default_review_prompt.md")),
            ];

            for candidate in candidates.iter().flatten() {
                if candidate.exists() {
                    return std::fs::read_to_string(candidate)
                        .with_context(|| format!("failed to read {}", candidate.display()));
                }
            }

            // Embedded fallback
            Ok(include_str!("../prompts/default_review_prompt.md").to_string())
        }
    }
}
