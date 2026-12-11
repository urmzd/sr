use semver::Version;
use serde::Serialize;

use crate::changelog::{ChangelogEntry, ChangelogFormatter};
use crate::commit::{CommitParser, ConventionalCommit, DefaultCommitClassifier};
use crate::config::{Config, PublishConfig};
use crate::error::ReleaseError;
use crate::git::GitRepository;
use crate::stages::{StageContext, default_pipeline};
use crate::version::{BumpLevel, apply_bump, apply_prerelease_bump, determine_bump};

/// The computed plan for a release, before execution.
///
/// One version, one tag, one release event. All packages in `packages` get
/// their version files bumped to the same `next_version`. The per-package
/// `commits` slice is path-partitioned for readable changelog sections only —
/// the global bump decision does not depend on paths.
#[derive(Debug, Serialize)]
pub struct ReleasePlan {
    pub current_version: Option<Version>,
    pub next_version: Version,
    pub bump: BumpLevel,
    pub commits: Vec<ConventionalCommit>,
    pub tag_name: String,
    pub floating_tag_name: Option<String>,
    pub prerelease: bool,
    /// The commit this release is locked to. Resolved once at plan time
    /// (HEAD, or an explicit `--base-ref`); every commit walk is bounded by
    /// it and the release tag targets it (plus the release commit created on
    /// top of it) — never whatever the branch tip happens to be later.
    pub base_sha: String,
    /// Per-package breakdown (stable order = `config.packages`). Used by
    /// stages that iterate packages (Bump, Build, UploadManifest) and by the
    /// changelog formatter for optional per-package sectioning.
    pub packages: Vec<PackagePlan>,
}

/// A per-package slice of a release plan. Every package in `config.packages`
/// produces one `PackagePlan`, even if no commits touched its path.
#[derive(Debug, Clone, Serialize)]
pub struct PackagePlan {
    pub path: String,
    /// Manifest files to bump (resolved via `Config::version_files_for`).
    pub version_files: Vec<String>,
    /// Artifact glob patterns declared for this package.
    pub artifacts: Vec<String>,
    /// Commits whose files fall under this package's path (for changelog
    /// sectioning). Empty for the root package (`path == "."`) when more than
    /// one package is configured, to avoid double-counting.
    pub commits: Vec<ConventionalCommit>,
}

/// Orchestrates the release flow.
pub trait ReleaseStrategy: Send + Sync {
    /// Compute the release plan without executing it or mutating files.
    /// Used by `sr plan`.
    fn plan(&self) -> Result<ReleasePlan, ReleaseError>;

    /// Write release-local state to disk (version_files + changelog) but
    /// do not commit, tag, push, or publish. Idempotent: running twice
    /// leaves the same files. Used by `sr prepare`.
    ///
    /// Downstream CI jobs read the bumped manifests (e.g. `cargo build`
    /// picks up the new `CARGO_PKG_VERSION`) so produced artifacts embed
    /// the correct version, then `sr release` finishes the reconciliation.
    fn prepare(&self, plan: &ReleasePlan, dry_run: bool) -> Result<(), ReleaseError>;

    /// Apply the plan: commit + tag + push + create release + upload +
    /// publish. Idempotent at each stage; safe to re-run.
    fn execute(&self, plan: &ReleasePlan, dry_run: bool) -> Result<(), ReleaseError>;

    /// Finish a release that was tagged but never completed.
    ///
    /// `plan` reports `NoCommits` once a version is tagged, so a release
    /// that died after tagging (release object, asset upload, or publish
    /// failed) would otherwise never be picked up again. When the base
    /// is the latest tag's commit or the parent of its generated release
    /// commit, this runs the outstanding stages from the tagged checkout.
    /// No new commit or tag is created.
    ///
    /// Returns the tagged release's plan when something was outstanding
    /// (and, unless `dry_run`, has now been done). Returns `None` when the
    /// base commit does not match the latest tag, or that release is already
    /// complete as far as sr can observe.
    fn resume(&self, dry_run: bool) -> Result<Option<ReleasePlan>, ReleaseError>;
}

/// Abstraction over a remote VCS provider (e.g. GitHub, GitLab).
pub trait VcsProvider: Send + Sync {
    /// Create a release on the remote VCS.
    fn create_release(
        &self,
        tag: &str,
        name: &str,
        body: &str,
        prerelease: bool,
        draft: bool,
    ) -> Result<String, ReleaseError>;

    /// Generate a compare URL between two refs.
    fn compare_url(&self, base: &str, head: &str) -> Result<String, ReleaseError>;

    /// Check if a release already exists for the given tag.
    fn release_exists(&self, tag: &str) -> Result<bool, ReleaseError>;

    /// Delete a release by tag.
    fn delete_release(&self, tag: &str) -> Result<(), ReleaseError>;

    /// Return the base URL of the repository (e.g. `https://github.com/owner/repo`).
    fn repo_url(&self) -> Option<String> {
        None
    }

    /// Update an existing release (name and body) using PATCH semantics,
    /// preserving any previously uploaded assets.
    fn update_release(
        &self,
        _tag: &str,
        _name: &str,
        _body: &str,
        _prerelease: bool,
        _draft: bool,
    ) -> Result<String, ReleaseError> {
        Err(ReleaseError::Vcs(
            "update_release not implemented for this provider".into(),
        ))
    }

    /// Upload asset files to an existing release identified by tag.
    fn upload_assets(&self, _tag: &str, _files: &[&str]) -> Result<(), ReleaseError> {
        Ok(())
    }

    /// List the basenames of assets currently attached to the release for `tag`.
    /// Returns `Ok(vec![])` for providers that don't support asset listing.
    /// Used by the idempotent upload path to skip assets already present.
    fn list_assets(&self, _tag: &str) -> Result<Vec<String>, ReleaseError> {
        Ok(Vec::new())
    }

    /// Fetch the content of a named asset on the release for `tag`.
    /// Returns `Ok(None)` if the asset doesn't exist or the provider doesn't
    /// support it. Unused today — retained on the trait for future readers.
    fn fetch_asset(&self, _tag: &str, _name: &str) -> Result<Option<Vec<u8>>, ReleaseError> {
        Ok(None)
    }

    /// Verify that a release exists and is in the expected state after creation.
    fn verify_release(&self, _tag: &str) -> Result<(), ReleaseError> {
        Ok(())
    }
}

/// A no-op VcsProvider that silently succeeds. Used when no remote VCS
/// (e.g. GitHub) is configured.
pub struct NoopVcsProvider;

impl VcsProvider for NoopVcsProvider {
    fn create_release(
        &self,
        _tag: &str,
        _name: &str,
        _body: &str,
        _prerelease: bool,
        _draft: bool,
    ) -> Result<String, ReleaseError> {
        Ok(String::new())
    }

    fn compare_url(&self, _base: &str, _head: &str) -> Result<String, ReleaseError> {
        Ok(String::new())
    }

    fn release_exists(&self, _tag: &str) -> Result<bool, ReleaseError> {
        Ok(false)
    }

    fn delete_release(&self, _tag: &str) -> Result<(), ReleaseError> {
        Ok(())
    }
}

/// Concrete release strategy implementing the trunk-based release flow.
pub struct TrunkReleaseStrategy<G, V, C, F> {
    pub git: G,
    pub vcs: V,
    pub parser: C,
    pub formatter: F,
    pub config: Config,
    /// Pre-release identifier resolved from the active channel (None = stable).
    pub prerelease_id: Option<String>,
    /// Whether the GitHub release should be created as a draft.
    pub draft: bool,
    /// Explicit base ref to release (e.g. a CI-provided commit SHA).
    /// None = lock to HEAD at plan time.
    pub base_ref: Option<String>,
}

