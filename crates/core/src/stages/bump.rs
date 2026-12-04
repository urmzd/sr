//! Bump every package's version files and write the changelog to disk.
//!
//! Writes the same global version to every `packages[].version_files` entry.
//! Populates `ctx.bumped_files` so [`super::commit::Commit`] can stage them
//! all in a single release commit.

use std::fs;
use std::path::Path;

use super::{Stage, StageContext};
use crate::error::ReleaseError;
use crate::version_files::{
    bump_version_file, discover_lock_files, is_supported_version_file, sync_lock_files,
};

pub struct Bump;

impl Stage for Bump {
    fn name(&self) -> &'static str {
        "bump"
    }

    fn run(&self, ctx: &mut StageContext<'_>) -> Result<(), ReleaseError> {
        // Gather every manifest file across all packages. A file that appears
        // under multiple packages is deduped — no double-write.
        let mut all_version_files: Vec<(String, bool)> = Vec::new(); // (file, strict)
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        for pkg in &ctx.config.packages {
            let strict = pkg.version_files_strict;
            for f in ctx.config.version_files_for(pkg) {
                if seen.insert(f.clone()) {
                    all_version_files.push((f, strict));
                }
            }
        }

        // Changelog path: use the repo-level config (per-package overrides are
        // still available, but the default is one changelog per repo).
        let changelog_file = ctx.config.changelog.file.clone();

        if ctx.dry_run {
            for (file, strict) in &all_version_files {
                let filename = Path::new(file)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                if is_supported_version_file(filename) {
                    eprintln!("[dry-run] Would bump version in: {file}");
                } else if *strict {
                    return Err(ReleaseError::VersionBump(format!(
                        "unsupported version file: {filename}"
                    )));
                } else {
                    eprintln!("[dry-run] warning: unsupported version file, would skip: {file}");
                }
            }
            let stage_files: Vec<String> = ctx
                .config
                .packages
                .iter()
                .flat_map(|p| p.stage_files.clone())
                .collect();
            if !stage_files.is_empty() {
                eprintln!(
                    "[dry-run] Would stage additional files: {}",
                    stage_files.join(", ")
                );
            }
            return Ok(());
        }

        let mut files_to_stage: Vec<String> = Vec::new();
        let mut bumped_packages: Vec<String> = Vec::new();
        for (file, strict) in &all_version_files {
            match bump_version_file(Path::new(file), ctx.version_str) {
                Ok(outcome) => {
                    files_to_stage.push(file.clone());
                    for extra_path in outcome.extra_files {
                        files_to_stage.push(extra_path.to_string_lossy().into_owned());
                    }
                    bumped_packages.extend(outcome.package_names);
                }
                Err(e) if !*strict => {
                    eprintln!("warning: {e} — skipping {file}");
                }
                Err(e) => return Err(e),
            }
        }

        // Sync lock files once every manifest is bumped, so each lock sees the
        // complete set of packages that moved — an entry can name a package
        // whose manifest lives in a different part of the tree.
        sync_lock_files(&files_to_stage, ctx.version_str, &bumped_packages)?;

        // Auto-discover and stage lock files associated with bumped manifests.
        for lock_file in discover_lock_files(&files_to_stage) {
            let lock_str = lock_file.to_string_lossy().into_owned();
            if !files_to_stage.contains(&lock_str) {
                files_to_stage.push(lock_str);
            }
        }

        // Write changelog file if configured. Path goes into bumped_files
        // so Commit stages it alongside the version files.
        if let Some(cf) = &changelog_file {
            let path = Path::new(cf);
            let existing = if path.exists() {
                fs::read_to_string(path).map_err(|e| ReleaseError::Changelog(e.to_string()))?
            } else {
                String::new()
            };
            let (header, rest) = existing.split_at(existing.find("\n\n").unwrap_or(existing.len()));
            let top = rest.trim_start().lines().next().unwrap_or_default();
            let marker = format!("<!-- sr:release {} -->", ctx.version_str);
            let default_heading = format!("## {} (", ctx.version_str);
            // Keep the exact bytes shipped by prepare, including for a
            // custom template or a date change between jobs. Also recognize
            // the built-in heading in artifacts produced before the marker.
            if top != marker && !top.starts_with(&default_heading) {
                let header = if header.is_empty() {
                    "# Changelog"
                } else {
                    header
                };
                let new_content = format!("{header}\n\n{marker}\n{}\n{rest}", ctx.changelog_body);
                fs::write(path, new_content).map_err(|e| ReleaseError::Changelog(e.to_string()))?;
            }
        }

        // Changelog file is staged first so tests and diffs see a stable order.
        let mut ordered: Vec<String> = Vec::new();
        if let Some(cf) = changelog_file {
            ordered.push(cf);
        }
        ordered.extend(files_to_stage);
        ctx.bumped_files = ordered;
        Ok(())
    }
}
