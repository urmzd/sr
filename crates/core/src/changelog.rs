use serde::Serialize;

use crate::commit::ConventionalCommit;
use crate::config::ChangelogGroup;
use crate::error::ReleaseError;

/// A single changelog entry representing a release.
#[derive(Debug, Clone, Serialize)]
pub struct ChangelogEntry {
    pub version: String,
    pub date: String,
    /// All commits in this release, flat. Used when rendering a single-package
    /// repo or when `package_sections` is empty (flat layout).
    pub commits: Vec<ConventionalCommit>,
    pub compare_url: Option<String>,
    pub repo_url: Option<String>,
    /// Optional per-package sections (path + its commits). When `len() > 1`,
    /// the default formatter renders per-package subsections under the
    /// version header instead of a flat list. Ignored for single-package
    /// repos or when only one package had commits.
    #[serde(default)]
    pub package_sections: Vec<PackageSection>,
}

/// One package's commits under a release entry. Used for per-package
/// sectioning in monorepos.
#[derive(Debug, Clone, Serialize)]
pub struct PackageSection {
    /// Package path (matches `Config.packages[].path`).
    pub path: String,
    pub commits: Vec<ConventionalCommit>,
}

/// A rendered group of commits for template context.
#[derive(Debug, Clone, Serialize)]
pub struct RenderedGroup {
    pub name: String,
    pub commits: Vec<ConventionalCommit>,
}

const RELEASE_MARKER_PREFIX: &str = "<!-- sr:release ";

/// The line written above each release's entry in the changelog file.
pub fn release_marker(version: &str) -> String {
    format!("{RELEASE_MARKER_PREFIX}{version} -->")
}

/// Whether `line` opens the entry for `version`: the marker, or the built-in
/// heading in files written before the marker existed.
pub fn opens_release(line: &str, version: &str) -> bool {
    line == release_marker(version) || line.starts_with(&format!("## {version} ("))
}

/// Split a changelog file into its header and everything after it.
pub fn split_header(changelog: &str) -> (&str, &str) {
    changelog.split_at(changelog.find("\n\n").unwrap_or(changelog.len()))
}

/// The entry for `version` that its release commit added to the changelog,
/// without the marker. `released` is the file in the release commit and
/// `base` the file in that commit's parent.
///
/// Comparing the two finds the entry whatever template rendered it. Returns
/// `None` when the commit did more than insert entries at the top.
pub fn added_entry(released: &str, base: &str, version: &str) -> Option<String> {
    let added = split_header(released)
        .1
        .strip_suffix(split_header(base).1)?
        .trim();
    if !opens_release(added.lines().next()?, version) {
        return None;
    }
    let entry = added
        .strip_prefix(&release_marker(version))
        .unwrap_or(added)
        .trim_start();
    // The same commit may also have restored older entries below its own.
    let end = entry
        .find(&format!("\n{RELEASE_MARKER_PREFIX}"))
        .unwrap_or(entry.len());
    Some(entry[..end].trim_end().to_string())
}

/// Formats changelog entries into a string representation.
pub trait ChangelogFormatter: Send + Sync {
    fn format(&self, entries: &[ChangelogEntry]) -> Result<String, ReleaseError>;
}

/// Default formatter using changelog groups.
/// When a custom template is provided, renders using minijinja.
pub struct DefaultChangelogFormatter {
    template: Option<String>,
    groups: Vec<ChangelogGroup>,
}

impl DefaultChangelogFormatter {
    pub fn new(template: Option<String>, groups: Vec<ChangelogGroup>) -> Self {
        Self { template, groups }
    }

    /// Resolve template: if it's a file path that exists, read it.
    /// Otherwise treat as inline template string.
    fn resolve_template(&self) -> Option<String> {
        let tmpl = self.template.as_ref()?;
        if std::path::Path::new(tmpl).exists() {
            std::fs::read_to_string(tmpl).ok()
        } else {
            Some(tmpl.clone())
        }
    }

