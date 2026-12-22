# AGENTS.md

## Identity

`sr` automates semantic releases from Conventional Commits and `sr.yaml`. Use `sr plan` to preview, `sr prepare` to write manifests and the changelog, and `sr release` to complete the release.

## Architecture

The workspace contains `sr-core` in `crates/core` and `sr-cli` in `crates/cli`. The CLI binary is named `sr`.

### Core Traits

| Trait | Purpose |
|-------|---------|
| `GitRepository` | Tag discovery, commit listing, tag creation, push |
| `VcsProvider` | Remote release creation/update, asset uploads, verification |
| `CommitParser` | Raw commit → conventional commit |
| `CommitClassifier` | Map commit types to bump levels and changelog sections |
| `ChangelogFormatter` | Render changelog entries to text |
| `VersionFileHandler` | Detect, read, and bump version in a specific file format |
| `ReleaseStrategy` | Orchestrate plan + execute |

## Key Files

- `crates/cli/src/main.rs` parses commands and wires the release strategy.
- `crates/core/src/config.rs` defines the configuration.
- `crates/core/src/release.rs` implements the release workflow.
- `crates/core/src/native_git.rs` and `github.rs` implement Git and GitHub operations.
- `crates/core/src/publishers/` contains the registry publishers.
- `action.yml` — GitHub Action composite wrapper
- `sr.yaml` — Release configuration for this workspace

## Commands

| Task | Command |
|------|---------|
| Build | `just build` or `cargo build --workspace` |
| Test | `just test` or `cargo test --workspace` |
| Lint | `just lint` or `cargo clippy --workspace -- -D warnings` |
| Format | `just fmt` or `cargo fmt --all` |
| Check format | `just check-fmt` |
| Install binary | `just install` or `cargo build --release -p sr-cli` |
| Run CLI | `cargo run -p sr-cli -- <ARGS>` |
| Full check | `just check` (format + lint + test) |

## Code Style

- Rust 2024 edition, Apache-2.0 license
- `cargo fmt` and `cargo clippy -- -D warnings` run through `just check`
- TOML editing with `toml_edit` (preserves formatting/comments)
- Templating with `minijinja` for changelogs
- Workspace version: keep both crate versions aligned with `workspace.package.version`

## Supported Version Files

Cargo.toml, package.json, pyproject.toml, pom.xml, build.gradle(.kts), `*.go` (Version var/const).

## Adding a New VCS Provider

1. Review the existing provider in `crates/core/src/github.rs`
2. Implement the `VcsProvider` trait from `sr-core`
3. Wire it into `sr-cli` as a new backend option
4. Add integration tests

## Adding a New Version File Format

1. Implement the `VersionFileHandler` trait in `crates/core/src/version_files.rs`
2. Register the handler in the `all_handlers()` function
3. Add tests with sample files

## Monorepo Support

One tag and version cover the entire repository. Each entry in `packages` selects a path, version files, artifacts and publishing options. See `PackageConfig` in `crates/core/src/config.rs` and workspace discovery in `crates/core/src/workspaces.rs`.
