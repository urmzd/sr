//! Queued CI releases on a busy branch, run through the real binary and git.

use std::path::Path;
use std::process::{Command, Output};

fn run(command: &mut Command) -> Output {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn git(repo: &Path, args: &[&str]) -> String {
    let output = run(Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "tag.gpgsign=false",
        ])
        .args(args));
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

/// Merge a change to main, leaving the checkout there.
fn change(repo: &Path, message: &str) -> String {
    git(repo, &["checkout", "--quiet", "main"]);
    git(repo, &["commit", "--quiet", "--allow-empty", "-m", message]);
    git(repo, &["rev-parse", "HEAD"])
}

/// Run `sr prepare` at `base` and tag the release commit. Main receives it
/// only when `lands`, as when the branch push is not rejected.
fn release(repo: &Path, base: &str, version: &str, lands: bool) -> String {
    git(repo, &["checkout", "--quiet", "--detach", base]);
    let output = run(Command::new(env!("CARGO_BIN_EXE_sr"))
        .arg("prepare")
        .current_dir(repo)
        .env_remove("SR_BASE_REF")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN"));
    let message = format!("chore(release): v{version} [skip ci]");
    git(repo, &["add", "--all"]);
    git(repo, &["commit", "--quiet", "-m", &message]);
    git(repo, &["tag", &format!("v{version}"), "-m", &message]);
    if lands {
        git(repo, &["branch", "--force", "main", "HEAD"]);
    }
    String::from_utf8(output.stderr).unwrap()
}

fn listed_versions(repo: &Path) -> Vec<String> {
    let changelog = git(repo, &["show", "main:CHANGELOG.md"]);
    changelog
        .lines()
        .filter_map(|line| line.strip_prefix("## ")?.split(' ').next())
        .map(str::to_string)
        .collect()
}

#[test]
fn a_release_restores_entries_whose_commit_never_reached_the_branch() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    run(Command::new("git")
        .args(["init", "--quiet", "--initial-branch=main"])
        .arg(repo));
    std::fs::write(repo.join("sr.yaml"), "packages:\n  - path: .\n").unwrap();
    git(repo, &["add", "sr.yaml"]);
    git(repo, &["commit", "--quiet", "-m", "chore: configure sr"]);
    let first = change(repo, "feat: first");
    release(repo, &first, "0.1.0", true);

    // Three changes merge before any of their releases can push.
    let second = change(repo, "fix: second");
    let third = change(repo, "fix: third");
    let fourth = change(repo, "fix: fourth");
    release(repo, &second, "0.1.1", false);
    release(repo, &third, "0.1.2", false);
    assert_eq!(listed_versions(repo), ["0.1.0"]);

    let log = release(repo, &fourth, "0.1.3", true);
    assert!(log.contains("Restored the v0.1.2 changelog entry"), "{log}");
    assert_eq!(listed_versions(repo), ["0.1.3", "0.1.2", "0.1.1", "0.1.0"]);
    let changelog = git(repo, &["show", "main:CHANGELOG.md"]);
    for description in ["first", "second", "third", "fourth"] {
        assert_eq!(changelog.matches(description).count(), 1, "{changelog}");
    }

    // With nothing missing, the next release adds only itself.
    let fifth = change(repo, "fix: fifth");
    let log = release(repo, &fifth, "0.1.4", true);
    assert!(!log.contains("Restored"), "{log}");
    assert_eq!(
        listed_versions(repo),
        ["0.1.4", "0.1.3", "0.1.2", "0.1.1", "0.1.0"]
    );
}