impl<G, V, C, F> TrunkReleaseStrategy<G, V, C, F>
where
    G: GitRepository,
    V: VcsProvider,
    C: CommitParser,
    F: ChangelogFormatter,
{
    fn format_changelog(&self, plan: &ReleasePlan) -> Result<String, ReleaseError> {
        let today = today_string();
        let compare_url = match &plan.current_version {
            Some(v) => {
                let base = format!("{}{v}", self.config.git.tag_prefix);
                self.vcs
                    .compare_url(&base, &plan.tag_name)
                    .ok()
                    .filter(|s| !s.is_empty())
            }
            None => None,
        };
        let package_sections: Vec<crate::changelog::PackageSection> = plan
            .packages
            .iter()
            .map(|pp| crate::changelog::PackageSection {
                path: pp.path.clone(),
                commits: pp.commits.clone(),
            })
            .collect();
        let entry = ChangelogEntry {
            version: plan.next_version.to_string(),
            date: today,
            commits: plan.commits.clone(),
            compare_url,
            repo_url: self.vcs.repo_url(),
            package_sections,
        };
        self.formatter.format(&[entry])
    }

    /// Verify the working tree is still at the plan's locked base commit.
    ///
    /// Prepare and execute mutate the working tree (version bumps) and build
    /// the release commit on top of HEAD — if HEAD is no longer the planned
    /// base, those writes would target a different commit's tree. This never
    /// fires for queued CI releases (each run checks out its own SHA); it
    /// catches a checkout that moved underneath sr, or a `--base-ref` that
    /// doesn't match the checkout.
    fn ensure_at_base(&self, plan: &ReleasePlan) -> Result<(), ReleaseError> {
        let head = self.git.head_sha()?;
        if head != plan.base_sha {
            return Err(ReleaseError::BaseRefMoved {
                expected: plan.base_sha.clone(),
                actual: head,
            });
        }
        Ok(())
    }

    /// Rebuild the plan of the release tagged at or directly after the base.
    ///
    /// `None` unless the tag `plan` measures from is the base commit, or
    /// sr's release commit made directly on it: a CI re-run checks out the
    /// commit the release run started from, one below the tag. The plan's
    /// `base_sha` is always the tagged commit, because the tree being
    /// published must be the tagged tree; `resume` moves the checkout there.
    fn tagged_plan(&self, base_sha: &str) -> Result<Option<ReleasePlan>, ReleaseError> {
        // Same reference tag as `plan`: latest stable for a stable release,
        // latest of any kind for a pre-release.
        let all_tags = self.git.all_tags(&self.config.git.tag_prefix)?;
        let latest_any = all_tags.len().checked_sub(1);
        let idx = if self.prerelease_id.is_some() {
            latest_any
        } else {
            all_tags
                .iter()
                .rposition(|t| t.version.pre.is_empty())
                .or(latest_any)
        };
        let Some(idx) = idx else {
            return Ok(None);
        };
        let tag = &all_tags[idx];
        if tag.sha != base_sha
            && !self.git.is_direct_child_with_message(
                &tag.sha,
                base_sha,
                &release_commit_message(&tag.name),
            )?
        {
            return Ok(None);
        }

        // The tag this release was itself measured from.
        let is_prerelease = !tag.version.pre.is_empty();
        let earlier = &all_tags[..idx];
        let previous = if is_prerelease {
            earlier.last()
        } else {
            earlier
                .iter()
                .rev()
                .find(|t| t.version.pre.is_empty())
                .or(earlier.last())
        };
        let from_sha = previous.map(|t| t.sha.as_str());

        let skip_patterns = &self.config.git.skip_patterns;
        let commits: Vec<ConventionalCommit> = self
            .git
            .commits_between(from_sha, &tag.sha)?
            .iter()
            .filter(|c| !c.message.starts_with("chore(release):"))
            .filter(|c| !skip_patterns.iter().any(|p| c.message.contains(p.as_str())))
            .filter_map(|c| self.parser.parse(c).ok())
            .collect();
        let packages = self.build_package_plans(from_sha, &tag.sha, &commits)?;

        // The bump already happened; read it off the two versions.
        let zero = Version::new(0, 0, 0);
        let from_version = previous.map(|t| &t.version).unwrap_or(&zero);
        let bump = if from_version.major != tag.version.major {
            BumpLevel::Major
        } else if from_version.minor != tag.version.minor {
            BumpLevel::Minor
        } else {
            BumpLevel::Patch
        };

        let floating_tag_name = if self.config.git.floating_tag && !is_prerelease {
            Some(format!(
                "{}{}",
                self.config.git.tag_prefix, tag.version.major
            ))
        } else {
            None
        };

        Ok(Some(ReleasePlan {
            current_version: previous.map(|t| t.version.clone()),
            next_version: tag.version.clone(),
            bump,
            commits,
            tag_name: tag.name.clone(),
            floating_tag_name,
            prerelease: is_prerelease,
            base_sha: tag.sha.clone(),
            packages,
        }))
    }

    /// Render the release name from the configured template, or fall back to the tag name.
    fn release_name(&self, plan: &ReleasePlan) -> String {
        if let Some(ref template_str) = self.config.vcs.github.release_name_template {
            let mut env = minijinja::Environment::new();
            if env.add_template("release_name", template_str).is_ok()
                && let Ok(tmpl) = env.get_template("release_name")
                && let Ok(rendered) = tmpl.render(minijinja::context! {
                    version => plan.next_version.to_string(),
                    tag_name => &plan.tag_name,
                    tag_prefix => &self.config.git.tag_prefix,
                })
            {
                return rendered;
            }
            eprintln!("warning: invalid release_name_template, falling back to tag name");
        }
        plan.tag_name.clone()
    }

    /// Build the per-package breakdown for a release plan. Each package gets
    /// the commits whose files fall under its `path` (via the git repo's
    /// path filter). The root package (`.`) is treated as "everything else" —
    /// it gets commits that didn't fall under any other configured package —
    /// so that setups mixing root and sub-packages don't double-count.
    fn build_package_plans(
        &self,
        from_sha: Option<&str>,
        base_sha: &str,
        all_conventional: &[ConventionalCommit],
    ) -> Result<Vec<PackagePlan>, ReleaseError> {
        let packages = &self.config.packages;

        // Fast path: single package. All commits belong to it.
        if packages.len() == 1 {
            let pkg = &packages[0];
            return Ok(vec![PackagePlan {
                path: pkg.path.clone(),
                version_files: self.config.version_files_for(pkg),
                artifacts: pkg.artifacts.clone(),
                commits: all_conventional.to_vec(),
            }]);
        }

        // Multi-package: attribute commits by path. For each non-root package,
        // ask git for commits touching its path and match back to our
        // already-parsed ConventionalCommits by SHA.
        let skip_patterns = &self.config.git.skip_patterns;
        let mut plans: Vec<PackagePlan> = Vec::with_capacity(packages.len());
        let mut attributed_shas: std::collections::HashSet<String> =
            std::collections::HashSet::new();

        // Reserve the root-package slot to fill last (it catches unattributed commits).
        let root_index = packages.iter().position(|p| p.path == ".");

        for (idx, pkg) in packages.iter().enumerate() {
            if Some(idx) == root_index {
                plans.push(PackagePlan {
                    path: pkg.path.clone(),
                    version_files: self.config.version_files_for(pkg),
                    artifacts: pkg.artifacts.clone(),
                    commits: Vec::new(), // filled in after loop
                });
                continue;
            }

            let raw = self
                .git
                .commits_between_in_path(from_sha, base_sha, &pkg.path)?;
            let pkg_shas: std::collections::HashSet<&str> =
                raw.iter().map(|c| c.sha.as_str()).collect();
            let pkg_commits: Vec<ConventionalCommit> = all_conventional
                .iter()
                .filter(|c| pkg_shas.contains(c.sha.as_str()))
                .filter(|c| !c.description.is_empty())
                .filter(|c| {
                    !skip_patterns
                        .iter()
                        .any(|p| c.description.contains(p.as_str()))
                })
                .cloned()
                .collect();

            for c in &pkg_commits {
                attributed_shas.insert(c.sha.clone());
            }

            plans.push(PackagePlan {
                path: pkg.path.clone(),
                version_files: self.config.version_files_for(pkg),
                artifacts: pkg.artifacts.clone(),
                commits: pkg_commits,
            });
        }

        // Fill the root package's commits with everything not attributed to
        // a sub-package. If there is no root package, unattributed commits
        // still contribute to the global bump but won't appear in any
        // per-package section.
        if let Some(idx) = root_index {
            let unattributed: Vec<ConventionalCommit> = all_conventional
                .iter()
                .filter(|c| !attributed_shas.contains(c.sha.as_str()))
                .cloned()
                .collect();
            plans[idx].commits = unattributed;
        }

        Ok(plans)
    }
}

