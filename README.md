<p align="center">
  <h1 align="center">sr</h1>
  <p align="center">
    Release automation in one static binary: semantic versions and changelogs from conventional commits, publishing to crates.io, npm, PyPI, Docker and Go.
  </p>
</p>

<table align="center">
  <tr>
    <td align="center" width="33%"><a href="#quick-start"><b>Start</b></a><br><sub>Install and preview a release</sub></td>
    <td align="center" width="33%"><a href="docs/reference/github-action.md"><b>GitHub Action</b></a><br><sub>Release on every push</sub></td>
    <td align="center" width="33%"><a href="examples/README.md"><b>Examples</b></a><br><sub>Configs for each ecosystem</sub></td>
  </tr>
  <tr>
    <td align="center" width="33%"><a href="docs/reference/configuration.md"><b>Configuration</b></a><br><sub>Every field in sr.yaml</sub></td>
    <td align="center" width="33%"><a href="docs/reference/cli.md"><b>Commands</b></a><br><sub>Flags, JSON, exit codes</sub></td>
    <td align="center" width="33%"><a href="https://github.com/urmzd/sr/issues"><b>Report a bug</b></a><br><sub>GitHub issues</sub></td>
  </tr>
</table>

<p align="center">
  <a href="https://github.com/urmzd/sr/actions/workflows/ci.yml"><img src="https://github.com/urmzd/sr/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  &nbsp;
  <a href="https://github.com/urmzd/sr/releases"><img src="https://img.shields.io/github/v/release/urmzd/sr" alt="Release"></a>
  &nbsp;
  <a href="https://crates.io/crates/sr-cli"><img src="https://img.shields.io/crates/v/sr-cli" alt="crates.io"></a>
  &nbsp;
  <a href="LICENSE"><img src="https://img.shields.io/github/license/urmzd/sr" alt="License"></a>
</p>

<p align="center">
  <img src="showcase/sr-plan.gif" alt="git log lists a fix, a docs change and a feature since v1.2.0. sr plan then shows the release they make: version 1.3.0, its tag, the Cargo.toml change and the GitHub release" width="80%">
</p>
<p align="center"><em>Three commits in, one release planned. Recorded with sr 9.0.9 on a sample project.</em></p>

## Quick Start

You need `git` and a repository with conventional commits, for example `feat: add search`.

```bash
curl -fsSL https://raw.githubusercontent.com/urmzd/sr/main/install.sh | sh

sr init               # write sr.yaml from the version files it finds
sr plan               # preview the next version, tag and release
sr release --dry-run  # show each step and the changelog, and change nothing
```

Then release from CI on every push to `main`. If a release fails partway, run the job again and sr finishes what is missing.

```yaml
name: Release
on:
  push:
    branches: [main]
  workflow_dispatch:

jobs:
  release:
    runs-on: ubuntu-latest
    permissions:
      contents: write
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - uses: urmzd/sr@v9
```

To run `sr release` on your own machine, set `GH_TOKEN` or `GITHUB_TOKEN`. To embed the new version in binaries that CI builds, add `sr prepare` before the build: see [Multi-platform binaries](docs/reference/github-action.md#multi-platform-binaries). For cargo, Windows and other ways to install, see [Install sr](docs/guides/install.md).

## Features

- **Terraform-shaped verbs**: `sr plan` previews, `sr prepare` writes manifests and changelog, `sr release` applies. Idempotent and safe to re-run.
- **Typed publishers**: built-in cargo, npm, docker, pypi and go. Each queries its registry before publishing and skips when the version is already there.
- **Workspace-aware**: cargo, npm, pnpm, yarn and uv monorepos publish every member in one go, with one tag and one version.
- **Release channels**: named channels (canary, rc, stable) for trunk-based promotion.
- **Self-healing releases**: state lives in git, GitHub and registries. Re-run after a failure and sr finishes whatever is missing.
- **Single static binary**: no runtime, no plugins, no async runtime.

## Examples

Each file in [`examples/`](examples/) is a complete `sr.yaml` for one release scenario. Copy the closest match and adjust paths.

| Example | Description |
|---------|-------------|
| [`cargo-single`](examples/cargo-single.yaml) | Single Rust crate to crates.io |
| [`cargo-workspace`](examples/cargo-workspace.yaml) | Rust workspace; every member publishes at the shared version |
| [`npm-single`](examples/npm-single.yaml) | Single npm package to registry.npmjs.org |
| [`npm-workspace`](examples/npm-workspace.yaml) | npm workspaces (`npm publish --workspaces`) |
| [`pnpm-workspace`](examples/pnpm-workspace.yaml) | pnpm monorepo (`pnpm publish -r`) |
| [`uv-workspace`](examples/uv-workspace.yaml) | uv / Python monorepo to PyPI |
| [`go`](examples/go.yaml) | Go module (tag-only; no registry) |
| [`docker`](examples/docker.yaml) | Container image to any OCI registry |
| [`multi-language`](examples/multi-language.yaml) | Rust core + Node CLI, one tag |
| [`custom`](examples/custom.yaml) | Arbitrary publish command + state check |

See [`examples/ci/`](examples/ci/) for matching `.github/workflows/release.yml` files.

## Configuration

sr reads `sr.yaml` from the repository root. Every field is optional, and `sr init` writes a file with comments. This one publishes each crate in a Rust workspace:

```yaml
packages:
  - path: .
    version_files: [Cargo.toml]
    stage_files: [Cargo.lock]
    publish:
      type: cargo
      workspace: true
```

See the [configuration reference](docs/reference/configuration.md) for every field, publisher and version file.

## Documentation

| Document | What it covers |
|----------|----------------|
| [Configuration](docs/reference/configuration.md) | `sr.yaml` fields, publishers, version files, environment variables |
| [Commands](docs/reference/cli.md) | Flags, JSON output, exit codes, recovery from a failed release |
| [GitHub Action](docs/reference/github-action.md) | Workflows, inputs and outputs |
| [Release to a protected branch](docs/guides/branch-protection.md) | Use a GitHub App with a ruleset |
| [FAQ](docs/reference/faq.md) | Merge strategies, lock files, monorepos |
| [Migration guide](crates/cli/docs/migration.md) | Move between major versions |
| [Contributing](CONTRIBUTING.md) | Set up, test and open a pull request |

[All documentation](docs/README.md)

## Agent Skill

This repo's conventions are available as portable agent skills in [`skills/`](skills/). Once installed, use `/sr` to plan, dry-run, or execute releases from conventional commits.

## License

[Apache-2.0](LICENSE)
