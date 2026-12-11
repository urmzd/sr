use crate::error::ReleaseError;
use crate::release::VcsProvider;

/// GitHub implementation of the VcsProvider trait using the GitHub REST API.
pub struct GitHubProvider {
    owner: String,
    repo: String,
    hostname: String,
    token: String,
}

#[derive(serde::Deserialize)]
struct ReleaseResponse {
    id: u64,
    html_url: String,
    upload_url: String,
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<ReleaseAsset>,
}

/// How many of the newest releases are searched for a draft.
const DRAFT_SEARCH: usize = 100;

/// The draft release for `tag` among `releases`, if there is one.
fn draft_for_tag(releases: Vec<ReleaseResponse>, tag: &str) -> Option<ReleaseResponse> {
    releases.into_iter().find(|r| r.draft && r.tag_name == tag)
}

#[derive(serde::Deserialize, Debug, Clone)]
struct ReleaseAsset {
    #[allow(dead_code)]
    id: u64,
    name: String,
    url: String,
}

impl GitHubProvider {
    pub fn new(owner: String, repo: String, hostname: String, token: String) -> Self {
        Self {
            owner,
            repo,
            hostname,
            token,
        }
    }

    fn base_url(&self) -> String {
        format!("https://{}/{}/{}", self.hostname, self.owner, self.repo)
    }

    fn api_url(&self) -> String {
        if self.hostname == "github.com" {
            "https://api.github.com".to_string()
        } else {
            format!("https://{}/api/v3", self.hostname)
        }
    }

    fn agent(&self) -> ureq::Agent {
        ureq::Agent::new_with_config(ureq::config::Config::builder().https_only(true).build())
    }

    /// The release for `tag`, a draft included, or `None` when there is
    /// none. `/releases/tags/{tag}` answers 404 for a draft, so a 404 is
    /// followed by a search of the newest releases, which lists drafts to a
    /// token that can push.
    fn find_release(&self, tag: &str) -> Result<Option<ReleaseResponse>, ReleaseError> {
        let url = format!(
            "{}/repos/{}/{}/releases/tags/{tag}",
            self.api_url(),
            self.owner,
            self.repo
        );
        match self.get_json::<ReleaseResponse>(&url) {
            Ok(release) => return Ok(Some(release)),
            Err(ureq::Error::StatusCode(404)) => {}
            Err(e) => return Err(ReleaseError::Vcs(format!("GitHub API GET {url}: {e}"))),
        }
        let url = format!(
            "{}/repos/{}/{}/releases?per_page={DRAFT_SEARCH}",
            self.api_url(),
            self.owner,
            self.repo
        );
        let releases = self
            .get_json::<Vec<ReleaseResponse>>(&url)
            .map_err(|e| ReleaseError::Vcs(format!("GitHub API GET {url}: {e}")))?;
        Ok(draft_for_tag(releases, tag))
    }

    fn get_release_by_tag(&self, tag: &str) -> Result<ReleaseResponse, ReleaseError> {
        self.find_release(tag)?
            .ok_or_else(|| ReleaseError::Vcs(format!("no GitHub release for tag {tag}")))
    }

    fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<T, ureq::Error> {
        self.agent()
            .get(url)
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", "sr-github")
            .call()?
            .into_body()
            .read_json()
    }
}

// ---------------------------------------------------------------------------
// PR support
// ---------------------------------------------------------------------------

#[derive(Debug, serde::Deserialize)]
pub struct PrMetadata {
    pub number: u64,
    pub title: String,
    pub body: Option<String>,
    pub user: PrUser,
    pub base: PrRef,
    pub head: PrRef,
}

#[derive(Debug, serde::Deserialize)]
pub struct PrUser {
    pub login: String,
}

#[derive(Debug, serde::Deserialize)]
pub struct PrRef {
    #[serde(rename = "ref")]
    pub ref_name: String,
}

