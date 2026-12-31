### Non-conventional commits are silently ignored

sr only understands commits that match the configured commit pattern (derived from type names defined in `commit.types`; follows [Conventional Commits](https://www.conventionalcommits.org/) by default). Commits that don't match (merge commits, JIRA-style messages, freeform text) are silently skipped during release planning. They won't trigger a version bump or appear in the changelog.

This means:
- **Merge commits** (`Merge pull request #123 from...`): ignored, no impact
- **Squash merges with conventional titles** (`feat: add search`): work perfectly
- **JIRA-style commits** (`PROJ-1234: fix login`): ignored
- **Dependabot commits** (`Bump serde from 1.0 to 1.1`): ignored
- **Freeform messages** (`fixed the bug`, `wip`): ignored

If *all* commits since the last tag are non-conventional, sr exits with code 2 (no releasable changes).

### How merge strategies affect sr

sr reads the commit history from HEAD back to the latest tag. It doesn't care *how* commits landed on the branch, only what the commit messages say.

| Strategy | What sr sees | Impact |
|----------|-------------|--------|
| **Merge commit** (default) | The merge commit itself (`Merge pull request...`) + all individual commits from the branch | Merge commit is ignored (non-conventional). Individual commits are parsed normally. |
| **Squash merge** | A single commit with the PR title as the message | Works perfectly if the PR title is conventional (e.g. `feat: add search`). |
| **Rebase merge** | All individual commits replayed onto the branch | Each commit is parsed independently. Same as regular commits. |
| **Fast-forward** | All individual commits | Same as rebase. |

**Recommendation:** Squash merges with conventional PR titles give the cleanest release history: one commit per PR, one changelog entry per feature/fix.

### `sr release` exits with code 2

Exit code 2 means **no releasable commits** were found since the last tag. Not an error: all commits since the last release are non-bumping types (e.g. `chore`, `docs`, `ci`) or non-conventional messages. To force a release, push a `feat:`/`fix:`/`perf:`/`refactor:` commit (an empty commit works: `git commit --allow-empty -m "fix: trigger release"`).

### Changelog is not generated

sr writes `CHANGELOG.md` by default. To use another path, set `changelog.file` in `sr.yaml`:

```yaml
changelog:
  file: CHANGELOG.md
```

### Version files not updated

Ensure your manifest files are listed in `packages[].version_files` and match a [supported format](https://github.com/urmzd/sr/blob/main/README.md#supported-version-files). Paths must be literal, no glob expansion.

### Tags are not signed

Set `git.sign_tags: true` in `sr.yaml` or pass `--sign-tags`. You must have a GPG or SSH signing key configured in git (`git config user.signingkey`).

### How do binaries get the correct version embedded?

Most build tools read the version from a manifest at compile time:
- `cargo build` reads `CARGO_PKG_VERSION` from `Cargo.toml`
- `npm pack` reads `package.json`
- `uv build` reads `pyproject.toml`

Run `sr prepare` **before** your build step so the bumped manifest is on disk when the build runs. Then `sr release` commits, tags, uploads, and publishes. See [examples/ci/cargo-multi-platform.yml](https://github.com/urmzd/sr/blob/main/examples/ci/cargo-multi-platform.yml) for the three-job shape (prepare → matrix build → release).

### Why doesn't sr run build commands itself?

`sr` is a release-state reconciler, not a task runner. It writes versions, creates tags + releases, invokes typed registry publishers (`cargo publish`, `npm publish`, `docker buildx build --push`, `uv publish`). Running arbitrary shell commands is a CI concern, not sr's.

The one escape hatch is `publish: custom`, which takes a shell command for registries without a built-in publisher (helm, private Maven, etc.).

### Does updating lock files need a network resolve?

No. After bumping the manifests, sr rewrites the affected entries in `Cargo.lock`, `uv.lock`, `poetry.lock` and `package-lock.json` in place (as TOML and JSON, never by invoking a resolver), then stages the lockfile in the release commit. It never shells out to `cargo update`, `uv lock`, `poetry lock` or `npm install`, so the release job needs no registry access and no repo needs a hook to keep its lockfile in sync.

Only locally-sourced entries are touched:

| Lock | Entries rewritten | Left alone |
|---|---|---|
| `Cargo.lock` | `[[package]]` with no `source` | anything with a `source` (registry deps) |
| `uv.lock` | `[[package]]` whose `source` is `editable`, `virtual`, or `directory` | `registry` sources |
| `poetry.lock` | `[[package]]` with `[package.source] type = "directory"` | registry and git sources; `content-hash` covers declared specs, not resolved versions |
| `package-lock.json` | the root `version`, plus `packages` entries naming a workspace member | registry entries, integrity hashes, `link: true` pointers |

`pnpm-lock.yaml` and `yarn.lock` need no sync at all: pnpm records workspace deps as `link:../core` and yarn omits members entirely, so neither stores a member version that a bump could invalidate.

Intra-workspace pins don't go stale either, but each ecosystem gets there differently. uv drops the version specifier for anything resolved through `[tool.uv.sources]` with `workspace = true`, so nothing needs rewriting. Cargo and npm do enforce the requirement, so sr retargets it: a Cargo path dep carrying `{ path = ..., version = ... }` moves to the new version, and an npm sibling range moves from `^1.0.0` to `^2.0.0`. Ranges that stay satisfied (`>=1.0.0`), wildcards, and protocol specs (`workspace:*`, `file:../core`) are deliberately left alone.

Because this reproduces a derived file, each rewrite is pinned to the format it was verified against: `Cargo.lock` v4, `uv.lock` v1 (revision 2), `poetry.lock` lock-version 2.x, `package-lock.json` v3. A newer structural version is refused outright rather than half-edited, because a partially-updated lock in a release commit is worse than a failed release.

Those pins are held honest by a conformance suite (`just conformance`, also run weekly in CI) that builds a fixture, locks it with the real tool, bumps it with sr, re-locks, and requires the files be byte-identical. All four ecosystems pass, including a uv workspace with registry dependencies and environment markers.

### Does sr support cross-compilation?

Not directly. Run your matrix in CI between `sr prepare` and `sr release`. Every build job downloads the prepared manifests (via `actions/upload-artifact` + `download-artifact`), builds for its target platform with the correct version embedded, and uploads its binary. The release job then downloads everything and runs `sr release` to tag + upload. See [examples/ci/cargo-multi-platform.yml](https://github.com/urmzd/sr/blob/main/examples/ci/cargo-multi-platform.yml).

### What happens if a release fails mid-flight?

Re-run `sr release`. Every stage has a strict `is_complete` check reading external state (tag exists? release object exists? assets uploaded? package on registry?). The pipeline picks up exactly where it left off. There's no state file to corrupt.

If the failure came after the tag was pushed, run it from the tagged commit (re-dispatch the workflow on the release branch). sr sees there are no new commits, checks the tagged release, and finishes whatever is missing: release object, assets, publish. See [Recovery from a broken release](https://github.com/urmzd/sr/blob/main/README.md#recovery-from-a-broken-release) for the limits.

### What if the branch moves while a release is running?

Nothing changes about what gets released. `sr plan` resolves the base commit once (HEAD, or `--base-ref`) and locks the release to it: the commit walk is bounded by that SHA, the tag targets exactly that commit (plus the `chore(release)` commit built on it), and the branch push carries only that SHA. With queued CI runs on a busy trunk, each run releases its own commit. If the remote branch has already advanced, the branch push is skipped with a warning and the release completes; the release commit stays reachable through the tag. The next release copies the skipped changelog entry from that tag, so `changelog.file` on the branch still lists every release.

If the *local checkout* moves between plan and execute (something rewrote HEAD under sr, or `--base-ref` doesn't match the checkout), sr refuses with a `base ref moved` error: bumping files on a tree that isn't the planned commit would corrupt the release.

### Monorepo with one release per package?

Not supported. `sr` releases one tag per repo, one version across every package. Per-package tags (`core/v1.2.0`, `cli-v3.0.0`) are deliberately out of scope; that model is what changesets / Lerna are for.

For workspace-aware ecosystems, declare one entry at the workspace root with `publish.workspace: true`; every member publishes at the shared version.

### Migrating from v7.x

Run `sr migrate` or read [migration.md](https://github.com/urmzd/sr/blob/main/crates/cli/docs/migration.md). The v8 jump is breaking: `sr status` → `sr plan`; `packages[].independent` / `tag_prefix` / `hooks` are gone; `publish:` becomes a typed enum; globs in `artifacts`/`stage_files` become literal paths; `sr-manifest.json` is no longer produced.
