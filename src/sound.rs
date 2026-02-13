use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::process::Command;

pub enum SoundEvent {
    ReviewComplete,
    Posted,
    Error,
}

/// Resolve the sounds directory (next to the executable, or relative to cwd).
fn sounds_dir() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()?
        .parent()?
        .to_path_buf();

    // Try paths relative to exe, then relative to cwd
    let candidates = [
        exe_dir.join("../sounds"),
        exe_dir.join("../../sounds"),
        PathBuf::from("sounds"),
    ];

    candidates.into_iter().find(|p| p.is_dir())
}

fn sound_file(event: &SoundEvent) -> Option<PathBuf> {
    let dir = sounds_dir()?;
    let filename = match event {
        SoundEvent::ReviewComplete => "pr_reviewed.mp3",
        SoundEvent::Posted => "review_required.mp3",
        SoundEvent::Error => "review_failed.mp3",
    };
    let path = dir.join(filename);
    if path.exists() {
        Some(path)
    } else {
        None
    }
}

/// Play a sound for the given event. Silently does nothing if sounds are unavailable.
pub async fn play(event: SoundEvent, enabled: bool) {
    if !enabled {
        return;
    }

    let Some(path) = sound_file(&event) else {
        bell();
        return;
    };

    if play_file(&path).await.is_err() {
        bell();
    }
}

async fn play_file(path: &Path) -> Result<(), ()> {
    let os = std::env::consts::OS;
    let result = match os {
        "macos" => {
            Command::new("afplay")
                .arg(path)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await
        }
        "linux" => {
            // Try players in order
            for player in &["aplay", "paplay", "play"] {
                let r = Command::new(player)
                    .arg(path)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .await;
                if let Ok(status) = r {
                    if status.success() {
                        return Ok(());
                    }
                }
            }
            return Err(());
        }
        _ => return Err(()),
    };

    match result {
        Ok(status) if status.success() => Ok(()),
        _ => Err(()),
    }
}

fn bell() {
    eprint!("\x07");
}