impl GitHubProvider {
    /// Find the open PR number for a given branch.
    pub fn get_pr_for_branch(&self, branch: &str) -> Result<PrMetadata, ReleaseError> {
        let url = format!(
            "{}/repos/{}/{}/pulls?head={}:{}&state=open&per_page=1",
            self.api_url(),
            self.owner,
            self.repo,
            self.owner,
            branch
        );
        let resp = self
            .agent()
            .get(&url)
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", "sr-github")
            .call()
            .map_err(|e| ReleaseError::Vcs(format!("GitHub API GET {url}: {e}")))?;
        let prs: Vec<PrMetadata> = resp
            .into_body()
            .read_json()
            .map_err(|e| ReleaseError::Vcs(format!("failed to parse PR list: {e}")))?;
        prs.into_iter()
            .next()
            .ok_or_else(|| ReleaseError::Vcs(format!("no open PR found for branch '{branch}'")))
    }

    /// Fetch the diff for a PR.
    pub fn get_pr_diff(&self, pr_number: u64) -> Result<String, ReleaseError> {
        let url = format!(
            "{}/repos/{}/{}/pulls/{pr_number}",
            self.api_url(),
            self.owner,
            self.repo
        );
        let resp = self
            .agent()
            .get(&url)
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Accept", "application/vnd.github.v3.diff")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", "sr-github")
            .call()
            .map_err(|e| ReleaseError::Vcs(format!("GitHub API GET {url}: {e}")))?;
        resp.into_body()
            .read_to_string()
            .map_err(|e| ReleaseError::Vcs(format!("failed to read PR diff: {e}")))
    }

    /// Count open PRs.
    pub fn count_open_prs(&self) -> Result<(usize, usize), ReleaseError> {
        // Returns (ready_count, draft_count)
        let url = format!(
            "{}/repos/{}/{}/pulls?state=open&per_page=100",
            self.api_url(),
            self.owner,
            self.repo
        );
        let resp = self
            .agent()
            .get(&url)
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", "sr-github")
            .call()
            .map_err(|e| ReleaseError::Vcs(format!("GitHub API GET {url}: {e}")))?;

        #[derive(serde::Deserialize)]
        struct MinimalPr {
            draft: Option<bool>,
        }

        let prs: Vec<MinimalPr> = resp
            .into_body()
            .read_json()
            .map_err(|e| ReleaseError::Vcs(format!("failed to parse PR list: {e}")))?;

        let draft_count = prs.iter().filter(|p| p.draft == Some(true)).count();
        let ready_count = prs.len() - draft_count;
        Ok((ready_count, draft_count))
    }

    /// Post a review summary on a PR.
    pub fn post_pr_review(&self, pr_number: u64, body: &str) -> Result<(), ReleaseError> {
        let url = format!(
            "{}/repos/{}/{}/pulls/{pr_number}/reviews",
            self.api_url(),
            self.owner,
            self.repo
        );
        let payload = serde_json::json!({
            "body": body,
            "event": "COMMENT",
        });
        self.agent()
            .post(&url)
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", "sr-github")
            .send_json(&payload)
            .map_err(|e| ReleaseError::Vcs(format!("GitHub API POST {url}: {e}")))?;
        Ok(())
    }
}

impl VcsProvider for GitHubProvider {
    fn create_release(
        &self,
        tag: &str,
        name: &str,
        body: &str,
        prerelease: bool,
        draft: bool,
    ) -> Result<String, ReleaseError> {
        let url = format!(
            "{}/repos/{}/{}/releases",
            self.api_url(),
            self.owner,
            self.repo
        );
        let payload = serde_json::json!({
            "tag_name": tag,
            "name": name,
            "body": body,
            "prerelease": prerelease,
            "draft": draft,
        });

        let send = || -> Result<String, ureq::Error> {
            let release: ReleaseResponse = self
                .agent()
                .post(&url)
                .header("Authorization", &format!("Bearer {}", self.token))
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .header("User-Agent", "sr-github")
                .send_json(&payload)?
                .into_body()
                .read_json()?;
            Ok(release.html_url)
        };
        // A lost answer may have created the release, a draft included.
        let existing = || self.find_release(tag).ok().flatten().map(|r| r.html_url);
        let wait = |attempt: u32| std::thread::sleep(std::time::Duration::from_secs(1 << attempt));
        send_with_retries(&format!("GitHub API POST {url}"), send, existing, wait)
            .map_err(|e| ReleaseError::Vcs(format!("GitHub API POST {url}: {e}")))
    }

