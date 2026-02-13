use std::collections::{HashMap, HashSet};

use anyhow::{bail, Context, Result};
use regex::Regex;
use reqwest::header::{ACCEPT, AUTHORIZATION, USER_AGENT};
use reqwest::Client;
use serde::Deserialize;

use crate::models::{DroppedComment, InlineComment, PRInfo, PrSummary, ValidComment};

pub struct GitHubClient {
    client: Client,
    token: String,
}

#[derive(Deserialize)]
struct PrResponse {
    html_url: String,
    title: String,
    user: PrUser,
    body: Option<String>,
    head: PrRef,
    base: PrRef,
    additions: u64,
    deletions: u64,
    changed_files: u64,
}

#[derive(Deserialize)]
struct PrUser {
    login: String,
}

#[derive(Deserialize)]
struct PrRef {
    sha: String,
    #[serde(rename = "ref")]
    ref_name: String,
}

#[derive(Deserialize)]
struct PrFile {
    filename: String,
    patch: Option<String>,
}

/// Get a GitHub token from `gh auth token`.
pub fn get_gh_token() -> Result<String> {
    let output = std::process::Command::new("gh")
        .args(["auth", "token"])
        .output()
        .context("failed to run `gh auth token` — is gh installed?")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("gh auth token failed: {}", stderr.trim());
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

impl GitHubClient {
    pub fn new(token: String) -> Self {
        Self {
            client: Client::new(),
            token,
        }
    }

    fn api_url(&self, path: &str) -> String {
        format!("https://api.github.com{path}")
    }

    pub async fn get_authenticated_user(&self) -> Result<String> {
        let url = self.api_url("/user");
        let resp = self
            .client
            .get(&url)
            .header(AUTHORIZATION, format!("token {}", self.token))
            .header(USER_AGENT, "review-cli")
            .header(ACCEPT, "application/vnd.github.v3+json")
            .send()
            .await
            .context("failed to fetch authenticated user")?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("GitHub API error fetching user ({status}): {body}");
        }

        #[derive(Deserialize)]
        struct UserResponse {
            login: String,
        }

        let user: UserResponse = resp
            .json()
            .await
            .context("failed to parse user response")?;
        Ok(user.login)
    }

    pub async fn fetch_review_requests(&self, username: &str) -> Result<Vec<PrSummary>> {
        let query = format!("type:pr+state:open+review-requested:{username}");
        let url = self.api_url(&format!(
            "/search/issues?q={query}&sort=updated&order=desc"
        ));
        let resp = self
            .client
            .get(&url)
            .header(AUTHORIZATION, format!("token {}", self.token))
            .header(USER_AGENT, "review-cli")
            .header(ACCEPT, "application/vnd.github.v3+json")
            .send()
            .await
            .context("failed to search review requests")?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("GitHub API error searching PRs ({status}): {body}");
        }

        #[derive(Deserialize)]
        struct SearchResponse {
            items: Vec<SearchItem>,
        }

        #[derive(Deserialize)]
        struct SearchItem {
            number: u64,
            title: String,
            user: PrUser,
            html_url: String,
            repository_url: String,
            updated_at: String,
        }

        let search: SearchResponse = resp
            .json()
            .await
            .context("failed to parse search response")?;

        let repo_re = Regex::new(r"repos/([^/]+)/([^/]+)$").unwrap();

        let mut summaries = Vec::new();
        for item in search.items {
            if let Some(caps) = repo_re.captures(&item.repository_url) {
                summaries.push(PrSummary {
                    owner: caps[1].to_string(),
                    repo: caps[2].to_string(),
                    number: item.number,
                    title: item.title,
                    author: item.user.login,
                    url: item.html_url,
                    updated_at: item.updated_at,
                });
            }
        }

        Ok(summaries)
    }

    pub async fn fetch_pr(&self, owner: &str, repo: &str, number: u64) -> Result<PRInfo> {
        let url = self.api_url(&format!("/repos/{owner}/{repo}/pulls/{number}"));
        let resp = self
            .client
            .get(&url)
            .header(AUTHORIZATION, format!("token {}", self.token))
            .header(USER_AGENT, "review-cli")
            .header(ACCEPT, "application/vnd.github.v3+json")
            .send()
            .await
            .context("failed to fetch PR")?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("GitHub API error ({status}): {body}");
        }

        let pr: PrResponse = resp.json().await.context("failed to parse PR response")?;

        Ok(PRInfo {
            owner: owner.to_string(),
            repo: repo.to_string(),
            number,
            url: pr.html_url,
            title: pr.title,
            author: pr.user.login,
            description: pr.body.unwrap_or_default(),
            head_sha: pr.head.sha,
            base_branch: pr.base.ref_name,
            head_branch: pr.head.ref_name,
            additions: pr.additions,
            deletions: pr.deletions,
            changed_files: pr.changed_files,
        })
    }

    pub async fn fetch_pr_diff(&self, owner: &str, repo: &str, number: u64) -> Result<String> {
        let url = self.api_url(&format!("/repos/{owner}/{repo}/pulls/{number}"));
        let resp = self
            .client
            .get(&url)
            .header(AUTHORIZATION, format!("token {}", self.token))
            .header(USER_AGENT, "review-cli")
            .header(ACCEPT, "application/vnd.github.v3.diff")
            .send()
            .await
            .context("failed to fetch PR diff")?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("GitHub API error fetching diff ({status}): {body}");
        }

        resp.text().await.context("failed to read diff body")
    }

    /// Fetch file patches from the PR files endpoint (paginated).
    async fn fetch_pr_file_patches(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
    ) -> Result<HashMap<String, String>> {
        let mut patches = HashMap::new();
        let mut page = 1u32;

        loop {
            let url = self.api_url(&format!(
                "/repos/{owner}/{repo}/pulls/{number}/files?per_page=100&page={page}"
            ));
            let resp = self
                .client
                .get(&url)
                .header(AUTHORIZATION, format!("token {}", self.token))
                .header(USER_AGENT, "review-cli")
                .header(ACCEPT, "application/vnd.github.v3+json")
                .send()
                .await
                .context("failed to fetch PR files")?;

            if !resp.status().is_success() {
                let status = resp.status();
                let body = resp.text().await.unwrap_or_default();
                bail!("GitHub API error fetching files ({status}): {body}");
            }

            let has_next = resp
                .headers()
                .get("link")
                .and_then(|v| v.to_str().ok())
                .map(|v| v.contains("rel=\"next\""))
                .unwrap_or(false);

            let files: Vec<PrFile> = resp.json().await.context("failed to parse PR files")?;
            let count = files.len();

            for f in files {
                if let Some(patch) = f.patch {
                    patches.insert(f.filename, patch);
                }
            }

            if has_next || count == 100 {
                page += 1;
            } else {
                break;
            }
        }

        Ok(patches)
    }

    /// Parse a unified diff patch and return valid new-file line numbers.
    fn extract_valid_diff_lines(patch: &str) -> HashSet<u64> {
        let mut valid_lines = HashSet::new();
        let mut new_line_number: Option<u64> = None;
        let hunk_re = Regex::new(r"\+([0-9]+)(?:,([0-9]+))?").unwrap();

        for raw_line in patch.lines() {
            if raw_line.starts_with("@@") {
                if let Some(caps) = hunk_re.captures(raw_line) {
                    new_line_number = caps[1].parse().ok();
                } else {
                    new_line_number = None;
                }
                continue;
            }

            let Some(num) = new_line_number else {
                continue;
            };

            if raw_line.starts_with('+') || raw_line.starts_with(' ') {
                valid_lines.insert(num);
                new_line_number = Some(num + 1);
            } else if raw_line.starts_with('-') {
                // Removed lines don't advance the new file line counter.
            }
        }

        valid_lines
    }

    /// Validate inline comments against the PR diff.
    /// Returns (valid_comments, dropped_comments).
    pub async fn validate_inline_comments(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
        comments: &[InlineComment],
    ) -> Result<(Vec<ValidComment>, Vec<DroppedComment>)> {
        if comments.is_empty() {
            return Ok((vec![], vec![]));
        }

        let patches = self.fetch_pr_file_patches(owner, repo, number).await?;

        let mut line_map: HashMap<&str, HashSet<u64>> = HashMap::new();
        for (filename, patch) in &patches {
            line_map.insert(filename.as_str(), Self::extract_valid_diff_lines(patch));
        }

        let mut valid = Vec::new();
        let mut dropped = Vec::new();

        for comment in comments {
            if comment.file.is_empty() {
                dropped.push(DroppedComment {
                    comment: comment.clone(),
                    reason: "missing file path".to_string(),
                });
                continue;
            }

            let valid_lines = line_map.get(comment.file.as_str());
            if let Some(lines) = valid_lines {
                if lines.contains(&comment.line) {
                    valid.push(ValidComment {
                        path: comment.file.clone(),
                        line: comment.line,
                        body: comment.message.clone(),
                    });
                } else {
                    let range = if lines.is_empty() {
                        "empty".to_string()
                    } else {
                        let min = lines.iter().min().unwrap();
                        let max = lines.iter().max().unwrap();
                        format!("{min}-{max}, {n} valid lines", n = lines.len())
                    };
                    dropped.push(DroppedComment {
                        comment: comment.clone(),
                        reason: format!(
                            "line {} not in diff (valid range: {range})",
                            comment.line
                        ),
                    });
                }
            } else {
                dropped.push(DroppedComment {
                    comment: comment.clone(),
                    reason: "file not found in diff".to_string(),
                });
            }
        }

        Ok((valid, dropped))
    }

    /// Submit a review to a PR.
    /// `event` should be "APPROVE", "REQUEST_CHANGES", or "COMMENT".
    pub async fn submit_review(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
        event: &str,
        body: Option<&str>,
        inline_comments: &[ValidComment],
    ) -> Result<()> {
        let url = self.api_url(&format!("/repos/{owner}/{repo}/pulls/{number}/reviews"));

        let mut payload = serde_json::json!({ "event": event });

        if let Some(b) = body {
            payload["body"] = serde_json::Value::String(b.to_string());
        }

        if !inline_comments.is_empty() {
            let comments_json: Vec<serde_json::Value> = inline_comments
                .iter()
                .map(|c| {
                    serde_json::json!({
                        "path": c.path,
                        "line": c.line,
                        "side": "RIGHT",
                        "body": c.body,
                    })
                })
                .collect();
            payload["comments"] = serde_json::Value::Array(comments_json);
        }

        let resp = self
            .client
            .post(&url)
            .header(AUTHORIZATION, format!("token {}", self.token))
            .header(USER_AGENT, "review-cli")
            .header(ACCEPT, "application/vnd.github.v3+json")
            .json(&payload)
            .send()
            .await
            .context("failed to submit review")?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            bail!("GitHub API error submitting review ({status}): {body}");
        }

        Ok(())
    }
}
