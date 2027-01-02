# Configuration

sr reads `sr.yaml` from the repository root. Every field is optional and has a default. Run `sr init` to generate a fully-commented `sr.yaml` with every option documented inline.

The config has six top-level sections: `git`, `commit`, `changelog`, `channels`, `vcs`, and `packages`.

## `git`

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `git.tag_prefix` | `string` | `"v"` | Prefix for git tags (e.g. `v1.0.0`) |
| `git.floating_tag` | `bool` | `true` | Create floating major version tags (e.g. `v3` always points to the latest `v3.x.x` release) |
| `git.sign_tags` | `bool` | `false` | Sign annotated tags with GPG/SSH |
| `git.v0_protection` | `bool` | `true` | Prevent a breaking change from bumping `0.x` to `1.0.0`; stays at `0.x` |
| `git.user.name` | `string?` | `null` | Git author/committer name for the release commit and tag. When unset, sr uses the repo's git config (or the env fallback `SR_GIT_USER_NAME`) |
| `git.user.email` | `string?` | `null` | Git author/committer email. When unset, sr uses the repo's git config (or the env fallback `SR_GIT_USER_EMAIL`) |
| `git.skip_patterns` | `string[]` | `["[skip release]", "[skip sr]"]` | Substrings that, when present in a commit message, exclude that commit from release planning and the changelog |

Identity precedence: `--git-user-name` / `--git-user-email` flags > `git.user` in `sr.yaml` > `SR_GIT_USER_NAME` / `SR_GIT_USER_EMAIL` env > git's own resolution. sr passes the identity via `git -c user.name=… -c user.email=…` per invocation and never rewrites persisted git config. `skip_patterns` is a plain substring match against the full commit message, so the token can live in the subject or the body.

## `commit`

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `commit.types` | `object` | See below | Commit types grouped by bump level: `minor`, `patch`, `none` |
| `commit.types.minor` | `string[]` | `["feat"]` | Types that trigger a minor bump |
| `commit.types.patch` | `string[]` | `["fix", "perf", "refactor"]` | Types that trigger a patch bump |
| `commit.types.none` | `string[]` | `["docs", "revert", "chore", "ci", "test", "build", "style"]` | Types that do not trigger a release |