    fn compare_url(&self, base: &str, head: &str) -> Result<String, ReleaseError> {
        Ok(format!("{}/compare/{base}...{head}", self.base_url()))
    }

    fn release_exists(&self, tag: &str) -> Result<bool, ReleaseError> {
        Ok(self.find_release(tag)?.is_some())
    }

    fn repo_url(&self) -> Option<String> {
        Some(self.base_url())
    }

    fn delete_release(&self, tag: &str) -> Result<(), ReleaseError> {
        let release = self.get_release_by_tag(tag)?;
        let url = format!(
            "{}/repos/{}/{}/releases/{}",
            self.api_url(),
            self.owner,
            self.repo,
            release.id
        );
        self.agent()
            .delete(&url)
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", "sr-github")
            .call()
            .map_err(|e| ReleaseError::Vcs(format!("GitHub API DELETE {url}: {e}")))?;
        Ok(())
    }

    fn update_release(
        &self,
        tag: &str,
        name: &str,
        body: &str,
        prerelease: bool,
        draft: bool,
    ) -> Result<String, ReleaseError> {
        let release = self.get_release_by_tag(tag)?;
        let url = format!(
            "{}/repos/{}/{}/releases/{}",
            self.api_url(),
            self.owner,
            self.repo,
            release.id
        );
        let payload = serde_json::json!({
            "name": name,
            "body": body,
            "prerelease": prerelease,
            "draft": draft,
        });
        let resp = self
            .agent()
            .patch(&url)
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", "sr-github")
            .send_json(&payload)
            .map_err(|e| ReleaseError::Vcs(format!("GitHub API PATCH {url}: {e}")))?;
        let updated: ReleaseResponse = resp
            .into_body()
            .read_json()
            .map_err(|e| ReleaseError::Vcs(format!("failed to parse release response: {e}")))?;
        Ok(updated.html_url)
    }

    fn upload_assets(&self, tag: &str, files: &[&str]) -> Result<(), ReleaseError> {
        let release = self.get_release_by_tag(tag)?;
        // The upload_url from the API looks like:
        //   https://uploads.github.com/repos/owner/repo/releases/123/assets{?name,label}
        // Strip the {?name,label} template suffix.
        let upload_base = release
            .upload_url
            .split('{')
            .next()
            .unwrap_or(&release.upload_url);

        for file_path in files {
            let path = std::path::Path::new(file_path);
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| ReleaseError::Vcs(format!("invalid file path: {file_path}")))?;

            let data = std::fs::read(path)
                .map_err(|e| ReleaseError::Vcs(format!("failed to read asset {file_path}: {e}")))?;

            let content_type = mime_from_extension(file_name);
            let url = format!("{upload_base}?name={file_name}");

            // Retry up to 3 times for transient upload failures
            let mut last_err = None;
            for attempt in 0..3 {
                if attempt > 0 {
                    std::thread::sleep(std::time::Duration::from_secs(1 << attempt));
                    eprintln!(
                        "Retrying upload of {file_name} (attempt {}/3)...",
                        attempt + 1
                    );
                }
                match self
                    .agent()
                    .post(&url)
                    .header("Authorization", &format!("Bearer {}", self.token))
                    .header("Accept", "application/vnd.github+json")
                    .header("X-GitHub-Api-Version", "2022-11-28")
                    .header("User-Agent", "sr-github")
                    .header("Content-Type", content_type)
                    .send(&data[..])
                {
                    Ok(_) => {
                        last_err = None;
                        break;
                    }
                    Err(e) => {
                        last_err = Some(format!("GitHub API upload asset {file_name}: {e}"));
                    }
                }
            }
            if let Some(err_msg) = last_err {
                return Err(ReleaseError::Vcs(err_msg));
            }
        }

