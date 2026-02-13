use anyhow::{bail, Context, Result};
use regex::Regex;

/// Parse a PR reference into (owner, repo, number).
///
/// Supported formats:
/// - Full URL: https://github.com/owner/repo/pull/123
/// - Shorthand: owner/repo#123
/// - Bare number: 123 (infers owner/repo from `gh repo view`)
pub fn parse_pr_ref(pr_ref: &str) -> Result<(String, String, u64)> {
    // Strategy 1: GitHub URL
    let url_re = Regex::new(r"https?://github\.com/([^/]+)/([^/]+)/pull/(\d+)").unwrap();
    if let Some(caps) = url_re.captures(pr_ref) {
        let owner = caps[1].to_string();
        let repo = caps[2].to_string();
        let number: u64 = caps[3].parse().context("invalid PR number in URL")?;
        return Ok((owner, repo, number));
    }

    // Strategy 2: owner/repo#number
    let short_re = Regex::new(r"^([^/]+)/([^#]+)#(\d+)$").unwrap();
    if let Some(caps) = short_re.captures(pr_ref) {
        let owner = caps[1].to_string();
        let repo = caps[2].to_string();
        let number: u64 = caps[3].parse().context("invalid PR number in shorthand")?;
        return Ok((owner, repo, number));
    }

    // Strategy 3: bare number — infer repo from gh CLI
    if let Ok(number) = pr_ref.parse::<u64>() {
        let (owner, repo) = infer_repo_from_gh()?;
        return Ok((owner, repo, number));
    }

    bail!(
        "Cannot parse PR reference: {pr_ref}\n\
         Expected formats: https://github.com/owner/repo/pull/123, owner/repo#123, or 123"
    );
}

fn infer_repo_from_gh() -> Result<(String, String)> {
    let output = std::process::Command::new("gh")
        .args(["repo", "view", "--json", "nameWithOwner", "-q", ".nameWithOwner"])
        .output()
        .context("failed to run `gh repo view` — is gh installed?")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "gh repo view failed (are you in a git repo?): {}",
            stderr.trim()
        );
    }

    let name_with_owner = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let parts: Vec<&str> = name_with_owner.splitn(2, '/').collect();
    if parts.len() != 2 {
        bail!("unexpected gh output: {name_with_owner}");
    }

    Ok((parts[0].to_string(), parts[1].to_string()))
}