impl<G, V, C, F> ReleaseStrategy for TrunkReleaseStrategy<G, V, C, F>
where
    G: GitRepository,
    V: VcsProvider,
    C: CommitParser,
    F: ChangelogFormatter,
{
    fn plan(&self) -> Result<ReleasePlan, ReleaseError> {
        let is_prerelease = self.prerelease_id.is_some();

        // Lock the base commit first. Everything below — commit walks, the
        // tag target, the pushed ref — is pinned to this SHA so a branch
        // that moves while the release runs cannot change what is released.
        let base_sha = match &self.base_ref {
            Some(r) => self.git.resolve_ref(r)?,
            None => self.git.head_sha()?,
        };

        // State model: the tag is the only source of truth. Prior releases
        // — complete, partial, or abandoned — are archaeology. We compute
        // the next release relative to the latest tag and move forward.
        // Stable releases use the latest stable tag; pre-releases use the
        // latest tag of any kind (stable or pre) so the pre-release counter
        // doesn't collide with earlier pre-release tags.
        let all_tags = self.git.all_tags(&self.config.git.tag_prefix)?;
        let latest_stable = all_tags.iter().rev().find(|t| t.version.pre.is_empty());
        let latest_any = all_tags.last();

        let tag_info = if is_prerelease {
            latest_any
        } else {
            latest_stable.or(latest_any)
        };

        let (current_version, from_sha) = match tag_info {
            Some(info) => (Some(info.version.clone()), Some(info.sha.as_str())),
            None => (None, None),
        };

        // Scan commits repo-wide, bounded by the locked base — never HEAD,
        // which may have moved since. Strict monorepo model: one version for
        // all packages, so the global bump is decided over every commit since
        // the last tag — not filtered by package path. Per-package path
        // attribution happens later, for changelog sectioning only.
        let raw_commits = self.git.commits_between(from_sha, &base_sha)?;

        if raw_commits.is_empty() {
            let (tag, sha) = match tag_info {
                Some(info) => (info.name.clone(), info.sha.clone()),
                None => ("(none)".into(), "(none)".into()),
            };
            return Err(ReleaseError::NoCommits { tag, sha });
        }

        let skip_patterns = &self.config.git.skip_patterns;
        let conventional_commits: Vec<ConventionalCommit> = raw_commits
            .iter()
            .filter(|c| !c.message.starts_with("chore(release):"))
            .filter(|c| !skip_patterns.iter().any(|p| c.message.contains(p.as_str())))
            .filter_map(|c| self.parser.parse(c).ok())
            .collect();

        let classifier = DefaultCommitClassifier::new(self.config.commit.types.into_commit_types());
        let tag_for_err = tag_info
            .map(|i| i.name.clone())
            .unwrap_or_else(|| "(none)".into());
        let commit_count = conventional_commits.len();
        let bump = match determine_bump(&conventional_commits, &classifier) {
            Some(b) => b,
            None => {
                return Err(ReleaseError::NoBump {
                    tag: tag_for_err,
                    commit_count,
                });
            }
        };

        let package_plans = self.build_package_plans(from_sha, &base_sha, &conventional_commits)?;

        // For pre-releases, base the version on the latest *stable* tag
        let base_version = if is_prerelease {
            latest_stable
                .map(|t| t.version.clone())
                .or(current_version.clone())
                .unwrap_or(Version::new(0, 0, 0))
        } else {
            current_version.clone().unwrap_or(Version::new(0, 0, 0))
        };

        // v0 protection: downshift Major → Minor when version is 0.x.y
        // to prevent accidentally bumping to v1. Disable with git.v0_protection: false.
        let bump =
            if base_version.major == 0 && bump == BumpLevel::Major && self.config.git.v0_protection
            {
                eprintln!(
                    "v0 protection: breaking change detected at v{base_version}, \
                     downshifting major → minor (set git.v0_protection: false to bump to v1)"
                );
                BumpLevel::Minor
            } else {
                bump
            };

        let next_version = if let Some(ref prerelease_id) = self.prerelease_id {
            let existing_versions: Vec<Version> =
                all_tags.iter().map(|t| t.version.clone()).collect();
            apply_prerelease_bump(&base_version, bump, prerelease_id, &existing_versions)
        } else {
            apply_bump(&base_version, bump)
        };

        let tag_name = format!("{}{next_version}", self.config.git.tag_prefix);

        // Don't update floating tags for pre-releases
        let floating_tag_name = if self.config.git.floating_tag && !is_prerelease {
            Some(format!(
                "{}{}",
                self.config.git.tag_prefix, next_version.major
            ))
        } else {
            None
        };

        Ok(ReleasePlan {
            current_version,
            next_version,
            bump,
            commits: conventional_commits,
            tag_name,
            floating_tag_name,
            prerelease: is_prerelease,
            base_sha,
            packages: package_plans,
        })
    }

    fn prepare(&self, plan: &ReleasePlan, dry_run: bool) -> Result<(), ReleaseError> {
        self.ensure_at_base(plan)?;
        let version_str = plan.next_version.to_string();
        let changelog_body = self.format_changelog(plan)?;
        let release_name = self.release_name(plan);

        let env = release_env(&version_str, &plan.tag_name);
        let env_refs: Vec<(&str, &str)> =
            env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();

        let mut ctx = StageContext {
            plan,
            config: &self.config,
            git: &self.git,
            vcs: &self.vcs,
            changelog_body: &changelog_body,
            release_name: &release_name,
            version_str: &version_str,
            hooks_env: &env_refs,
            dry_run,
            sign_tags: self.config.git.sign_tags,
            draft: self.draft,
            bumped_files: Vec::new(),
            release_sha: plan.base_sha.clone(),
        };

        // Only the Bump stage: writes manifests + changelog, nothing else.
        let bump = crate::stages::bump::Bump;
        if !crate::stages::Stage::is_complete(&bump, &ctx)? {
            crate::stages::Stage::run(&bump, &mut ctx)?;
        }

        if dry_run {
            eprintln!("[dry-run] Changelog:\n{changelog_body}");
        } else {
            eprintln!(
                "Prepared {} (bumped {} file(s))",
                plan.tag_name,
                ctx.bumped_files.len()
            );
        }
        Ok(())
    }

    fn execute(&self, plan: &ReleasePlan, dry_run: bool) -> Result<(), ReleaseError> {
        self.ensure_at_base(plan)?;
        let version_str = plan.next_version.to_string();
        let changelog_body = self.format_changelog(plan)?;
        let release_name = self.release_name(plan);

        let env = release_env(&version_str, &plan.tag_name);
        let env_refs: Vec<(&str, &str)> =
            env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();

        let mut ctx = StageContext {
            plan,
            config: &self.config,
            git: &self.git,
            vcs: &self.vcs,
            changelog_body: &changelog_body,
            release_name: &release_name,
            version_str: &version_str,
            hooks_env: &env_refs,
            dry_run,
            sign_tags: self.config.git.sign_tags,
            draft: self.draft,
            bumped_files: Vec::new(),
            release_sha: plan.base_sha.clone(),
        };

        for stage in default_pipeline() {
            if !stage.is_complete(&ctx)? {
                stage.run(&mut ctx)?;
            }
        }

        if dry_run {
            eprintln!("[dry-run] Changelog:\n{changelog_body}");
        } else {
            eprintln!("Released {}", plan.tag_name);
        }
        Ok(())
    }

    fn resume(&self, dry_run: bool) -> Result<Option<ReleasePlan>, ReleaseError> {
        let head = self.git.head_sha()?;
        let base_sha = match &self.base_ref {
            Some(r) => self.git.resolve_ref(r)?,
            None => head.clone(),
        };
        let Some(plan) = self.tagged_plan(&base_sha)? else {
            return Ok(None);
        };
        if head != base_sha {
            return Err(ReleaseError::BaseRefMoved {
                expected: base_sha,
                actual: head,
            });
        }
        let version_str = plan.next_version.to_string();
        let changelog_body = self.format_changelog(&plan)?;
        let release_name = self.release_name(&plan);

        let env = release_env(&version_str, &plan.tag_name);
        let env_refs: Vec<(&str, &str)> =
            env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();

        let mut ctx = StageContext {
            plan: &plan,
            config: &self.config,
            git: &self.git,
            vcs: &self.vcs,
            changelog_body: &changelog_body,
            release_name: &release_name,
            version_str: &version_str,
            hooks_env: &env_refs,
            dry_run,
            sign_tags: self.config.git.sign_tags,
            draft: self.draft,
            bumped_files: Vec::new(),
            release_sha: plan.base_sha.clone(),
        };

        // Read actual state. Only definite evidence starts a resume, so a
        // complete release stays a no-op. The lookup finds a draft by its
        // tag too, so a draft release resumes the same way.
        let release_missing = !self.vcs.release_exists(&plan.tag_name)?;
        let assets_missing = crate::stages::upload::missing_from_release(&ctx)?;
        let mut unpublished = Vec::new();
        if !release_missing && assets_missing.is_empty() {
            if head == plan.base_sha {
                unpublished.extend(self.config.packages.iter().filter(|package| {
                    crate::publish::publish_needed(package, &version_str, &plan.tag_name, &env_refs)
                }));
            } else if self.config.packages.iter().any(|package| {
                !matches!(
                    package.publish,
                    None | Some(PublishConfig::Go | PublishConfig::Custom { check: None, .. })
                )
            }) {
                // A publisher may read manifests or scripts to determine
                // registry state. Probe the tagged files without moving HEAD.
                self.git
                    .with_detached_checkout(&plan.base_sha, &mut |directory| {
                        unpublished.extend(self.config.packages.iter().filter(|package| {
                            crate::publish::publish_needed_in(
                                directory,
                                package,
                                &version_str,
                                &plan.tag_name,
                                &env_refs,
                            )
                        }));
                    })?;
            }
        }

        if !release_missing && assets_missing.is_empty() && unpublished.is_empty() {
            return Ok(None);
        }

        if head != plan.base_sha {
            if dry_run {
                eprintln!(
                    "[dry-run] Would move the checkout from {} to {}, the release commit of {}",
                    short_sha(&head),
                    short_sha(&plan.base_sha),
                    plan.tag_name
                );
            } else {
                let changelog = self
                    .config
                    .changelog
                    .file
                    .as_deref()
                    .map(|path| (path, version_str.as_str()));
                self.git
                    .fast_forward_to(&base_sha, &plan.base_sha, changelog)?;
                eprintln!(
                    "Moved the checkout from {} to {}, the release commit of {}",
                    short_sha(&head),
                    short_sha(&plan.base_sha),
                    plan.tag_name
                );
            }
        }
        if !dry_run {
            self.ensure_at_base(&plan)?;
        }

        let mut outstanding: Vec<String> = Vec::new();
        if release_missing {
            outstanding.push("release object".into());
        }
        if !assets_missing.is_empty() {
            outstanding.push(format!("{} asset(s)", assets_missing.len()));
        }
        if !unpublished.is_empty() {
            let packages = unpublished
                .iter()
                .map(|package| package.path.as_str())
                .collect::<Vec<_>>();
            outstanding.push(format!("publish ({})", packages.join(", ")));
        }
        eprintln!(
            "{} is tagged at this commit but incomplete: missing {}. Resuming.",
            plan.tag_name,
            outstanding.join(", ")
        );

        // The tail of the pipeline, from the first stage that can be
        // outstanding once the tag is on the remote. A missing release
        // object means the run died before or at release creation, so the
        // floating tag may not have moved either.
        let mut stages: Vec<Box<dyn crate::stages::Stage>> = Vec::new();
        if release_missing {
            stages.push(Box::new(crate::stages::tag::FloatingTag));
            stages.push(Box::new(crate::stages::vcs_release::CreateOrUpdateRelease));
        }
        if !assets_missing.is_empty() {
            stages.push(Box::new(crate::stages::upload::UploadArtifacts));
        }
        stages.push(Box::new(crate::stages::verify::VerifyRelease));
        stages.push(Box::new(crate::stages::publish::Publish));

        for stage in stages {
            if !stage.is_complete(&ctx)? {
                stage.run(&mut ctx)?;
            }
        }

        if !dry_run {
            eprintln!("Resumed {}", plan.tag_name);
        }
        Ok(Some(plan))
    }
}

pub(crate) fn release_commit_message(tag: &str) -> String {
    format!("chore(release): {tag} [skip ci]")
}