        Ok(())
    }

    fn verify_release(&self, tag: &str) -> Result<(), ReleaseError> {
        // GET the release by tag to confirm it exists and is accessible
        self.get_release_by_tag(tag)?;
        Ok(())
    }

    fn list_assets(&self, tag: &str) -> Result<Vec<String>, ReleaseError> {
        // No release yet: no assets.
        Ok(self
            .find_release(tag)?
            .map(|release| release.assets.into_iter().map(|a| a.name).collect())
            .unwrap_or_default())
    }

    fn fetch_asset(&self, tag: &str, name: &str) -> Result<Option<Vec<u8>>, ReleaseError> {
        let Some(release) = self.find_release(tag)? else {
            return Ok(None);
        };
        let asset = match release.assets.into_iter().find(|a| a.name == name) {
            Some(a) => a,
            None => return Ok(None),
        };
        // GET the asset URL with Accept: application/octet-stream returns bytes.
        let resp = self
            .agent()
            .get(&asset.url)
            .header("Authorization", &format!("Bearer {}", self.token))
            .header("Accept", "application/octet-stream")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("User-Agent", "sr-github")
            .call()
            .map_err(|e| ReleaseError::Vcs(format!("GitHub API GET {}: {e}", asset.url)))?;
        let bytes = resp
            .into_body()
            .read_to_vec()
            .map_err(|e| ReleaseError::Vcs(format!("failed to read asset body: {e}")))?;
        Ok(Some(bytes))
    }
}

/// How many times a request that creates something is sent at most.
const CREATE_ATTEMPTS: u32 = 3;

/// Whether a failed request may succeed when sent again: GitHub answered
/// with a server error (5xx), or the connection failed, stalled or timed out.
fn is_transient(e: &ureq::Error) -> bool {
    matches!(
        e,
        ureq::Error::StatusCode(500..=599)
            | ureq::Error::Io(_)
            | ureq::Error::Timeout(_)
            | ureq::Error::ConnectionFailed
            | ureq::Error::BodyStalled
    )
}

/// Calls `send` until it succeeds, fails with an error that is not
/// transient, or has been called `CREATE_ATTEMPTS` times. GitHub can act on
/// a request and still answer 500, so after each transient failure it waits
/// and asks `existing` whether the thing is there now; when it is, that is
/// the result and nothing is sent again.
fn send_with_retries<T>(
    what: &str,
    mut send: impl FnMut() -> Result<T, ureq::Error>,
    mut existing: impl FnMut() -> Option<T>,
    mut wait: impl FnMut(u32),
) -> Result<T, ureq::Error> {
    let mut attempt = 1;
    loop {
        match send() {
            Ok(v) => return Ok(v),
            Err(e) if attempt < CREATE_ATTEMPTS && is_transient(&e) => {
                wait(attempt);
                if let Some(v) = existing() {
                    eprintln!("{what}: {e}, but it had taken effect");
                    return Ok(v);
                }
                attempt += 1;
                eprintln!("{what}: {e}; trying again (attempt {attempt}/{CREATE_ATTEMPTS})");
            }
            Err(e) => return Err(e),
        }
    }
}

