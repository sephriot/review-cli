use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewAction {
    ApproveWithComment,
    ApproveWithoutComment,
    RequestChanges,
    RequiresHumanReview,
}

impl fmt::Display for ReviewAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReviewAction::ApproveWithComment => write!(f, "Approve (with comment)"),
            ReviewAction::ApproveWithoutComment => write!(f, "Approve (no comment)"),
            ReviewAction::RequestChanges => write!(f, "Request Changes"),
            ReviewAction::RequiresHumanReview => write!(f, "Requires Human Review"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PRInfo {
    pub owner: String,
    pub repo: String,
    pub number: u64,
    pub url: String,
    pub title: String,
    pub author: String,
    pub description: String,
    pub head_sha: String,
    pub base_branch: String,
    pub head_branch: String,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InlineComment {
    pub file: String,
    pub line: u64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewResult {
    pub action: ReviewAction,
    pub comment: Option<String>,
    pub summary: Option<String>,
    pub reason: Option<String>,
    pub comments: Vec<InlineComment>,
}

/// A validated inline comment ready for the GitHub API.
#[derive(Debug, Clone)]
pub struct ValidComment {
    pub path: String,
    pub line: u64,
    pub body: String,
}

/// An inline comment that was dropped during validation.
#[derive(Debug, Clone)]
pub struct DroppedComment {
    pub comment: InlineComment,
    pub reason: String,
}

/// Lightweight PR info for the interactive selection list.
#[allow(dead_code)]
pub struct PrSummary {
    pub owner: String,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub author: String,
    pub url: String,
    pub updated_at: String,
}