sr derives the commit pattern from the type names and ignores any type not listed. Breaking changes are detected per the [Conventional Commits](https://www.conventionalcommits.org/) spec and trigger a `major` bump regardless of type:

1. **`!` suffix**: e.g. `feat!: new API` or `fix(core)!: rename method`
2. **`BREAKING CHANGE:` footer**: a line starting with `BREAKING CHANGE:` or `BREAKING-CHANGE:` in the commit body

## `changelog`

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `changelog.file` | `string?` | `"CHANGELOG.md"` | Path to the changelog file. Omit to skip changelog generation |
| `changelog.template` | `string?` | `null` | Path to a custom minijinja template file for changelog rendering |
| `changelog.groups` | `ChangelogGroup[]` | See below | Ordered list of changelog sections, each mapping type names to a heading |
| `changelog.groups[].name` | `string` | None (required) | Section heading name |
| `changelog.groups[].content` | `string[]` | None (required) | Commit types that appear in this section. Use `"breaking"` for breaking changes |

When `changelog.file` is set:

- If the file doesn't exist, it's created with a `# Changelog` heading
- If it exists, new entries are inserted after the first heading (prepended, not appended)
- If an earlier release could not push its commit because the branch had moved on, its entry is restored from its tag, below the new one
- Each entry has the format: `## <version> (<date>)`
- Sections appear in the order defined in `changelog.groups`
- Commits link to their full SHA on GitHub when the repo URL is available

### Changelog templates

Set `changelog.template` to a [minijinja](https://docs.rs/minijinja) (Jinja2-compatible) template file for full control over changelog output. When set, it replaces the default markdown format entirely.

| Variable | Type | Description |
|----------|------|-------------|
| `entries` | `ChangelogEntry[]` | Array of release entries (newest first) |
| `entries[].version` | `string` | Version string (e.g. `1.2.3`) |
| `entries[].date` | `string` | Release date (`YYYY-MM-DD`) |
| `entries[].commits` | `ConventionalCommit[]` | Array of commits in this release |
| `entries[].compare_url` | `string?` | GitHub compare URL (may be null) |
| `entries[].repo_url` | `string?` | Repository URL (may be null) |
| `entries[].commits[].sha` | `string` | Full commit SHA |
| `entries[].commits[].type` | `string` | Commit type (e.g. `feat`, `fix`) |
| `entries[].commits[].scope` | `string?` | Commit scope (may be null) |
| `entries[].commits[].description` | `string` | Commit description |
| `entries[].commits[].body` | `string?` | Commit body (may be null) |
| `entries[].commits[].breaking` | `bool` | Whether this is a breaking change |

```yaml
changelog:
  file: CHANGELOG.md
  template: changelog.md.j2
```

`changelog.md.j2`:

```jinja
{% for entry in entries %}
## {{ entry.version }} ({{ entry.date }})
{% for c in entry.commits %}
- {% if c.scope %}**{{ c.scope }}**: {% endif %}{{ c.description }}
{% endfor %}
{% endfor %}
```

## `channels`

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `channels.default` | `string` | `"stable"` | Default channel name used when no `--channel` flag is given |
| `channels.branch` | `string` | `"main"` | The trunk branch that triggers releases (all channels release from this branch) |
| `channels.content` | `Channel[]` | `[{name: "stable"}]` | Array of channel definitions |
| `channels.content[].name` | `string` | None (required) | Channel name (e.g. `canary`, `rc`, `stable`) |
| `channels.content[].prerelease` | `string?` | `null` | Pre-release identifier (e.g. `"canary"`, `"rc"`). None = stable |
| `channels.content[].draft` | `bool` | `false` | Create GitHub release as draft |

Channels model trunk-based promotion from a single branch:

```yaml
channels:
  default: stable
  branch: main
  content:
    - name: canary
      prerelease: canary
    - name: rc
      prerelease: rc
      draft: true
    - name: stable
```

```bash
sr release --channel canary  # 1.2.0-canary.1
sr release --channel rc  # 1.2.0-rc.1
sr release  # 1.2.0 (stable, uses default channel)
```

### Pre-releases

Set `prerelease` on a channel, or pass `sr release --prerelease alpha`, to produce versions like `1.2.0-alpha.1` instead of `1.2.0`:

- The version is based on the latest *stable* tag (pre-release tags are skipped when computing the base)
- The counter auto-increments by scanning existing tags: `1.2.0-alpha.1` → `1.2.0-alpha.2` → ...
- Switching identifiers resets the counter: `1.2.0-alpha.3` → `1.2.0-beta.1`
- The GitHub release is marked as a pre-release
- Floating tags are not updated for pre-releases
- Stable releases (`prerelease: null`) skip over pre-release tags entirely

## `vcs`

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `vcs.github.release_name_template` | `string?` | `null` | Minijinja template for the GitHub release name. Variables: `version`, `tag_name`, `tag_prefix` |

## `packages`

List one entry per package. Every package shares the same global version: `packages[]` declares *where to write versions, what to upload, and how to publish*, not *how to version*.

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `packages[].path` | `string` | None (required) | Directory path relative to repo root. Used for per-package changelog sections and as the working directory for typed publishers. |
| `packages[].version_files` | `string[]` | `[]` (autodetected) | Manifest files to bump. **Literal paths, not globs.** |
| `packages[].version_files_strict` | `bool` | `false` | Fail on unsupported version file formats. |
| `packages[].stage_files` | `string[]` | `[]` | Additional literal paths to stage in the release commit (e.g. `["Cargo.lock"]`). |
| `packages[].artifacts` | `string[]` | `[]` | Literal paths to files to upload as release assets. Every entry must exist on disk before the tag is created. |
| `packages[].changelog` | `ChangelogConfig?` | inherits top-level | Changelog config override for this package. |
| `packages[].publish` | `PublishConfig?` | `null` | Publish target. See [Publishers](#publishers). |

### Publishers

`packages[].publish` is a typed variant: pick the registry type and sr runs the registry check and publish command, with no user shell.

```yaml
packages:
  - path: .
    version_files: [Cargo.toml]
    publish:
      type: cargo  # cargo publish to crates.io

  - path: packages/web
    version_files: [packages/web/package.json]
    publish:
      type: npm  # npm publish; auto-detects pnpm / yarn
      workspace: true  # pnpm publish -r / npm publish --workspaces

  - path: services/api
    publish:
      type: docker
      image: ghcr.io/urmzd/api
      platforms: [linux/amd64, linux/arm64]
```

| Type | Fields | Notes |
|---|---|---|
| `cargo` | `features: string[]`, `registry: string?`, `workspace: bool` | `cargo publish -p <name>`. `workspace: true` iterates `[workspace].members`. |
| `npm` | `registry: string?`, `access: "public"\|"restricted"?`, `workspace: bool` | Auto-detects pnpm / yarn / npm by lockfile. `workspace: true` uses `pnpm publish -r` / `npm publish --workspaces` / `yarn workspaces foreach`. |
| `docker` | `image: string`, `platforms: string[]`, `dockerfile: string?` | `docker buildx build --push` with multi-platform support. |
| `pypi` | `repository: string?`, `workspace: bool`, `dist_dir: string?` | Auto-detects `uv` vs `twine`. `workspace: true` iterates `[tool.uv.workspace].members`; each member's wheel + sdist are resolved from `<package_path>/<dist_dir>` (default `dist/`, matching `uv build --all`). |
| `go` | None | No-op. Go modules publish via git tag, which sr already cuts. |
| `custom` | `command: string`, `check: string?`, `cwd: string?` | Escape hatch for registries without built-in support (helm, private Maven, etc.). |

Each publisher queries its registry to decide if work is needed (e.g. `GET https://crates.io/api/v1/crates/<name>/<version>`: 200 means already published, skip). Re-running `sr release` on an already-published package is a noop.

### Monorepos

One tag, one version, every package. Each package's `version_files` are bumped in lockstep:

```yaml
packages:
  - path: crates/core
    version_files: [crates/core/Cargo.toml]
    publish:
      type: cargo

  - path: crates/cli
    version_files: [crates/cli/Cargo.toml]
    stage_files: [crates/cli/Cargo.lock]
    publish:
      type: cargo
```

For workspace-aware ecosystems, one entry at the root is enough:

```yaml
packages:
  - path: .
    version_files: [Cargo.toml]  # sr finds every [workspace].members crate
    stage_files: [Cargo.lock]
    publish:
      type: cargo
      workspace: true  # publishes every member
```

Per-package changelog sections render automatically when more than one package has commits. The tag is always repo-wide (`git.tag_prefix` + semver); there are no per-package tags.

## Supported version files

| Filename | Key updated | Method | Notes |
|---|---|---|---|
| `Cargo.toml` | `package.version` or `workspace.package.version` | TOML parser | Preserves formatting/comments. Also updates `[workspace.dependencies]` entries that have both `path` and `version` fields. **Auto-discovers workspace members** |
| `package.json` | `version` | JSON parser | Pretty-printed output with trailing newline. **Auto-discovers npm workspace members** |
| `pyproject.toml` | `project.version` or `tool.poetry.version` | TOML parser | Preserves formatting/comments. Supports both PEP 621 and Poetry layouts. **Auto-discovers uv workspace members** |
| `pom.xml` | First `<version>` after `</parent>` (or `</modelVersion>`) | Regex | Skips the `<parent>` block to avoid changing the parent version |
| `build.gradle` | `version = '...'` or `version = "..."` | Regex | Only replaces the first match (avoids changing dependency versions) |
| `build.gradle.kts` | `version = "..."` | Regex | Only replaces the first match |
| `*.go` | `var Version = "..."` or `const Version string = "..."` | Regex | Matches the first `Version` variable/constant declaration |

### Workspace auto-discovery

When bumping a workspace root, sr finds and bumps every member manifest, so list only the root in `version_files`:

| Ecosystem | Root indicator | Members discovered via |
|-----------|---------------|----------------------|
| **Cargo** | `[workspace]` with `members` | `workspace.members` globs → member `Cargo.toml` files (skips `version.workspace = true`) |
| **npm** | `workspaces` array in `package.json` | `workspaces` globs → member `package.json` files (skips members without `version`) |
| **uv** | `[tool.uv.workspace]` with `members` | `tool.uv.workspace.members` globs → member `pyproject.toml` files (skips members without `version`) |

sr keeps lock files and intra-workspace dependency requirements in sync at the same time. `Cargo.lock`, `uv.lock`, `poetry.lock` and `package-lock.json` are rewritten in place and staged in the release commit; Cargo path deps (`{ path = ..., version = ... }`) and npm sibling ranges (`^1.0.0`) are retargeted so a major bump doesn't leave the workspace unresolvable. This is plain data editing: no `cargo update`, `uv lock`, `poetry lock` or `npm install`, and no network access. Registry entries and their hashes are untouched. See the [FAQ](faq.md#does-updating-lock-files-need-a-network-resolve) for the matching rules and verified format versions.

## Environment variables

| Variable | Context | Description |
|----------|---------|-------------|
| `GH_TOKEN` / `GITHUB_TOKEN` | Release | GitHub API token for creating releases and uploading artifacts. Not needed for `--dry-run` |
| `SR_GIT_USER_NAME` | Release | Fallback git author/committer name. Consulted only when neither `--git-user-name` nor `git.user.name` in `sr.yaml` is set |
| `SR_GIT_USER_EMAIL` | Release | Fallback git author/committer email. Same precedence as `SR_GIT_USER_NAME` |
| `SR_BASE_REF` | Plan / Prepare / Release | Fallback for `--base-ref`: the commit the release is locked to. Consulted only when the flag is not given; empty means lock to HEAD at plan time |
| `SR_VERSION` | Publish | The new version string (e.g. `1.2.3`), set in the environment of publisher commands, including `custom` |
| `SR_TAG` | Publish | The new tag name (e.g. `v1.2.3`), set in the environment of publisher commands, including `custom` |

## GitHub Enterprise Server

sr works with GHES with no extra configuration. It reads the `origin` remote hostname (e.g. `ghes.example.com`) and uses it for changelog links, compare URLs, and REST API calls (`https://ghes.example.com/api/v3`). Set `GH_TOKEN` (or `GITHUB_TOKEN`) to a token with access to your GHES instance.

## Limitations

- **GitHub only**: GitHub.com and GitHub Enterprise Server are the only supported VCS providers.

## Example config

```yaml
# sr.yaml

git:
  tag_prefix: "v"
  floating_tag: true
  sign_tags: false
  v0_protection: true
  # Override the release commit/tag identity. When omitted, sr uses the
  # repo's git config (or SR_GIT_USER_NAME / SR_GIT_USER_EMAIL env vars).
  # user:
  #   name: "sr-releaser[bot]"
  #   email: "sr-releaser[bot]@users.noreply.github.com"
  skip_patterns:
    - "[skip release]"
    - "[skip sr]"

commit:
  types:
    minor:
      - feat
    patch:
      - fix
      - perf
      - refactor
    none:
      - docs
      - revert
      - chore
      - ci
      - test
      - build
      - style

changelog:
  file: CHANGELOG.md
  groups:
    - name: breaking
      content:
        - breaking
    - name: features
      content:
        - feat
    - name: bug-fixes
      content:
        - fix
    - name: performance
      content:
        - perf
    - name: refactoring
      content:
        - refactor
    - name: misc
      content:
        - docs
        - revert
        - chore
        - ci
        - test
        - build
        - style

channels:
  default: stable
  branch: main
  content:
    - name: stable

vcs:
  github:
    release_name_template: "{{ tag_name }}"

packages:
  - path: .
    version_files:
      - Cargo.toml
    stage_files:
      - Cargo.lock
    # artifacts: literal paths, built in CI between `sr prepare` and `sr release`
    # artifacts:
    #   - release-assets/sr-x86_64-unknown-linux-musl
    #   - release-assets/sr-aarch64-apple-darwin
    publish:
      type: cargo
      workspace: true  # iterates every [workspace].members crate
```

More complete examples (pnpm, uv, docker, multi-language, custom) live in [`examples/`](../../examples/README.md).
