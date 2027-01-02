# GitHub Action

The action installs `sr` and runs one verb. The default is `release`.

## Release on every push

Release on every push to `main`. The `workflow_dispatch` trigger lets you re-run a partially failed release; sr reconciles missing state idempotently, no special flag needed:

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

When `cargo publish` / `npm publish` builds and uploads internally, this one step is enough.

## Preview on pull requests

Preview the next version on pull requests without cutting a release:

```yaml
- uses: urmzd/sr@v9
  with:
    mode: plan
```

## Use the outputs

Use outputs in later steps:

```yaml
- uses: urmzd/sr@v9
  id: sr
- if: steps.sr.outputs.released == 'true'
  run: echo "Released ${{ steps.sr.outputs.version }}"
```

## Pin and verify

Verify the downloaded binary with a SHA256 checksum, and pin the action to a full-length commit SHA for maximum security:

```yaml
- uses: urmzd/sr@<commit-sha>
  with:
    sha256: "abc123..."
```

## Multi-platform binaries

To attach binaries for several targets, split the release into three jobs. `prepare` writes the new version to the manifests, `build` compiles each target with that version, and `release` tags, uploads and publishes.

<!-- fsrc src="../../examples/ci/cargo-multi-platform.yml" fence="auto" -->
```yaml
# Rust CLI with pre-built binaries attached to the GitHub release for
# multiple platforms. Uses the `plan → prepare → build (matrix) → release`
# shape so each binary embeds the correct new version.
#
# Flow:
#   1. `prepare` bumps Cargo.toml to the planned next version and uploads
#      the bumped manifest as a workflow artifact.
#   2. Each build job downloads the bumped manifest, builds its target, and
#      uploads the binary as a workflow artifact.
#   3. `release` downloads all prepared files + binaries, commits, tags,
#      creates the GitHub release, uploads assets, and publishes.
#
# Only `release` publishes, so only it gets the `release` environment and
# `id-token: write` for crates.io trusted publishing.

name: Release
on:
  push:
    branches: [main]

jobs:
  prepare:
    runs-on: ubuntu-latest
    outputs:
      version: ${{ steps.sr.outputs.version }}
      tag: ${{ steps.sr.outputs.tag }}
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0

      - uses: urmzd/sr@v9
        id: sr
        with:
          mode: prepare

      - uses: actions/upload-artifact@v4
        with:
          name: prepared-manifests
          # Ship every file `sr prepare` may have touched.
          path: |
            Cargo.toml
            Cargo.lock
            CHANGELOG.md
            crates/**/Cargo.toml

  build:
    needs: prepare
    if: needs.prepare.outputs.version != ''
    strategy:
      fail-fast: false
      matrix:
        include:
          - target: x86_64-unknown-linux-musl
            os: ubuntu-latest
          - target: aarch64-unknown-linux-musl
            os: ubuntu-latest
          - target: x86_64-apple-darwin
            os: macos-latest
          - target: aarch64-apple-darwin
            os: macos-latest
    runs-on: ${{ matrix.os }}
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0

      - uses: actions/download-artifact@v4
        with:
          name: prepared-manifests
          path: .

      - uses: dtolnay/rust-toolchain@stable
        with:
          targets: ${{ matrix.target }}

      - run: cargo build --release --locked --target ${{ matrix.target }}

      - name: Stage artifact
        run: |
          mkdir -p release-assets
          cp "target/${{ matrix.target }}/release/sr" "release-assets/sr-${{ matrix.target }}"

      - uses: actions/upload-artifact@v4
        with:
          name: binary-${{ matrix.target }}
          path: release-assets/sr-${{ matrix.target }}

  release:
    needs: [prepare, build]
    runs-on: ubuntu-latest
    environment: release
    permissions:
      contents: write
      id-token: write
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0

      - uses: actions/download-artifact@v4
        with:
          name: prepared-manifests
          path: .

      - uses: actions/download-artifact@v4
        with:
          path: release-assets
          pattern: binary-*
          merge-multiple: true

      - uses: rust-lang/crates-io-auth-action@v1
        id: crates-io

      - uses: urmzd/sr@v9
        env:
          CARGO_REGISTRY_TOKEN: ${{ steps.crates-io.outputs.token }}
```
<!-- /fsrc -->

Workflows for other ecosystems are in [`examples/ci/`](../../examples/ci/README.md).

## Inputs

| Input | Description | Default |
|-------|-------------|---------|
| `mode` | `plan` \| `prepare` \| `release` | `release` |
| `dry-run` | Deprecated alias for `mode: plan` | `false` |
| `github-token` | GitHub token for creating releases | `${{ github.token }}` |
| `git-user-name` | Git author/committer name for the release commit and tag. Pass empty to defer to `sr.yaml` (`git.user.name`) or the repo's git config | `sr-releaser[bot]` |
| `git-user-email` | Git author/committer email for the release commit and tag. Pass empty to defer to `sr.yaml` (`git.user.email`) or the repo's git config | `sr-releaser[bot]@users.noreply.github.com` |
| `artifacts` | Literal paths to artifact files to upload (space-separated) | `""` |
| `channel` | Release channel (e.g. canary, rc, stable) | `""` |
| `prerelease` | Pre-release identifier (e.g. alpha, beta, rc) | `""` |
| `stage-files` | Additional literal paths to stage in the release commit (space-separated) | `""` |
| `sign-tags` | Sign tags with GPG/SSH | `false` |
| `draft` | Create GitHub release as a draft | `false` |
| `base-ref` | Commit to release (ref or SHA), locked at plan time so queued runs each release their own commit | `${{ github.sha }}` |
| `sha256` | Expected SHA256 checksum of the sr binary (hex string) | `""` |

## Outputs

| Output | Description |
|--------|-------------|
| `version` | The planned or released version, set in every mode |
| `previous-version` | The previous version before this release (empty if first release) |
| `tag` | The git tag name, set in every mode |
| `bump` | The bump level applied (`major`/`minor`/`patch`, empty if no release) |
| `floating-tag` | The floating major tag (e.g. `v3`, empty if disabled or no release) |
| `commit-count` | Number of commits included in this release |
| `released` | Whether a release was created (`true`/`false`) |
| `json` | Full release metadata as JSON (empty if no release) |
