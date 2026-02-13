use std::io::{self, Write};

use anyhow::Result;
use colored::Colorize;

use crate::models::{InlineComment, PRInfo, PrSummary, ReviewAction, ReviewResult, ValidComment};

/// Interactively select a PR from a list of pending review requests.
/// Returns the index of the chosen PR.
pub fn select_pr(prs: &[PrSummary]) -> Result<usize> {
    let items: Vec<String> = prs
        .iter()
        .map(|pr| {
            format!(
                "{}/{}#{} — \"{}\" by {}",
                pr.owner, pr.repo, pr.number, pr.title, pr.author
            )
        })
        .collect();

    dialoguer::Select::with_theme(&dialoguer::theme::ColorfulTheme::default())
        .with_prompt("Select a PR to review")
        .items(&items)
        .default(0)
        .interact()
        .map_err(|e| anyhow::anyhow!(e))
}

/// Display the review summary after Claude finishes.
pub fn display_review_summary(pr: &PRInfo, result: &ReviewResult) {
    println!();
    println!("{}", "=== Review Summary ===".bold());
    println!(
        "  PR:     {} ({})",
        pr.title.bold(),
        pr.url.dimmed()
    );
    println!("  Author: {}", pr.author);
    println!(
        "  Action: {}",
        format_action_colored(&result.action)
    );

    if let Some(comment) = &result.comment {
        println!();
        println!("{}", "  Comment:".bold());
        for line in comment.lines() {
            println!("    {line}");
        }
    }

    if let Some(summary) = &result.summary {
        println!();
        println!("{}", "  Summary:".bold());
        for line in summary.lines() {
            println!("    {line}");
        }
    }

    if let Some(reason) = &result.reason {
        println!();
        println!("{}", "  Reason:".bold());
        for line in reason.lines() {
            println!("    {line}");
        }
    }

    if !result.comments.is_empty() {
        println!();
        println!(
            "  Inline comments: {}",
            result.comments.len().to_string().bold()
        );
    }
    println!();
}

fn format_action_colored(action: &ReviewAction) -> String {
    match action {
        ReviewAction::ApproveWithComment | ReviewAction::ApproveWithoutComment => {
            action.to_string().green().bold().to_string()
        }
        ReviewAction::RequestChanges => action.to_string().red().bold().to_string(),
        ReviewAction::RequiresHumanReview => action.to_string().yellow().bold().to_string(),
    }
}

/// Interactively confirm each inline comment.
/// Returns the filtered list of comments the user wants to post.
pub fn confirm_inline_comments(comments: &[InlineComment]) -> Vec<InlineComment> {
    if comments.is_empty() {
        return vec![];
    }

    println!(
        "{} ({} total)",
        "=== Inline Comments ===".bold(),
        comments.len()
    );

    let mut confirmed = Vec::new();
    let mut i = 0;

    while i < comments.len() {
        let c = &comments[i];
        println!();
        println!(
            "  [{}/{}] {}:{}",
            i + 1,
            comments.len(),
            c.file.cyan(),
            c.line.to_string().yellow()
        );
        for line in c.message.lines() {
            println!("    {line}");
        }

        print!(
            "  {}",
            "[P]ost / [S]kip / [E]dit / post [A]ll / skip a[L]l: "
                .dimmed()
        );
        io::stdout().flush().ok();

        let choice = read_single_char();
        println!();

        match choice {
            'p' | 'P' | '\n' => {
                confirmed.push(c.clone());
                i += 1;
            }
            's' | 'S' => {
                i += 1;
            }
            'e' | 'E' => {
                if let Some(edited) = edit_comment(c) {
                    confirmed.push(edited);
                } else {
                    confirmed.push(c.clone());
                }
                i += 1;
            }
            'a' | 'A' => {
                // Post all remaining
                confirmed.push(c.clone());
                for remaining in &comments[i + 1..] {
                    confirmed.push(remaining.clone());
                }
                break;
            }
            'l' | 'L' => {
                // Skip all remaining
                break;
            }
            _ => {
                println!("  Invalid choice, try again.");
                continue;
            }
        }
    }

    println!(
        "  {} of {} inline comments selected.",
        confirmed.len().to_string().bold(),
        comments.len()
    );

    confirmed
}

