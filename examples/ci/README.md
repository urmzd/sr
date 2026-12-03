# CI workflow examples

Each file is a complete `.github/workflows/release.yml` for one shape.
Pair them with the matching `sr.yaml` from the parent `examples/` directory.

## Shapes

| Workflow | Pair with | What it shows |
|---|---|---|
| [`cargo-single.yml`](cargo-single.yml) | `cargo-single.yaml` | Single-job release. cargo publish builds + uploads internally. |
| [`cargo-multi-platform.yml`](cargo-multi-platform.yml) | `cargo-workspace.yaml` or `cargo-single.yaml` | Three-job shape: `prepare` → matrix `build` → `release`. Binaries embed the correct version via bumped Cargo.toml. |
| [`npm.yml`](npm.yml) | `npm-single.yaml` | Single-job npm publish. |
| [`pnpm-workspace.yml`](pnpm-workspace.yml) | `pnpm-workspace.yaml` | pnpm monorepo with optional `prepare → build → release` split. |
| [`uv-workspace.yml`](uv-workspace.yml) | `uv-workspace.yaml` | Python: `prepare` runs, then `uv build --all`, then `release`. |
| [`docker.yml`](docker.yml) | `docker.yaml` | Docker image release. |

## Registry auth: trusted publishing

The examples store no registry token. The job that runs `sr release` asks GitHub for an OIDC token, and the registry trades it for a short-lived upload token. That job needs two things:

```yaml
release:
  environment: release      # limit it to the default branch in the repo settings
  permissions:
    contents: write
    id-token: write
```

| Registry | What does the OIDC exchange | First publish of a new name |
|---|---|---|
| crates.io | `rust-lang/crates-io-auth-action`, passed to sr as `CARGO_REGISTRY_TOKEN` | Needs a token once. Add the trusted publisher after the crate exists. |
| PyPI | `uv publish` (sr calls it) | No token. Add a pending publisher on pypi.org first. |
| npm | `npm publish` 11.5.1 or later, or `pnpm publish` 11 | Needs a logged-in publish once. Then run `npm trust github`. |
| GHCR | `docker/login-action` with `GITHUB_TOKEN` and `packages: write` | Nothing to do. |

On each registry, bind the publisher to the same three values: the repo, the workflow file `release.yml`, and the environment `release`. A run from another branch, workflow or environment then gets no upload token.

Remove `NODE_AUTH_TOKEN`, `UV_PUBLISH_TOKEN` and any stored registry token from the job. npm and uv can use a stored token instead of OIDC.

## The three-verb model

Every workflow uses some combination of:

1. **`sr plan`** (or `mode: plan`) — preview. Outputs `version`, `tag`, `bump`. No side effects.
2. **`sr prepare`** (or `mode: prepare`) — writes bumped `version_files` + changelog. No commit, no tag, no push.
3. **`sr release`** (or `mode: release`, the default) — full reconcile: commit, tag, push, GH release, upload, publish.

For a single-job flow where you don't need artifacts, use `release` alone. For multi-platform or matrix-build flows, split into `prepare` → `build jobs` → `release` so each build sees the bumped manifest.

## State contract

`sr release` is idempotent. If `sr prepare` already bumped the manifests, `sr release`'s internal Bump stage is a noop. Re-running on a converged release (tag exists, assets uploaded, packages published) is also a noop. There's no hidden local state — actual state lives in the VCS + registries.
