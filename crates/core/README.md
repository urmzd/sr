# sr-core

Release planning and publishing for the [sr CLI](https://github.com/urmzd/sr).

[![crates.io](https://img.shields.io/crates/v/sr-core.svg)](https://crates.io/crates/sr-core)

## Overview

`sr-core` provides the traits, types, and functions that power semantic versioning releases. It includes native Git and GitHub implementations, manifest and lockfile updates, and registry publishers.

## Traits

| Trait | Purpose |
|-------|---------|
| `GitRepository` | Tag discovery, commit listing, tag/push operations |
| `VcsProvider` | Remote release creation/update, asset uploads, verification |
| `CommitParser` | Parse raw commits into conventional commits |
| `CommitClassifier` | Map commit types to bump levels and changelog sections |
| `ChangelogFormatter` | Render changelog entries to text |
| `VersionFileHandler` | Detect, read, and bump version in a specific file format |
| `ReleaseStrategy` | Orchestrate plan + execute |

## Key Types

| Type | Description |
|------|-------------|
| `ReleaseConfig` | Full configuration (branches, tag prefix, version files, etc.) |
| `ReleasePlan` | The computed next release (current version, next version, bump level, commits) |
| `ConventionalCommit` | A parsed conventional commit (type, scope, description, breaking flag) |
| `BumpLevel` | `Patch`, `Minor`, or `Major` |
| `ChangelogEntry` | A single version's changelog data (version, date, commits, compare URL) |
| `ReleaseError` | Unified error type for all release operations |
| `TrunkReleaseStrategy` | Default `ReleaseStrategy` implementation wiring all traits together |

## Key Functions

| Function | Description |
|----------|-------------|
| `determine_bump(commits, classifier)` | Compute the highest bump level from a set of conventional commits |
| `apply_bump(version, bump)` | Apply a bump level to a semver `Version`, returning the new version |
| `bump_version_file(path, new_version)` | Update the version field in a manifest file (Cargo.toml, package.json, pyproject.toml, pom.xml, Gradle, Go) |

## Usage

Add `sr-core` to your `Cargo.toml`:

```toml
[dependencies]
sr-core = "9"
semver = "1"
```

### Applying a version bump

```rust
use semver::Version;
use sr_core::version::{apply_bump, BumpLevel};

let current = Version::new(1, 2, 3);
let next = apply_bump(&current, BumpLevel::Minor);
assert_eq!(next, Version::new(1, 3, 0));
```

For a complete example of wiring Git, GitHub, commit parsing and changelog formatting into a release strategy, see the [CLI implementation](https://github.com/urmzd/sr/blob/main/crates/cli/src/main.rs).

## License

[Apache-2.0](../../LICENSE)