fn read_single_char() -> char {
    let mut input = String::new();
    io::stdin().read_line(&mut input).ok();
    input.trim().chars().next().unwrap_or('\n')
}

fn edit_comment(comment: &InlineComment) -> Option<InlineComment> {
    // Try using $EDITOR, fall back to inline editing
    let editor = std::env::var("EDITOR").unwrap_or_default();
    if !editor.is_empty() {
        let tmp = std::env::temp_dir().join("review_comment_edit.md");
        if std::fs::write(&tmp, &comment.message).is_ok() {
            let status = std::process::Command::new(&editor)
                .arg(&tmp)
                .status()
                .ok();
            if let Some(s) = status {
                if s.success() {
                    if let Ok(new_msg) = std::fs::read_to_string(&tmp) {
                        let new_msg = new_msg.trim().to_string();
                        if !new_msg.is_empty() {
                            std::fs::remove_file(&tmp).ok();
                            return Some(InlineComment {
                                file: comment.file.clone(),
                                line: comment.line,
                                message: new_msg,
                            });
                        }
                    }
                }
            }
            std::fs::remove_file(&tmp).ok();
        }
    }

    // Fallback: inline multi-line edit
    println!("    Enter new message (empty line to finish):");
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        io::stdin().read_line(&mut line).ok();
        let trimmed = line.trim_end_matches('\n').trim_end_matches('\r');
        if trimmed.is_empty() && !lines.is_empty() {
            break;
        }
        if trimmed.is_empty() && lines.is_empty() {
            return None; // Cancelled
        }
        lines.push(trimmed.to_string());
    }

    let new_msg = lines.join("\n");
    Some(InlineComment {
        file: comment.file.clone(),
        line: comment.line,
        message: new_msg,
    })
}

/// Let the user choose a review action (or skip).
/// Returns None for skip, or Some((github_event, body)).
pub fn choose_review_action(
    recommended: &ReviewAction,
    result: &ReviewResult,
) -> Option<(String, Option<String>)> {
    println!("{}", "=== Choose Review Action ===".bold());
    println!(
        "  Claude recommends: {}",
        format_action_colored(recommended)
    );
    println!();

    let options = [
        "Approve",
        "Approve with comment",
        "Request changes",
        "Comment only",
        "Skip (don't submit)",
    ];

    let default = match recommended {
        ReviewAction::ApproveWithoutComment => 0,
        ReviewAction::ApproveWithComment => 1,
        ReviewAction::RequestChanges => 2,
        ReviewAction::RequiresHumanReview => 4,
    };

    for (i, opt) in options.iter().enumerate() {
        let marker = if i == default { " (default)" } else { "" };
        println!("  {}: {opt}{marker}", i + 1);
    }

    print!("  Choice [{}]: ", default + 1);
    io::stdout().flush().ok();

    let mut input = String::new();
    io::stdin().read_line(&mut input).ok();
    let input = input.trim();

    let choice = if input.is_empty() {
        default
    } else {
        match input.parse::<usize>() {
            Ok(n) if (1..=5).contains(&n) => n - 1,
            _ => {
                println!("  Invalid choice, using default.");
                default
            }
        }
    };

    match choice {
        0 => Some(("APPROVE".to_string(), None)),
        1 => {
            let body = pick_body(result.comment.as_deref(), "approval comment");
            Some(("APPROVE".to_string(), body))
        }
        2 => {
            let body = pick_body(result.summary.as_deref(), "change request summary");
            Some(("REQUEST_CHANGES".to_string(), body))
        }
        3 => {
            let body = pick_body(
                result
                    .comment
                    .as_deref()
                    .or(result.summary.as_deref()),
                "review comment",
            );
            Some(("COMMENT".to_string(), body))
        }
        4 => None,
        _ => unreachable!(),
    }
}

