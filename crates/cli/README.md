# sr-cli

The CLI binary for [sr](https://github.com/urmzd/sr), which automates semantic releases from Conventional Commits.

[![crates.io](https://img.shields.io/crates/v/sr-cli.svg)](https://crates.io/crates/sr-cli)

## Installation

### From crates.io

```bash
cargo install sr-cli
```

### From source

```bash
cargo install --path crates/cli
```

### Binary download

Pre-built binaries are available on the [releases page](https://github.com/urmzd/sr/releases).

## Quick Start

```bash
# Create sr.yaml and review the detected version files
sr init
sr config --resolved

# Preview changes without writing files
sr plan

# Optional when CI builds artifacts that need the new version
sr prepare

# Commit, tag, push and publish according to sr.yaml
sr release
```

Run `sr completions bash` for shell completions, `sr migrate` for the migration guide and `sr update` to update the binary.

## Configuration

`sr` reads `sr.yaml` from the repository root. See the [configuration reference](https://github.com/urmzd/sr/blob/main/docs/reference/configuration.md) for every field.

## Prerequisites

- `git` — for all repository operations
- Set `GH_TOKEN` or `GITHUB_TOKEN` for GitHub releases. In Actions, pass a token with permission to write repository contents.

## License

[Apache-2.0](../../LICENSE)
