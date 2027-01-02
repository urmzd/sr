# Commands

sr has three main verbs. `sr plan` previews a release, `sr prepare` writes files, and `sr release` completes it.

## Plan, prepare, release

| Verb | Reads | Writes |
|---|---|---|
| `sr plan` | VCS + registries | None (preview only) |
| `sr prepare` | config + commits | manifest files + changelog (no git) |
| `sr release` | everything | commit, tag, push, release, upload, publish |

sr does not run user shell commands. Build artifacts in CI between `sr prepare` and `sr release` so binaries, wheels and packed tarballs embed the bumped version.

Most users run only `sr release` in CI. Use `sr prepare` when pre-built artifacts must embed the new version. See [Multi-platform binaries](github-action.md#multi-platform-binaries).

## All commands

| Command | Description |
|---------|-------------|
| `sr plan` | Preview the next release: version, tag, resource diff. No side effects. |
| `sr prepare` | Bump version files + write changelog to disk. No commit, tag, or push. |
| `sr release` | Execute the release: commit, tag, push, create GH release, upload, publish. Idempotent. |
| `sr config` | Validate and display resolved configuration. |
| `sr init [example]` | Create `sr.yaml`. Pass an example name to scaffold from a template (`sr init --list`). |
| `sr completions` | Generate shell completions (bash, zsh, fish, powershell, elvish). |
| `sr update` | Update sr to the latest version. |
| `sr migrate` | Show migration guide. |

## Common flags

```bash
sr plan --format json  # machine-readable plan output
sr prepare --prerelease alpha  # bump to a prerelease (1.2.0-alpha.1)
sr release --dry-run  # preview without making changes
sr release -c canary  # release via named channel
sr release --prerelease rc  # produce 1.2.0-rc.1
sr release --sign-tags  # sign tags with GPG/SSH (git tag -s)
sr release --draft  # create GitHub release as a draft
sr release --artifacts dist/app.tar.gz  # upload literal path as release asset
sr release --stage-files Cargo.lock  # stage additional files in the release commit
sr release --base-ref "$GITHUB_SHA"  # lock the release to a specific commit
sr config --resolved  # show config with defaults applied
sr init pnpm-workspace  # scaffold from a bundled example
sr init --list  # list available examples
sr init --force  # overwrite existing config
```

## JSON output

`sr prepare` and `sr release` print this JSON to stdout on success. `sr plan` prints it only with `--format json`:

```json
{
  "version": "1.2.3",
  "previous_version": "1.2.2",
  "tag": "v1.2.3",
  "bump": "patch",
  "floating_tag": "v1",
  "commit_count": 4,
  "base_sha": "<full commit SHA>"
}
```

With `--format json`, `sr plan` also includes a `resources` array (Terraform-style resource diff). Diagnostics and publisher output (`npm publish`, `cargo publish`, custom commands) go to stderr; stdout is always clean JSON, or empty on exit code 2.

## Exit codes

| Code | Meaning |
|------|---------|
| `0` | Success. The planned/released metadata is printed to stdout as JSON. |
| `1` | Real error: configuration issue, git failure, VCS provider error, publish failure, etc. |
| `2` | No releasable changes: no new commits or no releasable commit types since the last tag, and the release at that tag is complete. |

## Release execution order

1. **Parse commits**: determine version bump from commits since the last tag
2. **Bump version files**: every `packages[].version_files` entry across every package is rewritten on disk to the new version (workspace roots auto-expand to members)
3. **Write changelog**: `changelog.file` is updated (if configured)
4. **Validate artifacts**: every declared `artifacts` path must exist on disk (built in CI between `sr prepare` and `sr release`)
5. **Git commit**: bumped manifests + changelog + `stage_files` are committed as `chore(release): <tag> [skip ci]`
6. **Create and push tag**: annotated tag at HEAD (signed with GPG/SSH when `git.sign_tags: true`)
7. **Create/update floating tag** (if `git.floating_tag: true`)
8. **Create or update GitHub release**: PATCH-semantic update preserves existing assets on re-runs
9. **Upload artifacts**: MIME-type-aware uploads to the GitHub release (aggregated from every package)
10. **Publish**: typed publishers run per package; each queries its registry first and skips if already published

Each stage checks external state (tag existence, release object, asset basenames, registry versions) and skips when already converged. Re-running a completed release is a full noop.

## Recovery from a broken release

Re-run `sr release` after any mid-flight failure; it picks up exactly where it left off. Tag created but release object missing? The next run creates the release object and skips tag creation. Assets uploaded but publish failed? The next run skips the upload and retries the publish.

After tagging, `sr release` checks whether the latest release still needs a release object, assets, or a publish. It completes those steps for the tagged version and exits `0` with that version's JSON. A complete release still exits `2`.

sr only resumes what it can observe on the released tree, which sets three limits:

- Check out the tagged commit or the parent of sr's release commit. GitHub's "Re-run failed jobs" checks out that parent. sr moves it to the tagged commit if the tracked files are clean or already match the release commit. Unrelated staged or tracked edits stop the run.
- A `custom` publisher needs a `check` command to be retried on its own; without one its state is unknown.
- Draft releases are skipped, since GitHub cannot look a draft up by tag.

sr keeps no state files or local checkpoints.
