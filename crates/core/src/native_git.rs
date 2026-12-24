use std::path::{Path, PathBuf};
use std::process::Command;

use crate::commit::Commit;
use crate::error::ReleaseError;
use crate::git::{GitRepository, PushOutcome, TagInfo};
use base64::Engine;
use semver::Version;

/// Git repository implementation backed by native `git` CLI commands.
pub struct NativeGitRepository {
    path: PathBuf,
    http_auth: Option<(String, String)>, // (hostname, token)
    user_name: Option<String>,
    user_email: Option<String>,
}

impl NativeGitRepository {
    pub fn open(path: &Path) -> Result<Self, ReleaseError> {
        let repo = Self {
            path: path.to_path_buf(),
            http_auth: None,
            user_name: None,
            user_email: None,
        };
        // Validate this is a git repo
        repo.git(&["rev-parse", "--git-dir"])?;
        Ok(repo)
    }

    /// Enable HTTP Basic auth for git commands targeting the given hostname.
    ///
    /// Uses the same `http.extraheader` mechanism as `actions/checkout`,
    /// scoped to `https://{hostname}/` to prevent token leakage.
    pub fn with_http_auth(mut self, hostname: String, token: String) -> Self {
        self.http_auth = Some((hostname, token));
        self
    }

    /// Override the git author/committer identity for this repo's operations.
    /// Applied per-invocation via `-c user.name=` / `-c user.email=` so the
    /// repo's persisted config is not mutated. `None` leaves git to resolve
    /// the identity from its normal sources (env, repo config, global config).
    pub fn with_identity(mut self, name: Option<String>, email: Option<String>) -> Self {
        self.user_name = name;
        self.user_email = email;
        self
    }

    fn git(&self, args: &[&str]) -> Result<String, ReleaseError> {
        let stdout = self.git_bytes(args)?;
        Ok(String::from_utf8_lossy(&stdout).trim().to_string())
    }

    fn git_bytes(&self, args: &[&str]) -> Result<Vec<u8>, ReleaseError> {
        let mut cmd = Command::new("git");
        // Prevent git from ever blocking on interactive credential prompts.
        // This makes unauthenticated operations fail fast instead of hanging.
        cmd.env("GIT_TERMINAL_PROMPT", "0");
        cmd.arg("-C").arg(&self.path);

        if let Some(name) = &self.user_name {
            cmd.args(["-c", &format!("user.name={name}")]);
        }
        if let Some(email) = &self.user_email {
            cmd.args(["-c", &format!("user.email={email}")]);
        }

        // Inject HTTP Basic auth header scoped to the target hostname.
        // First clear any existing extraheader (e.g. from actions/checkout) to
        // avoid sending duplicate Authorization headers, then set ours.
        if let Some((hostname, token)) = &self.http_auth {
            let credentials = format!("x-access-token:{token}");
            let encoded = base64::engine::general_purpose::STANDARD.encode(credentials.as_bytes());
            let config_key = format!("http.https://{hostname}/.extraheader");
            let config_val = format!("AUTHORIZATION: basic {encoded}");
            cmd.args(["-c", &format!("{config_key}=")]);
            cmd.args(["-c", &format!("{config_key}={config_val}")]);
        }

        let output = cmd
            .args(args)
            .output()
            .map_err(|e| ReleaseError::Git(format!("failed to run git: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(ReleaseError::Git(format!(
                "git {} failed: {}",
                args.join(" "),
                stderr.trim()
            )));
        }