/// The first 7 characters of a commit SHA, for messages.
fn short_sha(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

/// Build release env vars as owned strings.
fn release_env(version: &str, tag: &str) -> Vec<(String, String)> {
    vec![
        ("SR_VERSION".into(), version.into()),
        ("SR_TAG".into(), tag.into()),
    ]
}

/// Verify each listed path exists on disk and return them in a
/// deduplicated, sorted order. No glob expansion: users must list every
/// file they want staged/uploaded explicitly so the config's declaration
/// matches reality 1:1.
pub(crate) fn resolve_paths(paths: &[String]) -> Result<Vec<String>, String> {
    let mut files = std::collections::BTreeSet::new();
    for p in paths {
        let pb = std::path::Path::new(p);
        if !pb.exists() {
            return Err(format!("path does not exist: {p}"));
        }
        if !pb.is_file() {
            return Err(format!("not a file: {p}"));
        }
        files.insert(p.clone());
    }
    Ok(files.into_iter().collect())
}

/// Check which of the listed paths exist as files. Returns (existing, missing).
/// Used by preview paths (`relstate plan`) where missing files are diagnostic,
/// not errors.
pub(crate) fn partition_paths(paths: &[String]) -> (Vec<String>, Vec<String>) {
    let mut existing = Vec::new();
    let mut missing = Vec::new();
    for p in paths {
        let pb = std::path::Path::new(p);
        if pb.is_file() {
            existing.push(p.clone());
        } else {
            missing.push(p.clone());
        }
    }
    existing.sort();
    existing.dedup();
    (existing, missing)
}

pub fn today_string() -> String {
    // Portable date calculation from UNIX epoch (no external deps or subprocess).
    // Uses Howard Hinnant's civil_from_days algorithm.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let z = secs / 86400 + 719468;
    let era = (if z >= 0 { z } else { z - 146096 }) / 146097;
    let doe = (z - era * 146097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };

    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::changelog::DefaultChangelogFormatter;
    use crate::commit::{Commit, TypedCommitParser};
    use crate::config::{
        ChangelogConfig, Config, GitConfig, PackageConfig, default_changelog_groups,
    };
    use crate::git::{GitRepository, PushOutcome, TagInfo};

    // --- Fakes ---

    struct FakeGit {
        tags: Vec<TagInfo>,
        commits: Vec<Commit>,
        /// Commits returned when path filtering is active (None = fall back to `commits`).
        path_commits: Option<Vec<Commit>>,
        head: Mutex<String>,
        /// SHA assigned to the release commit made by stage_and_commit.
        commit_sha: String,
        created_tags: Mutex<Vec<(String, String)>>,
        pushed_tags: Mutex<Vec<String>>,
        committed: Mutex<Vec<(Vec<String>, String)>>,
        pushed_shas: Mutex<Vec<String>>,
        force_created_tags: Mutex<Vec<(String, String)>>,
        force_pushed_tags: Mutex<Vec<String>>,
        /// Ranges requested via commits_between (from, to).
        between_calls: Mutex<Vec<(Option<String>, String)>>,
        /// When true, push() reports a non-fast-forward rejection.
        reject_push: bool,
        /// Targets passed to fast_forward_to.
        fast_forwards: Mutex<Vec<String>>,
        /// Exact answers for specific (from, to) ranges; any other range
        /// returns `commits`.
        ranges: Vec<(Option<String>, String, Vec<Commit>)>,
    }

    impl FakeGit {
        fn new(tags: Vec<TagInfo>, commits: Vec<Commit>) -> Self {
            let head = tags
                .last()
                .map(|t| t.sha.clone())
                .unwrap_or_else(|| "0".repeat(40));
            Self {
                tags,
                commits,
                path_commits: None,
                head: Mutex::new(head),
                commit_sha: "f".repeat(40),
                created_tags: Mutex::new(Vec::new()),
                pushed_tags: Mutex::new(Vec::new()),
                committed: Mutex::new(Vec::new()),
                pushed_shas: Mutex::new(Vec::new()),
                force_created_tags: Mutex::new(Vec::new()),
                force_pushed_tags: Mutex::new(Vec::new()),
                between_calls: Mutex::new(Vec::new()),
                reject_push: false,
                fast_forwards: Mutex::new(Vec::new()),
                ranges: Vec::new(),
            }
        }

        fn set_head(&self, sha: &str) {
            *self.head.lock().unwrap() = sha.to_string();
        }
    }

    impl GitRepository for FakeGit {
        fn latest_tag(&self, _prefix: &str) -> Result<Option<TagInfo>, ReleaseError> {
            Ok(self.tags.last().cloned())
        }

        fn commits_since(&self, _from: Option<&str>) -> Result<Vec<Commit>, ReleaseError> {
            Ok(self.commits.clone())
        }

        fn create_tag(
            &self,
            name: &str,
            _message: &str,
            _sign: bool,
            target: &str,
        ) -> Result<(), ReleaseError> {
            self.created_tags
                .lock()
                .unwrap()
                .push((name.to_string(), target.to_string()));
            Ok(())
        }

        fn push_tag(&self, name: &str) -> Result<(), ReleaseError> {
            self.pushed_tags.lock().unwrap().push(name.to_string());
            Ok(())
        }

        fn stage_and_commit(
            &self,
            paths: &[&str],
            message: &str,
        ) -> Result<Option<String>, ReleaseError> {
            self.committed.lock().unwrap().push((
                paths.iter().map(|s| s.to_string()).collect(),
                message.to_string(),
            ));
            // Mirror real git: the release commit becomes the new HEAD.
            self.set_head(&self.commit_sha);
            Ok(Some(self.commit_sha.clone()))
        }

        fn push(&self, sha: &str) -> Result<PushOutcome, ReleaseError> {
            self.pushed_shas.lock().unwrap().push(sha.to_string());
            if self.reject_push {
                Ok(PushOutcome::Rejected)
            } else {
                Ok(PushOutcome::Pushed)
            }
        }

        fn tag_exists(&self, name: &str) -> Result<bool, ReleaseError> {
            Ok(self
                .created_tags
                .lock()
                .unwrap()
                .iter()
                .any(|(n, _)| n == name))
        }

        fn remote_tag_exists(&self, name: &str) -> Result<bool, ReleaseError> {
            Ok(self.pushed_tags.lock().unwrap().contains(&name.to_string()))
        }

        fn all_tags(&self, _prefix: &str) -> Result<Vec<TagInfo>, ReleaseError> {
            Ok(self.tags.clone())
        }

        fn commits_between(
            &self,
            from: Option<&str>,
            to: &str,
        ) -> Result<Vec<Commit>, ReleaseError> {
            self.between_calls
                .lock()
                .unwrap()
                .push((from.map(|s| s.to_string()), to.to_string()));
            if let Some((_, _, commits)) = self
                .ranges
                .iter()
                .find(|(f, t, _)| f.as_deref() == from && t == to)
            {
                return Ok(commits.clone());
            }
            Ok(self.commits.clone())
        }

        fn tag_date(&self, _tag_name: &str) -> Result<String, ReleaseError> {
            Ok("2026-01-01".into())
        }

        fn force_create_tag(&self, name: &str, target: &str) -> Result<(), ReleaseError> {
            self.force_created_tags
                .lock()
                .unwrap()
                .push((name.to_string(), target.to_string()));
            Ok(())
        }

        fn force_push_tag(&self, name: &str) -> Result<(), ReleaseError> {
            self.force_pushed_tags
                .lock()
                .unwrap()
                .push(name.to_string());
            Ok(())
        }

        fn head_sha(&self) -> Result<String, ReleaseError> {
            Ok(self.head.lock().unwrap().clone())
        }

        fn is_direct_child_with_message(
            &self,
            sha: &str,
            parent: &str,
            message: &str,
        ) -> Result<bool, ReleaseError> {
            Ok(self.ranges.iter().any(|(from, to, commits)| {
                from.as_deref() == Some(parent)
                    && to == sha
                    && matches!(commits.as_slice(), [commit] if commit.sha == sha && commit.message == message)
            }))
        }

        fn fast_forward_to(
            &self,
            _base_sha: &str,
            sha: &str,
            _changelog: Option<(&str, &str)>,
        ) -> Result<(), ReleaseError> {
            self.fast_forwards.lock().unwrap().push(sha.to_string());
            self.set_head(sha);
            Ok(())
        }

        fn resolve_ref(&self, ref_name: &str) -> Result<String, ReleaseError> {
            // Full SHAs resolve to themselves; anything else acts like HEAD.
            if ref_name.len() == 40 && ref_name.chars().all(|c| c.is_ascii_hexdigit()) {
                Ok(ref_name.to_string())
            } else {
                self.head_sha()
            }
        }

        fn commits_since_in_path(
            &self,
            _from: Option<&str>,
            _path: &str,
        ) -> Result<Vec<Commit>, ReleaseError> {
            Ok(self
                .path_commits
                .clone()
                .unwrap_or_else(|| self.commits.clone()))
        }

        fn commits_between_in_path(
            &self,
            _from: Option<&str>,
            _to: &str,
            _path: &str,
        ) -> Result<Vec<Commit>, ReleaseError> {
            Ok(self
                .path_commits
                .clone()
                .unwrap_or_else(|| self.commits.clone()))
        }
    }

    struct FakeVcs {
        releases: Mutex<Vec<(String, String)>>,
        deleted_releases: Mutex<Vec<String>>,
        uploaded_assets: Mutex<Vec<(String, Vec<String>)>>,
        /// (tag, basename) → bytes. Populated by upload_assets when the file
        /// on disk is readable; consumed by fetch_asset and list_assets to
        /// simulate GitHub's release-assets view.
        stored_assets: Mutex<Vec<(String, String, Vec<u8>)>>,
    }

    impl FakeVcs {
        fn new() -> Self {
            Self {
                releases: Mutex::new(Vec::new()),
                deleted_releases: Mutex::new(Vec::new()),
                uploaded_assets: Mutex::new(Vec::new()),
                stored_assets: Mutex::new(Vec::new()),
            }
        }
    }

    impl VcsProvider for FakeVcs {
        fn create_release(
            &self,
            tag: &str,
            _name: &str,
            body: &str,
            _prerelease: bool,
            _draft: bool,
        ) -> Result<String, ReleaseError> {
            self.releases
                .lock()
                .unwrap()
                .push((tag.to_string(), body.to_string()));
            Ok(format!("https://github.com/test/release/{tag}"))
        }

        fn compare_url(&self, base: &str, head: &str) -> Result<String, ReleaseError> {
            Ok(format!("https://github.com/test/compare/{base}...{head}"))
        }

        fn release_exists(&self, tag: &str) -> Result<bool, ReleaseError> {
            Ok(self.releases.lock().unwrap().iter().any(|(t, _)| t == tag))
        }

        fn delete_release(&self, tag: &str) -> Result<(), ReleaseError> {
            self.deleted_releases.lock().unwrap().push(tag.to_string());
            self.releases.lock().unwrap().retain(|(t, _)| t != tag);
            Ok(())
        }

        fn update_release(
            &self,
            tag: &str,
            _name: &str,
            body: &str,
            _prerelease: bool,
            _draft: bool,
        ) -> Result<String, ReleaseError> {
            let mut releases = self.releases.lock().unwrap();
            if let Some(entry) = releases.iter_mut().find(|(t, _)| t == tag) {
                entry.1 = body.to_string();
            }
            Ok(format!("https://github.com/test/release/{tag}"))
        }

        fn upload_assets(&self, tag: &str, files: &[&str]) -> Result<(), ReleaseError> {
            self.uploaded_assets.lock().unwrap().push((
                tag.to_string(),
                files.iter().map(|s| s.to_string()).collect(),
            ));
            // Mirror into stored_assets so list/fetch see what was uploaded.
            for path in files {
                let basename = std::path::Path::new(path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(path)
                    .to_string();
                let content = std::fs::read(path).unwrap_or_default();
                self.stored_assets
                    .lock()
                    .unwrap()
                    .push((tag.to_string(), basename, content));
            }
            Ok(())
        }

        fn list_assets(&self, tag: &str) -> Result<Vec<String>, ReleaseError> {
            Ok(self
                .stored_assets
                .lock()
                .unwrap()
                .iter()
                .filter(|(t, _, _)| t == tag)
                .map(|(_, n, _)| n.clone())
                .collect())
        }

        fn fetch_asset(&self, tag: &str, name: &str) -> Result<Option<Vec<u8>>, ReleaseError> {
            Ok(self
                .stored_assets
                .lock()
                .unwrap()
                .iter()
                .find(|(t, n, _)| t == tag && n == name)
                .map(|(_, _, b)| b.clone()))
        }

        fn repo_url(&self) -> Option<String> {
            Some("https://github.com/test/repo".into())
        }
    }

    // --- Helpers ---

    type TestStrategy =
        TrunkReleaseStrategy<FakeGit, FakeVcs, TypedCommitParser, DefaultChangelogFormatter>;

    /// Build a Config with changelog file disabled and a dummy version file,
    /// so tests don't pollute the real CHANGELOG.md or auto-detect and bump
    /// the actual Cargo.toml of whichever crate is running the tests.
    fn test_config() -> Config {
        Config {
            changelog: ChangelogConfig {
                file: None,
                ..Default::default()
            },
            packages: vec![PackageConfig {
                path: ".".into(),
                version_files: vec!["__sr_test_dummy_no_bump__".into()],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    /// Build a Config with custom git settings (still isolated from real files).
    fn config_with_git(git: GitConfig) -> Config {
        Config {
            git,
            changelog: ChangelogConfig {
                file: None,
                ..Default::default()
            },
            packages: vec![PackageConfig {
                path: ".".into(),
                version_files: vec!["__sr_test_dummy_no_bump__".into()],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn make_strategy(tags: Vec<TagInfo>, commits: Vec<Commit>, config: Config) -> TestStrategy {
        TrunkReleaseStrategy {
            git: FakeGit::new(tags, commits),
            vcs: FakeVcs::new(),
            parser: TypedCommitParser::default(),
            formatter: DefaultChangelogFormatter::new(None, default_changelog_groups()),
            config,
            prerelease_id: None,
            draft: false,
            base_ref: None,
        }
    }

    fn raw_commit(msg: &str) -> Commit {
        Commit {
            sha: "a".repeat(40),
            message: msg.into(),
        }
    }

    // --- plan() tests ---

    #[test]
    fn plan_no_commits_returns_error() {
        let s = make_strategy(vec![], vec![], Config::default());
        let err = s.plan().unwrap_err();
        assert!(matches!(err, ReleaseError::NoCommits { .. }));
    }

    #[test]
    fn plan_no_releasable_returns_error() {
        let s = make_strategy(
            vec![],
            vec![raw_commit("chore: tidy up")],
            Config::default(),
        );
        let err = s.plan().unwrap_err();
        assert!(matches!(err, ReleaseError::NoBump { .. }));
    }

    #[test]
    fn plan_first_release() {
        let s = make_strategy(
            vec![],
            vec![raw_commit("feat: initial feature")],
            Config::default(),
        );
        let plan = s.plan().unwrap();
        assert_eq!(plan.next_version, Version::new(0, 1, 0));
        assert_eq!(plan.tag_name, "v0.1.0");
        assert!(plan.current_version.is_none());
    }

    #[test]
    fn plan_skips_commits_matching_skip_patterns() {
        let s = make_strategy(
            vec![],
            vec![
                raw_commit("feat: real feature"),
                raw_commit("feat: noisy experiment [skip release]"),
                raw_commit("fix: swallowed fix [skip sr]"),
            ],
            test_config(),
        );
        let plan = s.plan().unwrap();
        assert_eq!(plan.commits.len(), 1);
        assert_eq!(plan.commits[0].description, "real feature");
    }

    #[test]
    fn plan_custom_skip_patterns_override_defaults() {
        let git = GitConfig {
            skip_patterns: vec!["DO-NOT-RELEASE".into()],
            ..Default::default()
        };
        let s = make_strategy(
            vec![],
            vec![
                raw_commit("feat: shipped"),
                raw_commit("feat: DO-NOT-RELEASE internal"),
                // default patterns no longer active → this commit counts
                raw_commit("feat: still here [skip release]"),
            ],
            config_with_git(git),
        );
        let plan = s.plan().unwrap();
        assert_eq!(plan.commits.len(), 2);
    }

    #[test]
    fn plan_increments_existing() {
        let tag = TagInfo {
            name: "v1.2.3".into(),
            version: Version::new(1, 2, 3),
            sha: "b".repeat(40),
        };
        let s = make_strategy(
            vec![tag],
            vec![raw_commit("fix: patch bug")],
            Config::default(),
        );
        let plan = s.plan().unwrap();
        assert_eq!(plan.next_version, Version::new(1, 2, 4));
    }

    #[test]
    fn plan_breaking_bump() {
        let tag = TagInfo {
            name: "v1.2.3".into(),
            version: Version::new(1, 2, 3),
            sha: "c".repeat(40),
        };
        let s = make_strategy(
            vec![tag],
            vec![raw_commit("feat!: breaking change")],
            Config::default(),
        );
        let plan = s.plan().unwrap();
        assert_eq!(plan.next_version, Version::new(2, 0, 0));
    }

    #[test]
    fn plan_v0_breaking_downshifts_to_minor() {
        let tag = TagInfo {
            name: "v0.5.0".into(),
            version: Version::new(0, 5, 0),
            sha: "c".repeat(40),
        };
        let s = make_strategy(
            vec![tag],
            vec![raw_commit("feat!: breaking change")],
            Config::default(),
        );
        let plan = s.plan().unwrap();
        // v0 protection: Major → Minor, so 0.5.0 → 0.6.0 (not 1.0.0)
        assert_eq!(plan.next_version, Version::new(0, 6, 0));
        assert_eq!(plan.bump, BumpLevel::Minor);
    }

    #[test]
    fn plan_v0_breaking_with_protection_disabled_bumps_major() {
        let tag = TagInfo {
            name: "v0.5.0".into(),
            version: Version::new(0, 5, 0),
            sha: "c".repeat(40),
        };
        let mut config = Config::default();
        config.git.v0_protection = false;
        let s = make_strategy(
            vec![tag],
            vec![raw_commit("feat!: breaking change")],
            config,
        );
        let plan = s.plan().unwrap();
        // v0_protection: false allows bumping to v1
        assert_eq!(plan.next_version, Version::new(1, 0, 0));
        assert_eq!(plan.bump, BumpLevel::Major);
    }

    #[test]
    fn plan_v0_feat_stays_minor() {
        let tag = TagInfo {
            name: "v0.5.0".into(),
            version: Version::new(0, 5, 0),
            sha: "c".repeat(40),
        };
        let s = make_strategy(
            vec![tag],
            vec![raw_commit("feat: new feature")],
            Config::default(),
        );
        let plan = s.plan().unwrap();
        // Non-breaking feat in v0 stays as minor bump
        assert_eq!(plan.next_version, Version::new(0, 6, 0));
        assert_eq!(plan.bump, BumpLevel::Minor);
    }

    #[test]
    fn plan_v0_fix_stays_patch() {
        let tag = TagInfo {
            name: "v0.5.0".into(),
            version: Version::new(0, 5, 0),
            sha: "c".repeat(40),
        };
        let s = make_strategy(
            vec![tag],
            vec![raw_commit("fix: bug fix")],
            Config::default(),
        );
        let plan = s.plan().unwrap();
        // Fix in v0 stays as patch
        assert_eq!(plan.next_version, Version::new(0, 5, 1));
        assert_eq!(plan.bump, BumpLevel::Patch);
    }

    // --- execute() tests ---

    #[test]
    fn execute_dry_run_no_side_effects() {
        let s = make_strategy(vec![], vec![raw_commit("feat: something")], test_config());
        let plan = s.plan().unwrap();
        s.execute(&plan, true).unwrap();

        assert!(s.git.created_tags.lock().unwrap().is_empty());
        assert!(s.git.pushed_tags.lock().unwrap().is_empty());
    }

    #[test]
    fn execute_creates_and_pushes_tag() {
        let s = make_strategy(vec![], vec![raw_commit("feat: something")], test_config());
        let plan = s.plan().unwrap();
        s.execute(&plan, false).unwrap();

        let created = s.git.created_tags.lock().unwrap();
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].0, "v0.1.0");
        // No release commit in test_config → the tag targets the locked base.
        assert_eq!(created[0].1, plan.base_sha);
        assert_eq!(*s.git.pushed_tags.lock().unwrap(), vec!["v0.1.0"]);
    }

    #[test]
    fn execute_calls_vcs_create_release() {
        let s = make_strategy(vec![], vec![raw_commit("feat: something")], test_config());
        let plan = s.plan().unwrap();
        s.execute(&plan, false).unwrap();

        let releases = s.vcs.releases.lock().unwrap();
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].0, "v0.1.0");
        assert!(!releases[0].1.is_empty());
    }

    #[test]
    fn execute_commits_changelog_before_tag() {
        let dir = tempfile::tempdir().unwrap();
        let changelog_path = dir.path().join("CHANGELOG.md");

        // Use the temp dir as the package path so auto-detection finds no version files.
        let config = Config {
            changelog: ChangelogConfig {
                file: Some(changelog_path.to_str().unwrap().to_string()),
                ..Default::default()
            },
            packages: vec![PackageConfig {
                path: dir.path().to_str().unwrap().to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };

        let s = make_strategy(vec![], vec![raw_commit("feat: something")], config);
        let plan = s.plan().unwrap();
        s.execute(&plan, false).unwrap();

        // Verify changelog was committed
        let committed = s.git.committed.lock().unwrap();
        assert_eq!(committed.len(), 1);
        assert_eq!(
            committed[0].0,
            vec![changelog_path.to_str().unwrap().to_string()]
        );
        assert!(committed[0].1.contains("chore(release): v0.1.0"));

        // Verify tag was created after commit, targeting the release commit.
        let created = s.git.created_tags.lock().unwrap();
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].0, "v0.1.0");
        assert_eq!(created[0].1, s.git.commit_sha);
    }

    #[test]
    fn execute_keeps_the_prepared_changelog_with_a_custom_template() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("CHANGELOG.md");
        let mut config = test_config();
        config.changelog.file = Some(path.to_str().unwrap().into());
        let mut s = make_strategy(vec![], vec![raw_commit("feat: example")], config);
        s.formatter = DefaultChangelogFormatter::new(
            Some("First custom entry".into()),
            default_changelog_groups(),
        );
        let plan = s.plan().unwrap();
        s.prepare(&plan, false).unwrap();
        let prepared = std::fs::read(&path).unwrap();

        // Prepare and release can render different entries for the same
        // version if the template uses the date or repository URL.
        s.formatter = DefaultChangelogFormatter::new(
            Some("Different custom entry".into()),
            default_changelog_groups(),
        );
        s.execute(&plan, false).unwrap();
        assert_eq!(std::fs::read(path).unwrap(), prepared);
    }

    #[test]
    fn execute_keeps_a_legacy_prepared_changelog() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("CHANGELOG.md");
        let prepared = "# Changelog\n\n## 0.1.0 (2025-01-01)\n\n### Features\n\n- Example\n";
        std::fs::write(&path, prepared).unwrap();
        let mut config = test_config();
        config.changelog.file = Some(path.to_str().unwrap().into());
        let s = make_strategy(vec![], vec![raw_commit("feat: example")], config);
        s.execute(&s.plan().unwrap(), false).unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), prepared);
    }

    #[test]
    fn execute_skips_existing_tag() {
        let s = make_strategy(vec![], vec![raw_commit("feat: something")], test_config());
        let plan = s.plan().unwrap();

        // Pre-populate the tag to simulate it already existing
        s.git
            .created_tags
            .lock()
            .unwrap()
            .push(("v0.1.0".to_string(), "e".repeat(40)));

        s.execute(&plan, false).unwrap();

        // Tag should not be created again (still only the one we pre-populated)
        assert_eq!(s.git.created_tags.lock().unwrap().len(), 1);
    }

    #[test]
    fn execute_skips_existing_release() {
        let s = make_strategy(vec![], vec![raw_commit("feat: something")], test_config());
        let plan = s.plan().unwrap();

        // Pre-populate a release to simulate it already existing
        s.vcs
            .releases
            .lock()
            .unwrap()
            .push(("v0.1.0".to_string(), "old notes".to_string()));

        s.execute(&plan, false).unwrap();

        // Should have updated in place without deleting
        let deleted = s.vcs.deleted_releases.lock().unwrap();
        assert!(deleted.is_empty(), "update should not delete");

        let releases = s.vcs.releases.lock().unwrap();
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].0, "v0.1.0");
        assert_ne!(releases[0].1, "old notes");
    }

    #[test]
    fn execute_idempotent_rerun() {
        let s = make_strategy(vec![], vec![raw_commit("feat: something")], test_config());
        let plan = s.plan().unwrap();

        // First run
        s.execute(&plan, false).unwrap();

        // Second run should also succeed (reconciler converges on noop).
        s.execute(&plan, false).unwrap();

        // Tag should only have been created once (second run skips because tag_exists).
        assert_eq!(s.git.created_tags.lock().unwrap().len(), 1);

        // Tag push should only happen once (second run skips because remote_tag_exists).
        assert_eq!(s.git.pushed_tags.lock().unwrap().len(), 1);

        // Commit push should only happen once — PushCommit::is_complete sees
        // the remote tag and correctly skips the second run.
        assert_eq!(s.git.pushed_shas.lock().unwrap().len(), 1);

        // test_config has no real version files (dummy skipped on bump), so
        // bumped_files is empty and stage_and_commit is never called.
        assert_eq!(s.git.committed.lock().unwrap().len(), 0);

        // Release should be updated in place on second run (no delete).
        let deleted = s.vcs.deleted_releases.lock().unwrap();
        assert!(deleted.is_empty(), "update should not delete");

        let releases = s.vcs.releases.lock().unwrap();
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].0, "v0.1.0");

        // Artifact uploads should only happen once per declared artifact.
        // test_config declares none, so uploaded_assets stays empty.
        let uploaded = s.vcs.uploaded_assets.lock().unwrap();
        assert!(uploaded.is_empty());
    }

    #[test]
    fn execute_bumps_version_files() {
        let dir = tempfile::tempdir().unwrap();
        let cargo_path = dir.path().join("Cargo.toml");
        std::fs::write(
            &cargo_path,
            "[package]\nname = \"test\"\nversion = \"0.0.0\"\n",
        )
        .unwrap();

        let config = Config {
            changelog: ChangelogConfig {
                file: None,
                ..Default::default()
            },
            packages: vec![PackageConfig {
                path: ".".into(),
                version_files: vec![cargo_path.to_str().unwrap().to_string()],
                ..Default::default()
            }],
            ..Default::default()
        };

        let s = make_strategy(vec![], vec![raw_commit("feat: something")], config);
        let plan = s.plan().unwrap();
        s.execute(&plan, false).unwrap();

        // Verify the file was bumped
        let contents = std::fs::read_to_string(&cargo_path).unwrap();
        assert!(contents.contains("version = \"0.1.0\""));

        // Verify it was staged alongside the commit
        let committed = s.git.committed.lock().unwrap();
        assert_eq!(committed.len(), 1);
        assert!(
            committed[0]
                .0
                .contains(&cargo_path.to_str().unwrap().to_string())
        );
    }

    #[test]
    fn execute_stages_changelog_and_version_files_together() {
        let dir = tempfile::tempdir().unwrap();
        let cargo_path = dir.path().join("Cargo.toml");
        std::fs::write(
            &cargo_path,
            "[package]\nname = \"test\"\nversion = \"0.0.0\"\n",
        )
        .unwrap();

        let changelog_path = dir.path().join("CHANGELOG.md");

        let config = Config {
            changelog: ChangelogConfig {
                file: Some(changelog_path.to_str().unwrap().to_string()),
                ..Default::default()
            },
            packages: vec![PackageConfig {
                path: ".".into(),
                version_files: vec![cargo_path.to_str().unwrap().to_string()],
                ..Default::default()
            }],
            ..Default::default()
        };

        let s = make_strategy(vec![], vec![raw_commit("feat: something")], config);
        let plan = s.plan().unwrap();
        s.execute(&plan, false).unwrap();

        // Both changelog and version file should be staged in a single commit
        let committed = s.git.committed.lock().unwrap();
        assert_eq!(committed.len(), 1);
        assert!(
            committed[0]
                .0
                .contains(&changelog_path.to_str().unwrap().to_string())
        );
        assert!(
            committed[0]
                .0
                .contains(&cargo_path.to_str().unwrap().to_string())
        );
    }

    // --- artifact upload tests ---

    #[test]
    fn execute_uploads_artifacts() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("app.tar.gz"), "fake tarball").unwrap();
        std::fs::write(dir.path().join("app.zip"), "fake zip").unwrap();

        let config = Config {
            changelog: ChangelogConfig {
                file: None,
                ..Default::default()
            },
            packages: vec![PackageConfig {
                path: ".".into(),
                version_files: vec!["__sr_test_dummy_no_bump__".into()],
                artifacts: vec![
                    dir.path().join("app.tar.gz").to_str().unwrap().to_string(),
                    dir.path().join("app.zip").to_str().unwrap().to_string(),
                ],
                ..Default::default()
            }],
            ..Default::default()
        };

        let s = make_strategy(vec![], vec![raw_commit("feat: something")], config);
        let plan = s.plan().unwrap();
        s.execute(&plan, false).unwrap();

        let uploaded = s.vcs.uploaded_assets.lock().unwrap();
        // One UploadArtifacts call carrying both user artifacts.
        assert_eq!(uploaded.len(), 1);
        let artifact_call = uploaded
            .iter()
            .find(|(_tag, files)| files.iter().any(|f| f.ends_with("app.tar.gz")))
            .expect("expected an upload call containing user artifacts");
        assert_eq!(artifact_call.0, "v0.1.0");
        assert_eq!(artifact_call.1.len(), 2);
        assert!(artifact_call.1.iter().any(|f| f.ends_with("app.tar.gz")));
        assert!(artifact_call.1.iter().any(|f| f.ends_with("app.zip")));
    }

    #[test]
    fn execute_dry_run_shows_artifacts() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("app.tar.gz"), "fake tarball").unwrap();

        let config = Config {
            changelog: ChangelogConfig {
                file: None,
                ..Default::default()
            },
            packages: vec![PackageConfig {
                path: ".".into(),
                version_files: vec!["__sr_test_dummy_no_bump__".into()],
                artifacts: vec![dir.path().join("app.tar.gz").to_str().unwrap().to_string()],
                ..Default::default()
            }],
            ..Default::default()
        };

        let s = make_strategy(vec![], vec![raw_commit("feat: something")], config);
        let plan = s.plan().unwrap();
        s.execute(&plan, true).unwrap();

        // No uploads should happen during dry-run
        let uploaded = s.vcs.uploaded_assets.lock().unwrap();
        assert!(uploaded.is_empty());
    }

    #[test]
    fn execute_no_artifacts_skips_upload() {
        let s = make_strategy(vec![], vec![raw_commit("feat: something")], test_config());
        let plan = s.plan().unwrap();
        s.execute(&plan, false).unwrap();

        // No user-declared artifacts → no upload call at all.
        let uploaded = s.vcs.uploaded_assets.lock().unwrap();
        assert!(
            uploaded.is_empty(),
            "unexpected uploads with no declared artifacts: {uploaded:?}"
        );
    }

    #[test]
    fn resolve_paths_literal_existing() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.txt");
        let b = dir.path().join("b.txt");
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();

        let input = vec![
            a.to_string_lossy().into_owned(),
            b.to_string_lossy().into_owned(),
        ];
        let result = resolve_paths(&input).unwrap();
        assert_eq!(result.len(), 2);
    }

    #[test]
    fn resolve_paths_missing_errors() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.txt");
        std::fs::write(&a, "a").unwrap();

        let result = resolve_paths(&[
            a.to_string_lossy().into_owned(),
            dir.path().join("nope.txt").to_string_lossy().into_owned(),
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn resolve_paths_deduplicates() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("file.txt");
        std::fs::write(&p, "data").unwrap();
        let ps = p.to_string_lossy().into_owned();
        let result = resolve_paths(&[ps.clone(), ps]).unwrap();
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn partition_paths_splits_existing_and_missing() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.txt");
        std::fs::write(&a, "a").unwrap();

        let (on_disk, missing) = partition_paths(&[
            a.to_string_lossy().into_owned(),
            dir.path().join("nope.txt").to_string_lossy().into_owned(),
        ]);
        assert_eq!(on_disk.len(), 1);
        assert_eq!(missing.len(), 1);
    }

    // --- floating tags tests ---

    #[test]
    fn plan_floating_tag_when_enabled() {
        let tag = TagInfo {
            name: "v3.2.0".into(),
            version: Version::new(3, 2, 0),
            sha: "d".repeat(40),
        };
        let config = config_with_git(GitConfig {
            floating_tag: true,
            ..Default::default()
        });

        let s = make_strategy(vec![tag], vec![raw_commit("fix: patch")], config);
        let plan = s.plan().unwrap();
        assert_eq!(plan.next_version, Version::new(3, 2, 1));
        assert_eq!(plan.floating_tag_name.as_deref(), Some("v3"));
    }

    #[test]
    fn plan_no_floating_tag_when_disabled() {
        let s = make_strategy(
            vec![],
            vec![raw_commit("feat: something")],
            config_with_git(GitConfig {
                floating_tag: false,
                ..Default::default()
            }),
        );
        let plan = s.plan().unwrap();
        assert!(plan.floating_tag_name.is_none());
    }

    #[test]
    fn plan_floating_tag_custom_prefix() {
        let tag = TagInfo {
            name: "release-2.5.0".into(),
            version: Version::new(2, 5, 0),
            sha: "e".repeat(40),
        };
        let config = config_with_git(GitConfig {
            floating_tag: true,
            tag_prefix: "release-".into(),
            ..Default::default()
        });

        let s = make_strategy(vec![tag], vec![raw_commit("fix: patch")], config);
        let plan = s.plan().unwrap();
        assert_eq!(plan.floating_tag_name.as_deref(), Some("release-2"));
    }

    #[test]
    fn execute_floating_tags_force_create_and_push() {
        let config = config_with_git(GitConfig {
            floating_tag: true,
            ..Default::default()
        });

        let tag = TagInfo {
            name: "v1.2.3".into(),
            version: Version::new(1, 2, 3),
            sha: "f".repeat(40),
        };
        let s = make_strategy(vec![tag], vec![raw_commit("fix: a bug")], config);
        let plan = s.plan().unwrap();
        assert_eq!(plan.floating_tag_name.as_deref(), Some("v1"));

        s.execute(&plan, false).unwrap();

        let forced = s.git.force_created_tags.lock().unwrap();
        assert_eq!(forced.len(), 1);
        assert_eq!(forced[0].0, "v1");
        // No release commit in this config → floating tag targets the base.
        assert_eq!(forced[0].1, plan.base_sha);
        assert_eq!(*s.git.force_pushed_tags.lock().unwrap(), vec!["v1"]);
    }

    #[test]
    fn execute_no_floating_tags_when_disabled() {
        let s = make_strategy(
            vec![],
            vec![raw_commit("feat: something")],
            config_with_git(GitConfig {
                floating_tag: false,
                ..Default::default()
            }),
        );
        let plan = s.plan().unwrap();
        assert!(plan.floating_tag_name.is_none());

        s.execute(&plan, false).unwrap();

        assert!(s.git.force_created_tags.lock().unwrap().is_empty());
        assert!(s.git.force_pushed_tags.lock().unwrap().is_empty());
    }

    #[test]
    fn execute_floating_tags_dry_run_no_side_effects() {
        let config = config_with_git(GitConfig {
            floating_tag: true,
            ..Default::default()
        });

        let tag = TagInfo {
            name: "v2.0.0".into(),
            version: Version::new(2, 0, 0),
            sha: "a".repeat(40),
        };
        let s = make_strategy(vec![tag], vec![raw_commit("fix: something")], config);
        let plan = s.plan().unwrap();
        assert_eq!(plan.floating_tag_name.as_deref(), Some("v2"));

        s.execute(&plan, true).unwrap();

        assert!(s.git.force_created_tags.lock().unwrap().is_empty());
        assert!(s.git.force_pushed_tags.lock().unwrap().is_empty());
    }

    #[test]
    fn execute_floating_tags_idempotent() {
        let config = config_with_git(GitConfig {
            floating_tag: true,
            ..Default::default()
        });

        let s = make_strategy(vec![], vec![raw_commit("feat: something")], config);
        let plan = s.plan().unwrap();
        assert_eq!(plan.floating_tag_name.as_deref(), Some("v0"));

        // Run twice
        s.execute(&plan, false).unwrap();
        s.execute(&plan, false).unwrap();

        // Force ops run every time (correct for floating tags)
        assert_eq!(s.git.force_created_tags.lock().unwrap().len(), 2);
        assert_eq!(s.git.force_pushed_tags.lock().unwrap().len(), 2);
    }

    // --- build hooks + artifact validation tests ---

    /// ValidateArtifacts aborts the pipeline before tagging if any declared
    /// artifact is missing from disk. This preserves the invariant that a
    /// tag on remote implies every declared artifact is present.
    #[test]
    fn execute_aborts_when_declared_artifact_missing() {
        let config = Config {
            changelog: ChangelogConfig {
                file: None,
                ..Default::default()
            },
            packages: vec![PackageConfig {
                path: ".".into(),
                version_files: vec!["__sr_test_dummy_no_bump__".into()],
                artifacts: vec!["/definitely/not/here/app.tar.gz".into()],
                ..Default::default()
            }],
            ..Default::default()
        };

        let s = make_strategy(vec![], vec![raw_commit("feat: something")], config);
        let plan = s.plan().unwrap();
        let err = s.execute(&plan, false).unwrap_err();

        match err {
            ReleaseError::Vcs(ref msg) => {
                assert!(
                    msg.contains("missing on disk"),
                    "expected validation error, got: {msg}"
                );
            }
            other => panic!("expected Vcs error, got {other:?}"),
        }

        assert!(s.git.created_tags.lock().unwrap().is_empty());
        assert!(s.git.pushed_tags.lock().unwrap().is_empty());
        assert!(s.vcs.releases.lock().unwrap().is_empty());
    }

    /// Validation passes and the release proceeds when every declared
    /// artifact exists on disk (produced by CI between prepare and release).
    #[test]
    fn execute_succeeds_when_all_artifacts_present() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("app.tar.gz"), "fake").unwrap();

        let config = Config {
            changelog: ChangelogConfig {
                file: None,
                ..Default::default()
            },
            packages: vec![PackageConfig {
                path: ".".into(),
                version_files: vec!["__sr_test_dummy_no_bump__".into()],
                artifacts: vec![dir.path().join("app.tar.gz").to_str().unwrap().to_string()],
                ..Default::default()
            }],
            ..Default::default()
        };

        let s = make_strategy(vec![], vec![raw_commit("feat: something")], config);
        let plan = s.plan().unwrap();
        s.execute(&plan, false).unwrap();

        let created = s.git.created_tags.lock().unwrap();
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].0, "v0.1.0");
    }

    // --- manifest/reconciliation tests removed: no manifest, no reconciler
    //     state. Idempotency is covered by the end-to-end re-run test below. ---

    /// Second run against a release that already has all declared artifacts
    /// uploaded is a no-op for upload — no duplicate asset errors.
    #[test]
    fn execute_skips_already_uploaded_artifacts() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("app.tar.gz"), "fake").unwrap();

        let config = Config {
            changelog: ChangelogConfig {
                file: None,
                ..Default::default()
            },
            packages: vec![PackageConfig {
                path: ".".into(),
                version_files: vec!["__sr_test_dummy_no_bump__".into()],
                artifacts: vec![dir.path().join("app.tar.gz").to_str().unwrap().to_string()],
                ..Default::default()
            }],
            ..Default::default()
        };

        let s = make_strategy(vec![], vec![raw_commit("feat: something")], config);
        let plan = s.plan().unwrap();

        // First run uploads the artifact + manifest.
        s.execute(&plan, false).unwrap();
        let uploads_after_first = s.vcs.uploaded_assets.lock().unwrap().len();

        // Second run should skip both — no new uploads.
        s.execute(&plan, false).unwrap();
        let uploads_after_second = s.vcs.uploaded_assets.lock().unwrap().len();

        assert_eq!(
            uploads_after_first, uploads_after_second,
            "idempotent re-run should not re-upload existing assets"
        );
    }

    /// After a release runs, `build_diff` against the same plan must
    /// report already-uploaded assets as `NoChange` (and the release as
    /// present). Protects against drift between what `sr plan` shows and
    /// what `sr release` does: a converged repo should show noops in the
    /// diff, not false `Create` actions.
    #[test]
    fn build_diff_sees_existing_release_and_assets_as_no_change() {
        use crate::diff::{Action, ResourceKind, build_diff};

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("app.tar.gz"), "fake tarball").unwrap();

        let config = Config {
            changelog: ChangelogConfig {
                file: None,
                ..Default::default()
            },
            packages: vec![PackageConfig {
                path: ".".into(),
                version_files: vec!["__sr_test_dummy_no_bump__".into()],
                artifacts: vec![dir.path().join("app.tar.gz").to_str().unwrap().to_string()],
                ..Default::default()
            }],
            ..Default::default()
        };

        let s = make_strategy(vec![], vec![raw_commit("feat: something")], config.clone());
        let plan = s.plan().unwrap();
        s.execute(&plan, false).unwrap();

        let diff = build_diff(&plan, &s.git, &s.vcs, &config, &[]).unwrap();

        let release_row = diff
            .resources
            .iter()
            .find(|r| r.kind == ResourceKind::Release)
            .expect("release row present");
        assert_eq!(
            release_row.action,
            Action::Update,
            "existing release should diff as Update (body may be rewritten)"
        );

        let asset_row = diff
            .resources
            .iter()
            .find(|r| r.kind == ResourceKind::Asset)
            .expect("asset row present");
        assert_eq!(
            asset_row.action,
            Action::NoChange,
            "already-uploaded asset must render as NoChange, not Create"
        );
    }

    /// A tag at HEAD with no new commits errors with NoCommits — sr never
    /// re-releases the same commit. `resume` is what finishes that tag's
    /// release if it was left incomplete.
    #[test]
    fn no_new_commits_at_tag_head_errors() {
        let tag = TagInfo {
            name: "v1.2.3".into(),
            version: Version::new(1, 2, 3),
            sha: "a".repeat(40),
        };
        let s = make_strategy(vec![tag], vec![], Config::default());
        s.git.set_head(&"a".repeat(40));
        let err = s.plan().unwrap_err();
        assert!(matches!(err, ReleaseError::NoCommits { .. }));
    }

    // --- base-ref lock tests ---

    /// The plan locks HEAD at plan time and bounds the commit walk by that
    /// SHA — never by a floating `HEAD`.
    #[test]
    fn plan_locks_base_sha_and_bounds_commit_walk() {
        let s = make_strategy(vec![], vec![raw_commit("feat: something")], test_config());
        let head = s.git.head_sha().unwrap();

        let plan = s.plan().unwrap();
        assert_eq!(plan.base_sha, head);

        let calls = s.git.between_calls.lock().unwrap();
        assert!(
            !calls.is_empty(),
            "plan must walk commits via a bounded range"
        );
        assert!(
            calls.iter().all(|(_, to)| *to == head),
            "every commit walk must be bounded by the locked base, got {calls:?}"
        );
    }

    /// An explicit base ref overrides HEAD as the locked commit.
    #[test]
    fn plan_resolves_explicit_base_ref() {
        let pinned = "b".repeat(40);
        let mut s = make_strategy(vec![], vec![raw_commit("feat: something")], test_config());
        s.base_ref = Some(pinned.clone());

        let plan = s.plan().unwrap();
        assert_eq!(plan.base_sha, pinned);
    }

    /// If the checkout moves between plan and execute, the release must not
    /// proceed — the working tree no longer matches the planned commit.
    #[test]
    fn execute_fails_when_checkout_moved_after_plan() {
        let s = make_strategy(vec![], vec![raw_commit("feat: something")], test_config());
        let plan = s.plan().unwrap();

        s.git.set_head(&"9".repeat(40));

        let err = s.execute(&plan, false).unwrap_err();
        assert!(matches!(err, ReleaseError::BaseRefMoved { .. }));
        assert!(s.git.created_tags.lock().unwrap().is_empty());
        assert!(s.git.pushed_tags.lock().unwrap().is_empty());
    }

    /// Same guard for prepare: version files must be bumped on the planned
    /// commit's tree.
    #[test]
    fn prepare_fails_when_checkout_moved_after_plan() {
        let s = make_strategy(vec![], vec![raw_commit("feat: something")], test_config());
        let plan = s.plan().unwrap();

        s.git.set_head(&"9".repeat(40));

        let err = s.prepare(&plan, false).unwrap_err();
        assert!(matches!(err, ReleaseError::BaseRefMoved { .. }));
    }

    /// The branch push carries exactly the release commit's SHA — commits
    /// landing on the branch afterwards are never swept into the push.
    #[test]
    fn execute_pushes_exact_release_sha() {
        let dir = tempfile::tempdir().unwrap();
        let cargo_path = dir.path().join("Cargo.toml");
        std::fs::write(
            &cargo_path,
            "[package]\nname = \"test\"\nversion = \"0.0.0\"\n",
        )
        .unwrap();

        let config = Config {
            changelog: ChangelogConfig {
                file: None,
                ..Default::default()
            },
            packages: vec![PackageConfig {
                path: ".".into(),
                version_files: vec![cargo_path.to_str().unwrap().to_string()],
                ..Default::default()
            }],
            ..Default::default()
        };

        let s = make_strategy(vec![], vec![raw_commit("feat: something")], config);
        let plan = s.plan().unwrap();
        s.execute(&plan, false).unwrap();

        // The release commit was made, so tag and push target its SHA.
        assert_eq!(
            *s.git.pushed_shas.lock().unwrap(),
            vec![s.git.commit_sha.clone()]
        );
        let created = s.git.created_tags.lock().unwrap();
        assert_eq!(created[0].1, s.git.commit_sha);
    }

    /// A non-fast-forward rejection of the branch push (queued releases on a
    /// busy trunk) must not abort the release: the tag still ships, pointing
    /// at the locked commit.
    #[test]
    fn execute_continues_when_branch_push_rejected() {
        let mut s = make_strategy(vec![], vec![raw_commit("feat: something")], test_config());
        s.git.reject_push = true;

        let plan = s.plan().unwrap();
        s.execute(&plan, false).unwrap();

        // Branch push was attempted and rejected, but tag + release shipped.
        assert_eq!(s.git.pushed_shas.lock().unwrap().len(), 1);
        assert_eq!(*s.git.pushed_tags.lock().unwrap(), vec!["v0.1.0"]);
        assert!(s.vcs.release_exists("v0.1.0").unwrap());
    }

    // --- resume tests ---

    fn tag_at(version: &str, sha: &str) -> TagInfo {
        TagInfo {
            name: format!("v{version}"),
            version: Version::parse(version).unwrap(),
            sha: sha.repeat(40),
        }
    }

    /// A strategy sitting on `v1.3.0` with no new commits: `plan` reports
    /// NoCommits, which is where `sr release` hands over to `resume`.
    fn tagged_strategy(config: Config) -> TestStrategy {
        let s = make_strategy(
            vec![tag_at("1.2.3", "a"), tag_at("1.3.0", "b")],
            vec![],
            config,
        );
        assert!(matches!(
            s.plan().unwrap_err(),
            ReleaseError::NoCommits { .. }
        ));
        s
    }

    fn with_release(s: TestStrategy, tag: &str) -> TestStrategy {
        s.vcs
            .releases
            .lock()
            .unwrap()
            .push((tag.into(), "notes".into()));
        s
    }

    /// Config whose only package publishes through a custom command that
    /// creates `marker`; `check` (when wanted) reports published once it
    /// exists.
    fn publish_config(dir: &std::path::Path, command: &str, check: bool) -> Config {
        let mut config = test_config();
        config.packages[0].publish = Some(crate::config::PublishConfig::Custom {
            command: command.into(),
            check: check.then(|| "test -f marker".into()),
            cwd: Some(dir.to_str().unwrap().into()),
        });
        config
    }

    /// A CI re-run: the checkout is the commit the release run started
    /// from ("b"), and `v1.3.0` sits on the release commit above it ("c").
    fn rerun_strategy(release_commit_message: &str) -> TestStrategy {
        let (a, b, c) = ("a".repeat(40), "b".repeat(40), "c".repeat(40));
        let mut s = make_strategy(
            vec![tag_at("1.2.3", "a"), tag_at("1.3.0", "c")],
            vec![],
            test_config(),
        );
        // As git answers: the base is below the tag, so nothing is new;
        // base..tag is the one commit on top; a..tag is the released work.
        s.git.ranges = vec![
            (Some(c.clone()), b.clone(), vec![]),
            (
                Some(b.clone()),
                c.clone(),
                vec![Commit {
                    sha: c.clone(),
                    message: release_commit_message.into(),
                }],
            ),
            (
                Some(a),
                c,
                vec![Commit {
                    sha: b.clone(),
                    message: "feat: the released work".into(),
                }],
            ),
        ];
        s.base_ref = Some(b.clone());
        s.git.set_head(&b);
        assert!(matches!(
            s.plan().unwrap_err(),
            ReleaseError::NoCommits { .. }
        ));
        s
    }

    #[test]
    fn resume_finishes_a_release_from_the_commit_below_its_release_commit() {
        let s = rerun_strategy("chore(release): v1.3.0 [skip ci]");
        let plan = s.resume(false).unwrap().expect("release object is missing");

        assert_eq!(plan.tag_name, "v1.3.0");
        // The tagged tree is what gets published: the checkout moved up.
        assert_eq!(plan.base_sha, "c".repeat(40));
        assert_eq!(*s.git.fast_forwards.lock().unwrap(), vec!["c".repeat(40)]);
        assert_eq!(s.git.head_sha().unwrap(), "c".repeat(40));
        assert!(s.vcs.release_exists("v1.3.0").unwrap());
        // Nothing is committed or re-tagged.
        assert!(s.git.committed.lock().unwrap().is_empty());
        assert!(s.git.created_tags.lock().unwrap().is_empty());
    }

    #[test]
    fn resume_dry_run_does_not_move_the_checkout() {
        let s = rerun_strategy("chore(release): v1.3.0 [skip ci]");
        s.resume(true).unwrap().expect("release object is missing");
        assert!(s.git.fast_forwards.lock().unwrap().is_empty());
        assert_eq!(s.git.head_sha().unwrap(), "b".repeat(40));
    }

    #[test]
    fn resume_runs_the_publisher_from_the_tagged_checkout() {
        use crate::native_git::NativeGitRepository;

        let root = tempfile::tempdir().unwrap();
        let git_command = |args: &[&str]| {
            let result = std::process::Command::new("git")
                .args(args)
                .current_dir(root.path())
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        };
        git_command(&["init", "--quiet"]);
        git_command(&["config", "commit.gpgsign", "false"]);
        let git = NativeGitRepository::open(root.path())
            .unwrap()
            .with_identity(Some("Test".into()), Some("test@example.invalid".into()));
        let manifest = root.path().join("version");
        std::fs::write(&manifest, "1.0.0\n").unwrap();
        let base = git
            .stage_and_commit(&["version"], "feat: base")
            .unwrap()
            .unwrap();
        std::fs::write(&manifest, "1.1.0\n").unwrap();
        let tag = "v1.1.0";
        let release = git
            .stage_and_commit(&["version"], &release_commit_message(tag))
            .unwrap()
            .unwrap();
        git.force_create_tag(tag, &release).unwrap();
        git_command(&["checkout", "--quiet", "--detach", &base]);

        let config = publish_config(
            root.path(),
            "test \"$(cat version)\" = 1.1.0 && touch marker",
            true,
        );
        let mut s = TrunkReleaseStrategy {
            git,
            vcs: FakeVcs::new(),
            parser: TypedCommitParser::default(),
            formatter: DefaultChangelogFormatter::new(None, default_changelog_groups()),
            config,
            prerelease_id: None,
            draft: false,
            base_ref: Some(base.clone()),
        };
        s.vcs
            .create_release(tag, tag, "notes", false, false)
            .unwrap();

        assert!(matches!(s.plan(), Err(ReleaseError::NoCommits { .. })));
        assert_eq!(s.resume(false).unwrap().unwrap().base_sha, release);
        assert!(root.path().join("marker").exists());

        // In the original checkout this check fails, but it succeeds in
        // the tagged tree. A complete release must leave HEAD untouched.
        git_command(&["checkout", "--quiet", "--detach", &base]);
        s.config.packages[0].publish = Some(crate::config::PublishConfig::Custom {
            command: "exit 1".into(),
            check: Some("test \"$(cat version)\" = 1.1.0 && test -f marker".into()),
            cwd: Some(".".into()),
        });
        assert!(s.resume(false).unwrap().is_none());
        assert_eq!(s.git.head_sha().unwrap(), base);
        assert_eq!(std::fs::read_to_string(manifest).unwrap(), "1.0.0\n");
    }

    /// The commit under the tag must be sr's release commit: a tag on any
    /// other commit above the base is not this run's release.
    #[test]
    fn resume_ignores_a_tag_one_commit_ahead_that_is_not_a_release_commit() {
        let s = rerun_strategy("chore(release): v2.0.0 [skip ci]");
        assert!(s.resume(false).unwrap().is_none());
        assert!(s.git.fast_forwards.lock().unwrap().is_empty());
    }

    #[test]
    fn resume_refuses_to_move_a_checkout_that_differs_from_the_locked_base() {
        let s = rerun_strategy("chore(release): v1.3.0 [skip ci]");
        s.git.set_head(&"a".repeat(40));

        assert!(matches!(
            s.resume(false),
            Err(ReleaseError::BaseRefMoved { .. })
        ));
        assert!(s.git.fast_forwards.lock().unwrap().is_empty());
        assert!(!s.vcs.release_exists("v1.3.0").unwrap());
    }

    #[test]
    fn resume_is_noop_for_a_complete_release() {
        let s = with_release(tagged_strategy(test_config()), "v1.3.0");
        assert!(s.resume(false).unwrap().is_none());
        assert!(s.git.force_pushed_tags.lock().unwrap().is_empty());
    }

    #[test]
    fn resume_creates_missing_release_object_without_retagging() {
        let s = tagged_strategy(test_config());
        let plan = s.resume(false).unwrap().expect("release object is missing");

        // The plan describes the release that is already tagged.
        assert_eq!(plan.tag_name, "v1.3.0");
        assert_eq!(plan.next_version, Version::new(1, 3, 0));
        assert_eq!(plan.current_version, Some(Version::new(1, 2, 3)));
        assert_eq!(plan.bump, BumpLevel::Minor);
        assert_eq!(plan.base_sha, "b".repeat(40));

        assert!(s.vcs.release_exists("v1.3.0").unwrap());
        // The floating tag is caught up; nothing is committed or re-tagged.
        assert_eq!(
            *s.git.force_created_tags.lock().unwrap(),
            vec![("v1".to_string(), "b".repeat(40))]
        );
        assert!(s.git.created_tags.lock().unwrap().is_empty());
        assert!(s.git.pushed_tags.lock().unwrap().is_empty());
        assert!(s.git.committed.lock().unwrap().is_empty());

        // Converged: a second run has nothing left to do.
        assert!(s.resume(false).unwrap().is_none());
    }

    #[test]
    fn resume_uploads_only_assets_missing_from_the_release() {
        let dir = tempfile::tempdir().unwrap();
        let present = dir.path().join("present.tar.gz");
        let missing = dir.path().join("missing.tar.gz");
        std::fs::write(&missing, "fake").unwrap();

        let mut config = test_config();
        config.packages[0].artifacts = vec![
            present.to_str().unwrap().to_string(),
            missing.to_str().unwrap().to_string(),
        ];
        let s = with_release(tagged_strategy(config), "v1.3.0");
        // `present` was uploaded by the failed run and is gone from disk.
        s.vcs.stored_assets.lock().unwrap().push((
            "v1.3.0".into(),
            "present.tar.gz".into(),
            Vec::new(),
        ));

        s.resume(false).unwrap().expect("an asset is missing");

        assert_eq!(
            *s.vcs.uploaded_assets.lock().unwrap(),
            vec![(
                "v1.3.0".to_string(),
                vec![missing.to_str().unwrap().to_string()]
            )]
        );
        // The existing release object is not rewritten.
        assert_eq!(s.vcs.releases.lock().unwrap()[0].1, "notes");
        assert!(s.resume(false).unwrap().is_none());
    }

    #[test]
    fn resume_fails_when_a_missing_asset_is_not_on_disk() {
        let mut config = test_config();
        config.packages[0].artifacts = vec!["/definitely/not/here/app.tar.gz".into()];
        let s = with_release(tagged_strategy(config), "v1.3.0");
        let err = s.resume(false).unwrap_err();
        assert!(err.to_string().contains("path does not exist"), "{err}");
    }

    #[test]
    fn resume_retries_an_outstanding_publish() {
        let dir = tempfile::tempdir().unwrap();
        let config = publish_config(dir.path(), "touch marker", true);
        let s = with_release(tagged_strategy(config), "v1.3.0");

        s.resume(false).unwrap().expect("publish is outstanding");
        assert!(dir.path().join("marker").exists());

        assert!(s.resume(false).unwrap().is_none());
    }

    #[test]
    fn resume_surfaces_a_publish_that_fails_again() {
        let dir = tempfile::tempdir().unwrap();
        let config = publish_config(dir.path(), "false", true);
        let s = with_release(tagged_strategy(config), "v1.3.0");
        assert!(matches!(
            s.resume(false).unwrap_err(),
            ReleaseError::Hook(_)
        ));
    }

    /// A publisher that cannot report its state is not evidence of an
    /// incomplete release: its command must not run on every no-op release.
    #[test]
    fn resume_ignores_publishers_with_unknown_state() {
        let dir = tempfile::tempdir().unwrap();
        let config = publish_config(dir.path(), "touch marker", false);
        let s = with_release(tagged_strategy(config), "v1.3.0");

        assert!(s.resume(false).unwrap().is_none());
        assert!(!dir.path().join("marker").exists());
    }

    #[test]
    fn resume_dry_run_reports_but_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let config = publish_config(dir.path(), "touch marker", true);
        let s = tagged_strategy(config);

        let plan = s.resume(true).unwrap().expect("release is incomplete");
        assert_eq!(plan.tag_name, "v1.3.0");
        assert!(!s.vcs.release_exists("v1.3.0").unwrap());
        assert!(s.git.force_created_tags.lock().unwrap().is_empty());
        assert!(!dir.path().join("marker").exists());
    }

    /// Only the tagged commit itself is resumed: a checkout before or after
    /// the tag does not hold the tree that was released.
    #[test]
    fn resume_requires_the_checkout_to_be_the_tagged_commit() {
        let s = tagged_strategy(test_config());
        s.git.set_head(&"c".repeat(40));
        assert!(s.resume(false).unwrap().is_none());
        assert!(!s.vcs.release_exists("v1.3.0").unwrap());
    }

    /// A draft is found by its tag (github.rs), so a tag whose draft was
    /// never created gets one, and an existing draft is left alone.
    #[test]
    fn resume_creates_a_missing_draft_release() {
        let mut s = tagged_strategy(test_config());
        s.draft = true;
        assert!(s.resume(false).unwrap().is_some());
        assert_eq!(s.vcs.releases.lock().unwrap().len(), 1);
        assert!(s.resume(false).unwrap().is_none());
        assert_eq!(s.vcs.releases.lock().unwrap().len(), 1);
    }

    #[test]
    fn resume_leaves_an_existing_draft_release_alone() {
        let mut s = with_release(tagged_strategy(test_config()), "v1.3.0");
        s.draft = true;
        assert!(s.resume(false).unwrap().is_none());
        assert_eq!(s.vcs.releases.lock().unwrap().len(), 1);
    }

    #[test]
    fn resume_first_release_measures_from_zero() {
        let s = make_strategy(vec![tag_at("0.1.0", "a")], vec![], test_config());
        let plan = s.resume(false).unwrap().expect("release object is missing");
        assert_eq!(plan.current_version, None);
        assert_eq!(plan.bump, BumpLevel::Minor);
        assert_eq!(
            s.git.between_calls.lock().unwrap().last().unwrap(),
            &(None, "a".repeat(40))
        );
    }
}