fn pick_body(suggested: Option<&str>, label: &str) -> Option<String> {
    let Some(text) = suggested else {
        println!("  No suggested {label}.");
        print!("  Enter {label} (or press Enter to skip): ");
        io::stdout().flush().ok();
        let mut input = String::new();
        io::stdin().read_line(&mut input).ok();
        let input = input.trim().to_string();
        return if input.is_empty() { None } else { Some(input) };
    };

    println!();
    println!("  Suggested {label}:");
    for line in text.lines() {
        println!("    {line}");
    }
    println!();
    print!("  [K]eep / [E]dit / [D]rop: ");
    io::stdout().flush().ok();

    let choice = read_single_char();

    match choice {
        'k' | 'K' | '\n' => Some(text.to_string()),
        'e' | 'E' => {
            let editor = std::env::var("EDITOR").unwrap_or_default();
            if !editor.is_empty() {
                let tmp = std::env::temp_dir().join("review_body_edit.md");
                if std::fs::write(&tmp, text).is_ok() {
                    let status = std::process::Command::new(&editor).arg(&tmp).status().ok();
                    if let Some(s) = status {
                        if s.success() {
                            if let Ok(new_text) = std::fs::read_to_string(&tmp) {
                                std::fs::remove_file(&tmp).ok();
                                let new_text = new_text.trim().to_string();
                                if !new_text.is_empty() {
                                    return Some(new_text);
                                }
                            }
                        }
                    }
                    std::fs::remove_file(&tmp).ok();
                }
            }
            // Fallback
            println!("    Enter new text (empty line to finish):");
            let mut lines = Vec::new();
            loop {
                let mut line = String::new();
                io::stdin().read_line(&mut line).ok();
                let trimmed = line.trim_end_matches('\n').trim_end_matches('\r');
                if trimmed.is_empty() && !lines.is_empty() {
                    break;
                }
                if trimmed.is_empty() && lines.is_empty() {
                    return Some(text.to_string()); // Keep original if nothing entered
                }
                lines.push(trimmed.to_string());
            }
            Some(lines.join("\n"))
        }
        'd' | 'D' => None,
        _ => Some(text.to_string()),
    }
}

/// Display a full summary of what will be posted and ask for final confirmation.
pub fn display_final_summary_and_confirm(
    event: &str,
    body: &Option<String>,
    inline_comments: &[ValidComment],
    pr: &PRInfo,
) -> bool {
    println!();
    println!("{}", "=== Final Review Summary ===".bold());
    println!(
        "  Target: {}/{}#{}",
        pr.owner.bold(),
        pr.repo.bold(),
        pr.number
    );

    let action_display = match event {
        "APPROVE" => "APPROVE".green().bold().to_string(),
        "REQUEST_CHANGES" => "REQUEST_CHANGES".red().bold().to_string(),
        "COMMENT" => "COMMENT".blue().bold().to_string(),
        other => other.to_string(),
    };
    println!("  Action: {action_display}");

    if let Some(b) = body {
        println!();
        println!("  {}", "Review body:".bold());
        for line in b.lines() {
            println!("    {line}");
        }
    }

    if !inline_comments.is_empty() {
        println!();
        println!(
            "  {} ({}):",
            "Inline comments".bold(),
            inline_comments.len()
        );
        for c in inline_comments {
            println!(
                "    {}:{} — {}",
                c.path.cyan(),
                c.line.to_string().yellow(),
                truncate(&c.body, 80)
            );
        }
    }

    println!();
    print!(
        "  {} ",
        "Submit this review? [Y/n]:".bold()
    );
    io::stdout().flush().ok();

    let choice = read_single_char();
    !matches!(choice, 'n' | 'N')
}

fn truncate(s: &str, max: usize) -> String {
    let first_line = s.lines().next().unwrap_or(s);
    if first_line.len() > max {
        format!("{}...", &first_line[..max - 3])
    } else if s.lines().count() > 1 {
        format!("{first_line} ...")
    } else {
        first_line.to_string()
    }
}
