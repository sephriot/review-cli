mod github;
mod interactive;
mod llm;
mod models;
mod parser;
mod sound;

use std::path::PathBuf;
use std::process;

use anyhow::{bail, Result};
use clap::Parser;
use colored::Colorize;

#[derive(Parser)]
#[command(name = "review", about = "Interactive PR review powered by Claude")]
struct Cli {
    /// PR reference: URL, owner/repo#123, or bare number (omit to select interactively)
    pr_ref: Option<String>,

    /// Path to a custom review prompt template
    #[arg(long)]
    prompt: Option<PathBuf>,

    /// Run the full flow without posting to GitHub
    #[arg(long)]
    dry_run: bool,

    /// Disable sound notifications
    #[arg(long)]
    no_sound: bool,

    /// Show Claude's streaming output
    #[arg(long)]
    verbose: bool,

    /// Timeout for Claude subprocess in seconds
    #[arg(long, default_value = "300")]
    timeout: u64,
}

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("{} {e:#}", "error:".red().bold());
        process::exit(1);
    }
}

async fn run() -> Result<()> {
    let cli = Cli::parse();
    let sound_enabled = !cli.no_sound;

    // 1. Get GitHub token (needed for both paths)
    let token = github::get_gh_token()?;
    let gh = github::GitHubClient::new(token);

    // 2. Resolve PR reference
    let (owner, repo, number) = if let Some(ref pr_ref) = cli.pr_ref {
        parser::parse_pr_ref(pr_ref)?
    } else {
        let username = gh.get_authenticated_user().await?;
        eprintln!("Fetching review requests for {}...", username.bold());
        let prs = gh.fetch_review_requests(&username).await?;
        if prs.is_empty() {
            bail!("No pending review requests found for {username}");
        }
        let idx = interactive::select_pr(&prs)?;
        let pr = &prs[idx];
        (pr.owner.clone(), pr.repo.clone(), pr.number)
    };

    eprintln!(
        "Reviewing {}/{}#{}...",
        owner.bold(),
        repo.bold(),
        number
    );

    // 3. Fetch PR metadata + diff
    let pr = gh.fetch_pr(&owner, &repo, number).await?;
    let diff = gh.fetch_pr_diff(&owner, &repo, number).await?;

    eprintln!(
        "  {} by {} — +{} -{} across {} files",
        pr.title.bold(),
        pr.author,
        pr.additions.to_string().green(),
        pr.deletions.to_string().red(),
        pr.changed_files
    );

    // 4. Build prompt and run Claude
    let prompt_template = llm::load_prompt_template(cli.prompt.as_deref())?;
    let full_prompt = llm::build_prompt(&pr, &diff, &prompt_template);

    eprintln!("\nRunning Claude review...\n");
    let raw_output = llm::run_claude(&full_prompt, cli.timeout, cli.verbose).await?;

    // 5. Parse review result
    let result = llm::parse_review_output(&raw_output)?;

    // 6. Play "review complete" sound
    sound::play(sound::SoundEvent::ReviewComplete, sound_enabled).await;

    // 7. Display review summary
    interactive::display_review_summary(&pr, &result);

    // 8. Validate inline comments against the diff
    let (valid_comments, dropped_comments) = gh
        .validate_inline_comments(&owner, &repo, number, &result.comments)
        .await?;

    if !dropped_comments.is_empty() {
        eprintln!(
            "  {} {} inline comment(s) dropped (line not in diff):",
            "Warning:".yellow().bold(),
            dropped_comments.len()
        );
        for d in &dropped_comments {
            eprintln!(
                "    {}:{} — {}",
                d.comment.file.dimmed(),
                d.comment.line,
                d.reason.dimmed()
            );
        }
        eprintln!();
    }

    // 9. Interactive: confirm inline comments
    let confirmed_inline = interactive::confirm_inline_comments(
        &valid_comments
            .iter()
            .map(|vc| models::InlineComment {
                file: vc.path.clone(),
                line: vc.line,
                message: vc.body.clone(),
            })
            .collect::<Vec<_>>(),
    );

    // Convert back to ValidComment
    let final_inline: Vec<models::ValidComment> = confirmed_inline
        .iter()
        .map(|c| models::ValidComment {
            path: c.file.clone(),
            line: c.line,
            body: c.message.clone(),
        })
        .collect();

    // 10. Interactive: choose review action
    let action_choice = interactive::choose_review_action(&result.action, &result);
    let Some((event, body)) = action_choice else {
        eprintln!("{}", "Skipped — no review submitted.".dimmed());
        return Ok(());
    };

    // 11. Display final summary and ask for confirmation
    if !interactive::display_final_summary_and_confirm(&event, &body, &final_inline, &pr) {
        eprintln!("{}", "Cancelled — no review submitted.".dimmed());
        return Ok(());
    }

    // 12. Post to GitHub (unless dry-run)
    if cli.dry_run {
        eprintln!(
            "{}",
            "Dry run — skipping GitHub submission.".yellow().bold()
        );
        sound::play(sound::SoundEvent::Posted, sound_enabled).await;
        return Ok(());
    }

    eprintln!("Submitting review...");
    match gh
        .submit_review(&owner, &repo, number, &event, body.as_deref(), &final_inline)
        .await
    {
        Ok(()) => {
            eprintln!(
                "{} Review submitted to {}/{}#{}",
                "Success!".green().bold(),
                owner,
                repo,
                number
            );
            sound::play(sound::SoundEvent::Posted, sound_enabled).await;
        }
        Err(e) => {
            eprintln!("{} {e:#}", "Failed to submit review:".red().bold());
            sound::play(sound::SoundEvent::Error, sound_enabled).await;
            return Err(e);
        }
    }

    Ok(())
}