/// Map file extension to MIME type for GitHub asset uploads.
fn mime_from_extension(filename: &str) -> &'static str {
    match filename.rsplit('.').next().unwrap_or("") {
        "gz" | "tgz" => "application/gzip",
        "zip" => "application/zip",
        "tar" => "application/x-tar",
        "xz" => "application/x-xz",
        "bz2" => "application/x-bzip2",
        "zst" | "zstd" => "application/zstd",
        "deb" => "application/vnd.debian.binary-package",
        "rpm" => "application/x-rpm",
        "dmg" => "application/x-apple-diskimage",
        "msi" => "application/x-msi",
        "exe" => "application/vnd.microsoft.portable-executable",
        "sig" | "asc" => "application/pgp-signature",
        "sha512" => "text/plain",
        "json" => "application/json",
        "txt" | "md" => "text/plain",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn listed(tag: &str, draft: bool) -> ReleaseResponse {
        ReleaseResponse {
            id: 1,
            html_url: format!("https://github.com/o/r/releases/{tag}"),
            upload_url: String::new(),
            tag_name: tag.into(),
            draft,
            assets: Vec::new(),
        }
    }

    #[test]
    fn finds_a_draft_by_its_tag() {
        let releases = vec![
            listed("v2.0.0", false),
            listed("v1.1.0", true),
            listed("v1.0.0", false),
        ];
        assert_eq!(
            draft_for_tag(releases, "v1.1.0").unwrap().tag_name,
            "v1.1.0"
        );
    }

    #[test]
    fn a_published_release_is_not_taken_for_a_draft() {
        // The tag lookup already missed it, so a published match here would
        // be a different release.
        let releases = vec![listed("v1.0.0", false)];
        assert!(draft_for_tag(releases, "v1.0.0").is_none());
        assert!(draft_for_tag(vec![listed("v1.1.0", true)], "v1.2.0").is_none());
    }

    #[test]
    fn a_listed_release_parses() {
        let json = r#"[{"id":7,"html_url":"h","upload_url":"u{?name,label}","tag_name":"v1.0.0","draft":true,"assets":[]}]"#;
        let releases: Vec<ReleaseResponse> = serde_json::from_str(json).unwrap();
        assert!(draft_for_tag(releases, "v1.0.0").is_some());
    }

    #[test]
    fn retries_a_server_error_and_succeeds() {
        let calls = Cell::new(0);
        let waits = Cell::new(0);
        let got = send_with_retries(
            "test",
            || {
                calls.set(calls.get() + 1);
                if calls.get() == 1 {
                    Err(ureq::Error::StatusCode(500))
                } else {
                    Ok("created")
                }
            },
            || None,
            |_| waits.set(waits.get() + 1),
        );
        assert_eq!(got.unwrap(), "created");
        assert_eq!((calls.get(), waits.get()), (2, 1));
    }

    #[test]
    fn a_lost_answer_finds_what_was_created() {
        let calls = Cell::new(0);
        let got = send_with_retries(
            "test",
            || {
                calls.set(calls.get() + 1);
                Err::<&str, _>(ureq::Error::StatusCode(502))
            },
            || Some("already there"),
            |_| {},
        );
        assert_eq!(got.unwrap(), "already there");
        assert_eq!(calls.get(), 1, "sent again although the release exists");
    }

    #[test]
    fn a_client_error_is_not_retried() {
        let calls = Cell::new(0);
        let got = send_with_retries(
            "test",
            || {
                calls.set(calls.get() + 1);
                Err::<(), _>(ureq::Error::StatusCode(422))
            },
            || None,
            |_| panic!("waited after a client error"),
        );
        assert!(matches!(got, Err(ureq::Error::StatusCode(422))));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn gives_up_after_the_last_attempt() {
        let calls = Cell::new(0);
        let waits = Cell::new(Vec::new());
        let got = send_with_retries(
            "test",
            || {
                calls.set(calls.get() + 1);
                Err::<(), _>(ureq::Error::ConnectionFailed)
            },
            || None,
            |attempt| {
                let mut w = waits.take();
                w.push(attempt);
                waits.set(w);
            },
        );
        assert!(matches!(got, Err(ureq::Error::ConnectionFailed)));
        assert_eq!(calls.get(), CREATE_ATTEMPTS);
        assert_eq!(waits.take(), vec![1, 2]);
    }

    fn github_com_provider() -> GitHubProvider {
        GitHubProvider::new(
            "urmzd".into(),
            "sr".into(),
            "github.com".into(),
            "test-token".into(),
        )
    }

    fn ghes_provider() -> GitHubProvider {
        GitHubProvider::new(
            "org".into(),
            "repo".into(),
            "ghes.example.com".into(),
            "test-token".into(),
        )
    }

    #[test]
    fn test_api_url_github_com() {
        assert_eq!(github_com_provider().api_url(), "https://api.github.com");
    }

    #[test]
    fn test_api_url_ghes() {
        assert_eq!(ghes_provider().api_url(), "https://ghes.example.com/api/v3");
    }

    #[test]
    fn test_base_url() {
        assert_eq!(
            github_com_provider().base_url(),
            "https://github.com/urmzd/sr"
        );
        assert_eq!(
            ghes_provider().base_url(),
            "https://ghes.example.com/org/repo"
        );
    }

    #[test]
    fn test_compare_url() {
        let p = github_com_provider();
        assert_eq!(
            p.compare_url("v0.9.0", "v1.0.0").unwrap(),
            "https://github.com/urmzd/sr/compare/v0.9.0...v1.0.0"
        );
    }

    #[test]
    fn test_repo_url() {
        assert_eq!(
            github_com_provider().repo_url().unwrap(),
            "https://github.com/urmzd/sr"
        );
    }
}