        Ok(output.stdout)
    }

    fn restore_legacy_changelog(
        &self,
        sha: &str,
        path: &str,
        version: &str,
    ) -> Result<bool, ReleaseError> {
        let path = self.path.join(path);
        if !path.symlink_metadata().is_ok_and(|info| info.is_file()) {
            return Ok(false);
        }
        let absolute = path.canonicalize().map_err(anyhow::Error::from)?;
        let root = PathBuf::from(self.git(&["rev-parse", "--show-toplevel"])?)
            .canonicalize()
            .map_err(anyhow::Error::from)?;
        let Some(relative) = absolute.strip_prefix(root).ok().and_then(Path::to_str) else {
            return Ok(false);
        };
        let relative = relative.replace(std::path::MAIN_SEPARATOR, "/");
        if self.git_bytes(&[
            "diff",
            "--no-renames",
            "--no-relative",
            "--name-only",
            "-z",
            sha,
            "--",
        ])? != format!("{relative}\0").as_bytes()
        {
            return Ok(false);
        }
        let prepared = std::fs::read_to_string(path).map_err(anyhow::Error::from)?;
        let tagged = String::from_utf8(self.git_bytes(&[
            "cat-file",
            "--filters",
            &format!("{sha}:{relative}"),
        ])?)
        .map_err(anyhow::Error::from)?;
        let Some((prepared_header, prepared_entries)) = prepared.split_once("\n\n") else {
            return Ok(false);
        };
        let Some((tagged_header, tagged_entries)) = tagged.split_once("\n\n") else {
            return Ok(false);
        };
        // Older versions inserted the release heading twice. Accept only
        // the original prepared file, preserved verbatim after that insert.
        let heading = format!("## {version} (");
        if prepared_header != tagged_header
            || !prepared_entries.trim_start().starts_with(&heading)
            || !tagged_entries
                .strip_suffix(prepared_entries)
                .is_some_and(|inserted| inserted.starts_with(&heading))
        {
            return Ok(false);
        }
        self.git(&[
            "restore",
            "--worktree",
            "--source",
            sha,
            "--",
            &format!(":(top,literal){relative}"),
        ])?;
        Ok(true)
    }

    fn copy_untracked_files(&self, checkout: &Path) -> Result<(), ReleaseError> {
        let root = PathBuf::from(self.git(&["rev-parse", "--show-toplevel"])?);
        let paths = self.git_bytes(&[
            "ls-files",
            "--others",
            "--exclude-standard",
            "--full-name",
            "-z",
        ])?;
        for path in paths
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
        {
            let Ok(path) = std::str::from_utf8(path) else {
                continue;
            };
            let source = root.join(path);
            let target = checkout.join(path);
            if !source.symlink_metadata().is_ok_and(|info| info.is_file())
                || target.ancestors().take_while(|p| *p != checkout).any(|p| {
                    p.symlink_metadata()
                        .is_ok_and(|info| !info.is_dir() || p == target)
                })
            {
                continue;
            }
            std::fs::create_dir_all(target.parent().expect("file under checkout"))
                .map_err(anyhow::Error::from)?;
            std::fs::copy(source, target).map_err(anyhow::Error::from)?;
        }
        Ok(())
    }

    /// Parse owner/repo from a git remote URL.
    pub fn parse_remote(&self) -> Result<(String, String), ReleaseError> {
        let url = self.git(&["remote", "get-url", "origin"])?;
        parse_owner_repo(&url)
    }

    /// Parse (hostname, owner, repo) from a git remote URL.
    pub fn parse_remote_full(&self) -> Result<(String, String, String), ReleaseError> {
        let url = self.git(&["remote", "get-url", "origin"])?;
        parse_remote_url(&url)
    }
}

/// Extract (hostname, owner, repo) from a git remote URL.
/// Supports SSH (git@hostname:owner/repo.git) and HTTPS (https://hostname/owner/repo.git).
pub fn parse_remote_url(url: &str) -> Result<(String, String, String), ReleaseError> {
    let trimmed = url.trim_end_matches(".git");

    // Try HTTPS/HTTP first: https://hostname/owner/repo
    if let Some(rest) = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
    {
        let (hostname, path) = rest
            .split_once('/')
            .ok_or_else(|| ReleaseError::Git(format!("cannot parse remote URL: {url}")))?;
        let (owner, repo) = path
            .split_once('/')
            .ok_or_else(|| ReleaseError::Git(format!("cannot parse owner/repo from: {url}")))?;
        return Ok((hostname.to_string(), owner.to_string(), repo.to_string()));
    }

    // SSH style: git@hostname:owner/repo
    if let Some((host_part, path)) = trimmed.split_once(':') {
        let hostname = host_part.rsplit('@').next().unwrap_or(host_part);
        let (owner, repo) = path
            .split_once('/')
            .ok_or_else(|| ReleaseError::Git(format!("cannot parse owner/repo from: {url}")))?;
        return Ok((hostname.to_string(), owner.to_string(), repo.to_string()));
    }

    Err(ReleaseError::Git(format!("cannot parse remote URL: {url}")))
}

/// Extract owner/repo from a git remote URL (convenience wrapper).
pub fn parse_owner_repo(url: &str) -> Result<(String, String), ReleaseError> {
    let (_, owner, repo) = parse_remote_url(url)?;
    Ok((owner, repo))
}