    /// Build rendered groups from commits using configured groups.
    fn build_groups(&self, commits: &[ConventionalCommit]) -> Vec<RenderedGroup> {
        self.groups
            .iter()
            .map(|group| {
                let group_commits: Vec<_> = commits
                    .iter()
                    .filter(|c| {
                        if group.content.contains(&"breaking".to_string()) {
                            c.breaking
                        } else {
                            !c.breaking && group.content.contains(&c.r#type)
                        }
                    })
                    .cloned()
                    .collect();
                RenderedGroup {
                    name: group.name.clone(),
                    commits: group_commits,
                }
            })
            .collect()
    }
}

impl ChangelogFormatter for DefaultChangelogFormatter {
    fn format(&self, entries: &[ChangelogEntry]) -> Result<String, ReleaseError> {
        if let Some(template_str) = self.resolve_template() {
            // Build groups for each entry and pass to template.
            #[derive(Serialize)]
            struct TemplateEntry {
                version: String,
                date: String,
                groups: Vec<RenderedGroup>,
                compare_url: Option<String>,
                repo_url: Option<String>,
            }

            let template_entries: Vec<_> = entries
                .iter()
                .map(|e| TemplateEntry {
                    version: e.version.clone(),
                    date: e.date.clone(),
                    groups: self.build_groups(&e.commits),
                    compare_url: e.compare_url.clone(),
                    repo_url: e.repo_url.clone(),
                })
                .collect();

            let mut env = minijinja::Environment::new();
            env.add_template("changelog", &template_str)
                .map_err(|e| ReleaseError::Changelog(format!("invalid template: {e}")))?;
            let tmpl = env
                .get_template("changelog")
                .map_err(|e| ReleaseError::Changelog(format!("template error: {e}")))?;
            let output = tmpl
                .render(minijinja::context! { entries => template_entries })
                .map_err(|e| ReleaseError::Changelog(format!("template render error: {e}")))?;
            return Ok(output.trim_end().to_string());
        }

        // Built-in default format using groups.
        let mut output = String::new();

        for entry in entries {
            output.push_str(&format!("## {} ({})\n", entry.version, entry.date));

            // Decide: per-package sections vs. flat.
            //
            // Use per-package sections when more than one package has commits
            // in this release. Single-package repos (or releases where only
            // one package changed) render flat for readability.
            let non_empty_sections: Vec<&PackageSection> = entry
                .package_sections
                .iter()
                .filter(|s| !s.commits.is_empty())
                .collect();
            let multi_package = non_empty_sections.len() > 1;

            if multi_package {
                for section in &non_empty_sections {
                    output.push_str(&format!("\n### {}\n", section.path));
                    render_groups(
                        &mut output,
                        &self.build_groups(&section.commits),
                        entry.repo_url.as_deref(),
                        /*heading_level=*/ 4,
                    );
                }
            } else {
                render_groups(
                    &mut output,
                    &self.build_groups(&entry.commits),
                    entry.repo_url.as_deref(),
                    /*heading_level=*/ 3,
                );
            }

            if let Some(url) = &entry.compare_url {
                output.push_str(&format!("\n[Full Changelog]({url})\n"));
            }

            output.push('\n');
        }

        Ok(output.trim_end().to_string())
    }
}

fn render_groups(
    output: &mut String,
    groups: &[RenderedGroup],
    repo_url: Option<&str>,
    heading_level: usize,
) {
    let heading_marker = "#".repeat(heading_level);
    for group in groups {
        if group.commits.is_empty() {
            continue;
        }
        let title = group
            .name
            .split('-')
            .map(|w| {
                let mut c = w.chars();
                match c.next() {
                    None => String::new(),
                    Some(f) => f.to_uppercase().to_string() + c.as_str(),
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        output.push_str(&format!("\n{heading_marker} {title}\n\n"));
        for commit in &group.commits {
            format_commit_line(output, commit, repo_url);
        }
    }
}

fn format_commit_line(output: &mut String, commit: &ConventionalCommit, repo_url: Option<&str>) {
    let short_sha = &commit.sha[..7.min(commit.sha.len())];
    let sha_display = match repo_url {
        Some(url) => format!("[{short_sha}]({url}/commit/{})", commit.sha),
        None => short_sha.to_string(),
    };
    if let Some(scope) = &commit.scope {
        output.push_str(&format!(
            "- **{scope}**: {} ({sha_display})\n",
            commit.description
        ));
    } else {
        output.push_str(&format!("- {} ({sha_display})\n", commit.description));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::default_changelog_groups;

    fn make_commit(
        type_: &str,
        desc: &str,
        scope: Option<&str>,
        breaking: bool,
    ) -> ConventionalCommit {
        ConventionalCommit {
            sha: "abc1234def5678".into(),
            r#type: type_.into(),
            scope: scope.map(Into::into),
            description: desc.into(),
            body: None,
            breaking,
        }
    }

    fn entry(commits: Vec<ConventionalCommit>, compare_url: Option<&str>) -> ChangelogEntry {
        ChangelogEntry {
            version: "1.0.0".into(),
            date: "2025-01-01".into(),
            commits,
            compare_url: compare_url.map(Into::into),
            repo_url: None,
            package_sections: Vec::new(),
        }
    }

    fn format(entries: &[ChangelogEntry]) -> String {
        DefaultChangelogFormatter::new(None, default_changelog_groups())
            .format(entries)
            .unwrap()
    }

    #[test]
    fn added_entry_reads_only_the_release_that_was_committed() {
        let base = "# Changelog\n\n<!-- sr:release 1.0.0 -->\n## 1.0.0 (2025-01-01)\n\n- one\n";
        let own = "<!-- sr:release 1.2.0 -->\n## 1.2.0 (2025-01-03)\n\n- three\n";
        let restored = "\n\n<!-- sr:release 1.1.0 -->\n## 1.1.0 (2025-01-02)\n\n- two\n";
        let rest = split_header(base).1;

        let released = format!("# Changelog\n\n{own}{restored}{rest}");
        assert_eq!(
            added_entry(&released, base, "1.2.0").as_deref(),
            Some("## 1.2.0 (2025-01-03)\n\n- three")
        );
        // Not the release this commit was made for.
        assert_eq!(added_entry(&released, base, "1.1.0"), None);
        // The first release creates the file.
        let first = format!("# Changelog\n\n{own}");
        assert_eq!(
            added_entry(&first, "", "1.2.0").as_deref(),
            Some("## 1.2.0 (2025-01-03)\n\n- three")
        );
        // A commit that also rewrote older entries is not a plain insert.
        let rewritten = released.replace("- one", "- edited");
        assert_eq!(added_entry(&rewritten, base, "1.2.0"), None);
    }

    /// Custom templates need not use the built-in heading, so only the marker
    /// identifies their entries.
    #[test]
    fn added_entry_supports_custom_templates_and_entries_without_a_marker() {
        let base = "# Changelog\n\nRelease 1.0.0\n- one\n";
        let rest = split_header(base).1;
        let custom =
            format!("# Changelog\n\n<!-- sr:release 1.1.0 -->\nRelease 1.1.0\n- two\n{rest}");
        assert_eq!(
            added_entry(&custom, base, "1.1.0").as_deref(),
            Some("Release 1.1.0\n- two")
        );
        let unmarked = format!("# Changelog\n\n## 1.1.0 (2025-01-02)\n\n- two\n{rest}");
        assert_eq!(
            added_entry(&unmarked, base, "1.1.0").as_deref(),
            Some("## 1.1.0 (2025-01-02)\n\n- two")
        );
        assert_eq!(added_entry(base, base, "1.1.0"), None);
    }

    #[test]
    fn format_features_only() {
        let out = format(&[entry(
            vec![make_commit("feat", "add button", None, false)],
            None,
        )]);
        assert!(out.contains("## 1.0.0"));
        assert!(out.contains("### Features"));
        assert!(out.contains("add button"));
    }

    #[test]
    fn format_fixes_only() {
        let out = format(&[entry(
            vec![make_commit("fix", "null check", None, false)],
            None,
        )]);
        assert!(out.contains("### Bug Fixes"));
        assert!(out.contains("null check"));
    }

    #[test]
    fn format_breaking_changes() {
        let out = format(&[entry(
            vec![make_commit("feat", "new API", None, true)],
            None,
        )]);
        assert!(out.contains("### Breaking"));
    }

    #[test]
    fn format_mixed_commits() {
        let commits = vec![
            make_commit("feat", "add button", None, false),
            make_commit("fix", "null check", None, false),
            make_commit("feat", "breaking thing", None, true),
        ];
        let out = format(&[entry(commits, None)]);
        assert!(out.contains("### Features"));
        assert!(out.contains("### Bug Fixes"));
        assert!(out.contains("### Breaking"));
    }

    #[test]
    fn format_with_scope() {
        let out = format(&[entry(
            vec![make_commit("feat", "add flag", Some("cli"), false)],
            None,
        )]);
        assert!(out.contains("**cli**:"));
    }

    #[test]
    fn format_with_compare_url() {
        let out = format(&[entry(
            vec![make_commit("feat", "add button", None, false)],
            Some("https://github.com/o/r/compare/v0.1.0...v1.0.0"),
        )]);
        assert!(out.contains("[Full Changelog]"));
    }

    #[test]
    fn format_empty_entries() {
        let out = format(&[entry(vec![], None)]);
        assert!(!out.contains("### Features"));
        assert!(!out.contains("### Bug Fixes"));
    }

    #[test]
    fn format_with_commit_links() {
        let mut e = entry(vec![make_commit("feat", "add button", None, false)], None);
        e.repo_url = Some("https://github.com/o/r".into());
        let out = format(&[e]);
        assert!(out.contains("[abc1234](https://github.com/o/r/commit/abc1234def5678)"));
    }

    #[test]
    fn format_breaking_at_top() {
        let commits = vec![
            make_commit("feat", "add button", None, false),
            make_commit("feat", "breaking thing", None, true),
        ];
        let out = format(&[entry(commits, None)]);
        let breaking_pos = out.find("### Breaking").unwrap();
        let features_pos = out.find("### Features").unwrap();
        assert!(breaking_pos < features_pos);
    }

    #[test]
    fn format_misc_catch_all() {
        let commits = vec![
            make_commit("feat", "add button", None, false),
            make_commit("chore", "tidy up", None, false),
            make_commit("ci", "fix pipeline", None, false),
        ];
        let out = format(&[entry(commits, None)]);
        assert!(out.contains("### Misc"));
        assert!(out.contains("tidy up"));
        assert!(out.contains("fix pipeline"));
    }

    #[test]
    fn format_breaking_excluded_from_type_sections() {
        let commits = vec![
            make_commit("feat", "normal feature", None, false),
            make_commit("feat", "breaking feature", None, true),
        ];
        let out = format(&[entry(commits, None)]);
        let features_section_start = out.find("### Features").unwrap();
        let features_section_end = out[features_section_start..]
            .find("\n### ")
            .map(|p| features_section_start + p)
            .unwrap_or(out.len());
        let features_section = &out[features_section_start..features_section_end];
        assert!(features_section.contains("normal feature"));
        assert!(!features_section.contains("breaking feature"));
    }

    #[test]
    fn custom_template_renders() {
        let template = r#"{% for entry in entries %}Release {{ entry.version }}
{% for group in entry.groups %}{% if group.commits %}{{ group.name }}:
{% for c in group.commits %}- {{ c.description }}
{% endfor %}{% endif %}{% endfor %}{% endfor %}"#;
        let formatter =
            DefaultChangelogFormatter::new(Some(template.into()), default_changelog_groups());
        let out = formatter
            .format(&[entry(
                vec![
                    make_commit("feat", "add button", None, false),
                    make_commit("fix", "null check", None, false),
                ],
                None,
            )])
            .unwrap();
        assert!(out.contains("Release 1.0.0"));
        assert!(out.contains("- add button"));
        assert!(out.contains("- null check"));
        assert!(!out.contains("### Features"));
    }

    #[test]
    fn invalid_template_returns_error() {
        let template = "{% invalid %}";
        let formatter =
            DefaultChangelogFormatter::new(Some(template.into()), default_changelog_groups());
        let result = formatter.format(&[entry(vec![], None)]);
        assert!(result.is_err());
    }
}