/// Parse the output of `git log --format=%H%n%B%n--END--` into commits.
fn parse_commit_log(output: &str) -> Vec<Commit> {
    if output.is_empty() {
        return Vec::new();
    }

    let mut commits = Vec::new();
    let mut current_sha: Option<String> = None;
    let mut current_message = String::new();

    for line in output.lines() {
        if line == "--END--" {
            if let Some(sha) = current_sha.take() {
                commits.push(Commit {
                    sha,
                    message: current_message.trim().to_string(),
                });
                current_message.clear();
            }
        } else if current_sha.is_none()
            && line.len() == 40
            && line.chars().all(|c| c.is_ascii_hexdigit())
        {
            current_sha = Some(line.to_string());
        } else {
            if !current_message.is_empty() {
                current_message.push('\n');
            }
            current_message.push_str(line);
        }
    }

    // Handle last commit if no trailing --END--
    if let Some(sha) = current_sha {
        commits.push(Commit {
            sha,
            message: current_message.trim().to_string(),
        });
    }

    commits
}

impl GitRepository for NativeGitRepository {
    fn latest_tag(&self, prefix: &str) -> Result<Option<TagInfo>, ReleaseError> {
        let pattern = format!("{prefix}*");
        let result = self.git(&["tag", "--list", &pattern, "--sort=-v:refname"]);

        let tags_output = match result {
            Ok(output) if output.is_empty() => return Ok(None),
            Ok(output) => output,
            Err(_) => return Ok(None),
        };

        let tag_name = match tags_output.lines().next() {
            Some(name) => name.trim(),
            None => return Ok(None),
        };

        let version_str = tag_name.strip_prefix(prefix).unwrap_or(tag_name);
        let version = match Version::parse(version_str) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };

        let sha = self.git(&["rev-list", "-1", tag_name])?;

        Ok(Some(TagInfo {
            name: tag_name.to_string(),
            version,
            sha,
        }))
    }

    fn commits_since(&self, from: Option<&str>) -> Result<Vec<Commit>, ReleaseError> {
        let range = match from {
            Some(sha) => format!("{sha}..HEAD"),
            None => "HEAD".to_string(),
        };

        let output = self.git(&["log", "--format=%H%n%B%n--END--", &range])?;
        Ok(parse_commit_log(&output))
    }

    fn create_tag(
        &self,
        name: &str,
        message: &str,
        sign: bool,
        target: &str,
    ) -> Result<(), ReleaseError> {
        let flag = if sign { "-s" } else { "-a" };
        self.git(&["tag", flag, name, "-m", message, target])?;
        Ok(())
    }

    fn push_tag(&self, name: &str) -> Result<(), ReleaseError> {
        self.git(&["push", "origin", name])?;
        Ok(())
    }

    fn stage_and_commit(
        &self,
        paths: &[&str],
        message: &str,
    ) -> Result<Option<String>, ReleaseError> {
        let mut args = vec!["add", "--"];
        args.extend(paths);
        self.git(&args)?;

        let status = self.git(&["status", "--porcelain"]);
        match status {
            Ok(s) if s.is_empty() => Ok(None),
            _ => {
                self.git(&["commit", "--no-verify", "-m", message])?;
                let sha = self.git(&["rev-parse", "HEAD"])?;
                Ok(Some(sha))
            }
        }
    }

    fn push(&self, sha: &str) -> Result<PushOutcome, ReleaseError> {
        let branch = self.git(&["rev-parse", "--abbrev-ref", "HEAD"])?;
        if branch == "HEAD" {
            return Err(ReleaseError::Git(
                "cannot push release commit: detached HEAD has no branch to update".into(),
            ));
        }
        let refspec = format!("{sha}:refs/heads/{branch}");
        match self.git(&["push", "origin", &refspec]) {
            Ok(_) => Ok(PushOutcome::Pushed),
            Err(ReleaseError::Git(msg))
                if msg.contains("non-fast-forward")
                    || msg.contains("fetch first")
                    || msg.contains("[rejected]") =>
            {
                Ok(PushOutcome::Rejected)
            }
            Err(e) => Err(e),
        }
    }

    fn tag_exists(&self, name: &str) -> Result<bool, ReleaseError> {
        match self.git(&["rev-parse", "--verify", &format!("refs/tags/{name}")]) {
            Ok(_) => Ok(true),
            Err(_) => Ok(false),
        }
    }

    fn remote_tag_exists(&self, name: &str) -> Result<bool, ReleaseError> {
        // ls-remote patterns match slash-separated suffixes: v1.0.0 also
        // matches go/v1.0.0. Only the exact full ref proves this tag exists.
        let reference = format!("refs/tags/{name}");
        let output = self.git(&["ls-remote", "--tags", "--refs", "origin", &reference])?;
        Ok(output
            .lines()
            .any(|line| line.split_whitespace().nth(1) == Some(reference.as_str())))
    }

    fn all_tags(&self, prefix: &str) -> Result<Vec<TagInfo>, ReleaseError> {
        let pattern = format!("{prefix}*");
        let result = self.git(&["tag", "--list", &pattern, "--sort=v:refname"]);

        let tags_output = match result {
            Ok(output) if output.is_empty() => return Ok(Vec::new()),
            Ok(output) => output,
            Err(_) => return Ok(Vec::new()),
        };

        let mut tags = Vec::new();
        for line in tags_output.lines() {
            let tag_name = line.trim();
            if tag_name.is_empty() {
                continue;
            }
            let version_str = tag_name.strip_prefix(prefix).unwrap_or(tag_name);
            let version = match Version::parse(version_str) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let sha = self.git(&["rev-list", "-1", tag_name])?;
            tags.push(TagInfo {
                name: tag_name.to_string(),
                version,
                sha,
            });
        }

        Ok(tags)
    }

    fn commits_between(&self, from: Option<&str>, to: &str) -> Result<Vec<Commit>, ReleaseError> {
        let range = match from {
            Some(sha) => format!("{sha}..{to}"),
            None => to.to_string(),
        };

        let output = self.git(&["log", "--format=%H%n%B%n--END--", &range])?;
        Ok(parse_commit_log(&output))
    }

    fn unlanded_releases(
        &self,
        prefix: &str,
        base_sha: &str,
    ) -> Result<Vec<TagInfo>, ReleaseError> {
        let pattern = format!("{prefix}*");
        let versions = |filter: &str| -> Result<Vec<(String, Version)>, ReleaseError> {
            let output = self.git(&["tag", filter, base_sha, "--list", &pattern])?;
            Ok(output
                .lines()
                .filter_map(|name| {
                    let name = name.trim();
                    let version = Version::parse(name.strip_prefix(prefix)?).ok()?;
                    Some((name.to_string(), version))
                })
                .collect())
        };
        let newest_landed = versions("--merged")?.into_iter().map(|(_, v)| v).max();
        let mut releases = Vec::new();
        for (name, version) in versions("--no-merged")? {
            if newest_landed
                .as_ref()
                .is_some_and(|landed| version <= *landed)
            {
                continue;
            }
            let sha = self.git(&["rev-list", "-1", &name])?;
            // A tag on another line of development was not released from
            // this branch, so its base commit is not in this history.
            let parent = format!("{sha}^");
            if self
                .git(&["merge-base", "--is-ancestor", &parent, base_sha])
                .is_ok()
            {
                releases.push(TagInfo { name, version, sha });
            }
        }
        releases.sort_by(|a, b| b.version.cmp(&a.version));
        Ok(releases)
    }

    fn read_file_at(&self, rev: &str, path: &str) -> Result<Option<String>, ReleaseError> {
        let object = format!("{rev}:./{path}");
        if self.git(&["cat-file", "-e", &object]).is_err() {
            return Ok(None);
        }
        // `--filters` applies the same line-ending conversion as a checkout.
        let bytes = self.git_bytes(&["cat-file", "--filters", &object])?;
        Ok(Some(String::from_utf8(bytes).map_err(anyhow::Error::from)?))
    }

    fn tag_date(&self, tag_name: &str) -> Result<String, ReleaseError> {
        let date = self.git(&["log", "-1", "--format=%cd", "--date=short", tag_name])?;
        Ok(date)
    }

    fn force_create_tag(&self, name: &str, target: &str) -> Result<(), ReleaseError> {
        self.git(&["tag", "-f", name, target])?;
        Ok(())
    }

    fn force_push_tag(&self, name: &str) -> Result<(), ReleaseError> {
        self.git(&["push", "origin", name, "--force"])?;
        Ok(())
    }

    fn head_sha(&self) -> Result<String, ReleaseError> {
        self.git(&["rev-parse", "HEAD"])
    }

    fn is_direct_child_with_message(
        &self,
        sha: &str,
        parent: &str,
        message: &str,
    ) -> Result<bool, ReleaseError> {
        let metadata = self.git(&["show", "--no-patch", "--format=%P%n%B", sha, "--"])?;
        Ok(metadata.split_once('\n') == Some((parent, message)))
    }

    fn fast_forward_to(
        &self,
        base_sha: &str,
        sha: &str,
        changelog: Option<(&str, &str)>,
    ) -> Result<(), ReleaseError> {
        let head = self.head_sha()?;
        if head != base_sha {
            return Err(ReleaseError::BaseRefMoved {
                expected: base_sha.into(),
                actual: head,
            });
        }
        if self
            .git(&["merge-base", "--is-ancestor", &head, sha])
            .is_err()
        {
            return Err(ReleaseError::Git(format!(
                "cannot move the checkout to {sha}: it is not ahead of HEAD ({head})"
            )));
        }
        // Check both the index and working tree: comparing the working tree
        // alone can miss staged content overwritten by an unstaged edit.
        let index_matches_base = self.git(&["diff", "--quiet", "--cached", base_sha]).is_ok();
        let index_matches_release = self.git(&["diff", "--quiet", "--cached", sha]).is_ok();
        if (index_matches_base || index_matches_release)
            && self.git(&["diff", "--quiet", sha]).is_ok()
        {
            self.git(&["reset", "--quiet", "--mixed", sha])?;
            return Ok(());
        }
        if index_matches_base && self.git(&["diff", "--quiet", base_sha]).is_ok() {
            self.git(&[
                "merge",
                "--ff-only",
                "--no-overwrite-ignore",
                "--quiet",
                sha,
            ])?;
            return Ok(());
        }
        if (index_matches_base || index_matches_release)
            && let Some((path, version)) = changelog
            && self.restore_legacy_changelog(sha, path, version)?
            && self.git(&["diff", "--quiet", sha]).is_ok()
        {
            self.git(&["reset", "--quiet", "--mixed", sha])?;
            return Ok(());
        }
        Err(ReleaseError::Git(format!(
            "cannot move the checkout to {sha}: local changes differ from it"
        )))
    }

    fn resolve_ref(&self, ref_name: &str) -> Result<String, ReleaseError> {
        self.git(&["rev-parse", "--verify", &format!("{ref_name}^{{commit}}")])
    }

    fn with_detached_checkout(
        &self,
        sha: &str,
        inspect: &mut dyn FnMut(&Path),
    ) -> Result<(), ReleaseError> {
        let prefix = self.git(&["rev-parse", "--show-prefix"])?;
        let temp = tempfile::Builder::new()
            .prefix("sr-publisher-check-")
            .tempdir()
            .map_err(|e| ReleaseError::Git(format!("cannot create publisher checkout: {e}")))?;
        let checkout = temp.path().join("checkout");
        let path = checkout.to_str().ok_or_else(|| {
            ReleaseError::Git("publisher checkout path is not valid UTF-8".into())
        })?;
        self.git(&["worktree", "add", "--detach", "--quiet", path, sha])?;
        // Custom checks can also consult local input files that the actual
        // fast-forward would preserve. Leave tagged paths untouched.
        let result = self
            .copy_untracked_files(&checkout)
            .map(|()| inspect(&checkout.join(prefix)));
        let cleanup = self.git(&["worktree", "remove", "--force", path]);
        result?;
        cleanup.map(|_| ())
    }

    fn commits_since_in_path(
        &self,
        from: Option<&str>,
        path: &str,
    ) -> Result<Vec<Commit>, ReleaseError> {
        let range = match from {
            Some(sha) => format!("{sha}..HEAD"),
            None => "HEAD".to_string(),
        };
        let output = self.git(&["log", "--format=%H%n%B%n--END--", &range, "--", path])?;
        Ok(parse_commit_log(&output))
    }

    fn commits_between_in_path(
        &self,
        from: Option<&str>,
        to: &str,
        path: &str,
    ) -> Result<Vec<Commit>, ReleaseError> {
        let range = match from {
            Some(sha) => format!("{sha}..{to}"),
            None => to.to_string(),
        };
        let output = self.git(&["log", "--format=%H%n%B%n--END--", &range, "--", path])?;
        Ok(parse_commit_log(&output))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_tag_exists_does_not_match_a_namespaced_tag() {
        let root = tempfile::tempdir().unwrap();
        let remote = root.path().join("remote.git");
        let local = root.path().join("local");
        for (path, bare) in [(&remote, true), (&local, false)] {
            let mut command = Command::new("git");
            command.arg("init").arg("--quiet");
            if bare {
                command.arg("--bare");
            }
            assert!(command.arg(path).status().unwrap().success());
        }
        let repo = NativeGitRepository::open(&local)
            .unwrap()
            .with_identity(Some("Test".into()), Some("test@example.invalid".into()));
        repo.git(&["config", "commit.gpgsign", "false"]).unwrap();
        repo.git(&["commit", "--allow-empty", "-m", "feat: initial"])
            .unwrap();
        repo.git(&["remote", "add", "origin", remote.to_str().unwrap()])
            .unwrap();
        let head = repo.head_sha().unwrap();
        repo.create_tag("go/v0.1.0", "Go release", false, &head)
            .unwrap();
        repo.push_tag("go/v0.1.0").unwrap();

        assert!(repo.remote_tag_exists("go/v0.1.0").unwrap());
        assert!(!repo.remote_tag_exists("v0.1.0").unwrap());
        repo.create_tag("v0.1.0", "Root release", false, &head)
            .unwrap();
        repo.push_tag("v0.1.0").unwrap();
        assert!(repo.remote_tag_exists("v0.1.0").unwrap());
        assert!(!repo.remote_tag_exists("v0.1.1").unwrap());
    }

    /// Only releases cut from this branch, newer than the newest one that
    /// landed on it, count as unlanded.
    #[test]
    fn unlanded_releases_ignores_landed_older_and_foreign_tags() {
        let root = tempfile::tempdir().unwrap();
        assert!(
            Command::new("git")
                .args(["init", "--quiet"])
                .arg(root.path())
                .status()
                .unwrap()
                .success()
        );
        let repo = NativeGitRepository::open(root.path())
            .unwrap()
            .with_identity(Some("Test".into()), Some("test@example.invalid".into()));
        repo.git(&["config", "commit.gpgsign", "false"]).unwrap();
        let commit = |message: &str| {
            std::fs::write(root.path().join("CHANGELOG.md"), message).unwrap();
            repo.git(&["add", "CHANGELOG.md"]).unwrap();
            repo.git(&["commit", "--quiet", "-m", message]).unwrap();
            repo.head_sha().unwrap()
        };
        // Tag a release commit on `base` that the branch never receives.
        let release_off_branch = |version: &str, base: &str| {
            repo.git(&["checkout", "--quiet", "--detach", base])
                .unwrap();
            let sha = commit(version);
            repo.create_tag(version, version, false, &sha).unwrap();
            sha
        };

        let first = commit("feat: first");
        release_off_branch("v1.0.0", &first);
        repo.git(&["checkout", "--quiet", "--detach", &first])
            .unwrap();
        let landed = commit("v1.1.0");
        repo.create_tag("v1.1.0", "v1.1.0", false, &landed).unwrap();
        repo.force_create_tag("v1", &landed).unwrap();
        let second = commit("fix: second");
        let side = commit("feat: side branch");
        let missed_old = release_off_branch("v1.1.1", &second);
        release_off_branch("v3.0.0", &side);
        repo.git(&["checkout", "--quiet", "--detach", &second])
            .unwrap();
        let third = commit("fix: third");
        let missed_new = release_off_branch("v1.1.2", &third);

        let found = repo.unlanded_releases("v", &third).unwrap();
        let found: Vec<_> = found.iter().map(|t| (t.name.as_str(), &t.sha)).collect();
        assert_eq!(found, [("v1.1.2", &missed_new), ("v1.1.1", &missed_old)]);

        let read = |rev: &str, path: &str| repo.read_file_at(rev, path).unwrap();
        assert_eq!(read(&missed_new, "CHANGELOG.md").unwrap(), "v1.1.2");
        assert_eq!(read(&missed_new, "./CHANGELOG.md").unwrap(), "v1.1.2");
        assert_eq!(read(&missed_new, "missing.md"), None);
    }

    /// A repo with `base` and, on top of it, a release commit that bumps
    /// `Cargo.toml`, checked out at `base`. Returns (repo, base, release).
    fn repo_below_release_commit(root: &Path) -> (NativeGitRepository, String, String) {
        assert!(
            Command::new("git")
                .args(["init", "--quiet"])
                .arg(root)
                .status()
                .unwrap()
                .success()
        );
        let repo = NativeGitRepository::open(root)
            .unwrap()
            .with_identity(Some("Test".into()), Some("test@example.invalid".into()));
        repo.git(&["config", "commit.gpgsign", "false"]).unwrap();
        std::fs::write(root.join("Cargo.toml"), "version = \"1.0.0\"\n").unwrap();
        std::fs::write(root.join("README.md"), "Original readme\n").unwrap();
        std::fs::write(root.join("CHANGELOG.md"), "# Changelog\n").unwrap();
        repo.git(&["add", "Cargo.toml", "README.md", "CHANGELOG.md"])
            .unwrap();
        repo.git(&["commit", "--quiet", "-m", "feat: base"])
            .unwrap();
        let base = repo.head_sha().unwrap();
        std::fs::write(root.join("Cargo.toml"), "version = \"1.1.0\"\n").unwrap();
        repo.git(&[
            "commit",
            "--quiet",
            "-am",
            "chore(release): v1.1.0 [skip ci]",
        ])
        .unwrap();
        let release = repo.head_sha().unwrap();
        repo.git(&["checkout", "--quiet", "--detach", &base])
            .unwrap();
        (repo, base, release)
    }

    #[test]
    fn fast_forward_moves_a_clean_checkout_to_the_release_commit() {
        let root = tempfile::tempdir().unwrap();
        let (repo, base, release) = repo_below_release_commit(root.path());
        assert!(
            repo.is_direct_child_with_message(&release, &base, "chore(release): v1.1.0 [skip ci]")
                .unwrap()
        );
        let artifact = root.path().join("release-asset");
        std::fs::write(&artifact, "built binary").unwrap();
        repo.fast_forward_to(&base, &release, None).unwrap();
        assert_eq!(repo.head_sha().unwrap(), release);
        assert_eq!(std::fs::read_to_string(artifact).unwrap(), "built binary");
        let manifest = std::fs::read_to_string(root.path().join("Cargo.toml")).unwrap();
        assert!(manifest.contains("1.1.0"));
    }

    /// The three-job flow restores the bumped manifests before `sr release`,
    /// so a re-run's working tree already matches the release commit.
    #[test]
    fn fast_forward_accepts_a_working_tree_that_already_matches() {
        let root = tempfile::tempdir().unwrap();
        let (repo, base, release) = repo_below_release_commit(root.path());
        std::fs::write(root.path().join("Cargo.toml"), "version = \"1.1.0\"\n").unwrap();
        repo.fast_forward_to(&base, &release, None).unwrap();
        assert_eq!(repo.head_sha().unwrap(), release);
        assert_eq!(repo.git(&["status", "--porcelain"]).unwrap(), "");
    }

    #[test]
    fn fast_forward_restores_only_a_known_legacy_changelog() {
        let root = tempfile::tempdir().unwrap();
        let (repo, base, release) = repo_below_release_commit(root.path());
        let path = root.path().join("CHANGELOG.md");
        let prepared = "# Changelog\n\n\n## 1.1.0 (2026-12-03)\n\n- Example\n";
        let tagged = "# Changelog\n\n## 1.1.0 (2026-12-04)\n\n- Example\n\n\n## 1.1.0 (2026-12-03)\n\n- Example\n";
        repo.git(&["checkout", "--quiet", "--detach", &release])
            .unwrap();
        std::fs::write(&path, tagged).unwrap();
        repo.git(&["commit", "--quiet", "--amend", "--no-edit", "-a"])
            .unwrap();
        let release = repo.head_sha().unwrap();
        repo.git(&["checkout", "--quiet", "--detach", &base])
            .unwrap();
        std::fs::write(root.path().join("Cargo.toml"), "version = \"1.1.0\"\n").unwrap();
        std::fs::write(&path, format!("{prepared}\nLocal note\n")).unwrap();
        let changelog = Some(("CHANGELOG.md", "1.1.0"));

        assert!(repo.fast_forward_to(&base, &release, changelog).is_err());
        assert_eq!(repo.head_sha().unwrap(), base);
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("Local note")
        );

        std::fs::write(&path, prepared).unwrap();
        repo.fast_forward_to(&base, &release, changelog).unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), tagged);
        assert_eq!(repo.head_sha().unwrap(), release);
        assert_eq!(repo.git(&["status", "--porcelain"]).unwrap(), "");
    }

    #[test]
    fn fast_forward_refuses_other_local_changes() {
        let root = tempfile::tempdir().unwrap();
        let (repo, base, release) = repo_below_release_commit(root.path());
        let readme = root.path().join("README.md");
        std::fs::write(&readme, "Unrelated edit\n").unwrap();
        let err = repo
            .fast_forward_to(&base, &release, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("local changes differ"), "{err}");
        assert_eq!(repo.head_sha().unwrap(), base);
        assert_eq!(std::fs::read_to_string(readme).unwrap(), "Unrelated edit\n");
    }

    #[test]
    fn fast_forward_preserves_staged_changes_when_the_worktree_matches() {
        let root = tempfile::tempdir().unwrap();
        let (repo, base, release) = repo_below_release_commit(root.path());
        let readme = root.path().join("README.md");
        std::fs::write(&readme, "Staged edit\n").unwrap();
        repo.git(&["add", "README.md"]).unwrap();
        std::fs::write(&readme, "Original readme\n").unwrap();
        std::fs::write(root.path().join("Cargo.toml"), "version = \"1.1.0\"\n").unwrap();

        let err = repo
            .fast_forward_to(&base, &release, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("local changes differ"), "{err}");
        assert_eq!(repo.head_sha().unwrap(), base);
        assert_eq!(repo.git(&["show", ":README.md"]).unwrap(), "Staged edit");
    }

    #[test]
    fn fast_forward_refuses_a_commit_that_is_not_ahead() {
        let root = tempfile::tempdir().unwrap();
        let (repo, base, release) = repo_below_release_commit(root.path());
        repo.git(&["checkout", "--quiet", "--detach", &release])
            .unwrap();
        let err = repo
            .fast_forward_to(&release, &base, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("not ahead of HEAD"), "{err}");
        assert_eq!(repo.head_sha().unwrap(), release);
    }

    #[test]
    fn parse_ssh_remote() {
        let (owner, repo) = parse_owner_repo("git@github.com:urmzd/sr.git").unwrap();
        assert_eq!(owner, "urmzd");
        assert_eq!(repo, "sr");
    }

    #[test]
    fn parse_https_remote() {
        let (owner, repo) = parse_owner_repo("https://github.com/urmzd/sr.git").unwrap();
        assert_eq!(owner, "urmzd");
        assert_eq!(repo, "sr");
    }

    #[test]
    fn parse_https_no_git_suffix() {
        let (owner, repo) = parse_owner_repo("https://github.com/urmzd/sr").unwrap();
        assert_eq!(owner, "urmzd");
        assert_eq!(repo, "sr");
    }

    #[test]
    fn parse_remote_url_github_https() {
        let (host, owner, repo) = parse_remote_url("https://github.com/urmzd/sr.git").unwrap();
        assert_eq!(host, "github.com");
        assert_eq!(owner, "urmzd");
        assert_eq!(repo, "sr");
    }

    #[test]
    fn parse_remote_url_github_ssh() {
        let (host, owner, repo) = parse_remote_url("git@github.com:urmzd/sr.git").unwrap();
        assert_eq!(host, "github.com");
        assert_eq!(owner, "urmzd");
        assert_eq!(repo, "sr");
    }

    #[test]
    fn parse_remote_url_ghes_https() {
        let (host, owner, repo) =
            parse_remote_url("https://ghes.example.com/org/my-repo.git").unwrap();
        assert_eq!(host, "ghes.example.com");
        assert_eq!(owner, "org");
        assert_eq!(repo, "my-repo");
    }

    #[test]
    fn parse_remote_url_ghes_ssh() {
        let (host, owner, repo) = parse_remote_url("git@ghes.example.com:org/my-repo.git").unwrap();
        assert_eq!(host, "ghes.example.com");
        assert_eq!(owner, "org");
        assert_eq!(repo, "my-repo");
    }

    #[test]
    fn parse_remote_url_no_git_suffix() {
        let (host, owner, repo) = parse_remote_url("https://github.com/urmzd/sr").unwrap();
        assert_eq!(host, "github.com");
        assert_eq!(owner, "urmzd");
        assert_eq!(repo, "sr");
    }

    #[test]
    fn http_auth_header_encodes_correctly() {
        use base64::Engine;

        let token = "ghp_testtoken123";
        let credentials = format!("x-access-token:{token}");
        let encoded = base64::engine::general_purpose::STANDARD.encode(credentials.as_bytes());

        // Round-trip: decode and verify
        let decoded_bytes = base64::engine::general_purpose::STANDARD
            .decode(&encoded)
            .expect("base64 should decode");
        let decoded = String::from_utf8(decoded_bytes).expect("should be valid utf-8");
        assert_eq!(decoded, "x-access-token:ghp_testtoken123");
    }

    #[test]
    fn http_auth_header_scoped_to_hostname() {
        let hostname = "ghes.example.com";
        let config_key = format!("http.https://{hostname}/.extraheader");
        assert_eq!(config_key, "http.https://ghes.example.com/.extraheader");

        // Verify github.com scoping
        let hostname = "github.com";
        let config_key = format!("http.https://{hostname}/.extraheader");
        assert_eq!(config_key, "http.https://github.com/.extraheader");
    }
}
