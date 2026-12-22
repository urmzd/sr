# Contributing

## Prerequisites

- [Rust](https://www.rust-lang.org/tools/install) (stable)
- [just](https://github.com/casey/just) (task runner)
- `GH_TOKEN` or `GITHUB_TOKEN` environment variable (for release testing)
- Git

## Getting Started

```bash
git clone https://github.com/urmzd/sr.git
cd sr
rustup component add clippy rustfmt
just check   # Run all checks (format, lint, test)
```

## Development Workflow

| Task | Command |
|------|---------|
| Build workspace | `just build` |
| Run CLI | `cargo run -p sr-cli -- plan` |
| Run tests | `just test` |
| Run clippy | `just lint` |
| Format code | `just fmt` |
| All checks | `just check` |
| Install the CLI | `just install` |

## Commit Messages

This project uses [Conventional Commits](https://www.conventionalcommits.org/).

```
<type>(<scope>): <description>
```

**Scope syntax:** `type(scope): description`

**Breaking changes:** `type!: description` or `type(scope)!: description`

| Type | Bump |
|------|------|
| `feat` | minor |
| `fix` | patch |
| `perf` | patch |
| `refactor` | patch |
| Breaking (`!`) | major |

Other types (`chore`, `docs`, `ci`, `test`, `build`, `style`, `revert`) do not trigger a release under [the current `commit.types` configuration](sr.yaml).

## Pull Request Process

1. Fork the repo and create a branch from `main`.
2. Make your changes using conventional commits.
3. Run `just check` — all checks must pass.
4. Open a PR against `main`.

## Architecture

```
crates/
  core/        sr-core library for planning, versioning, Git, GitHub and publishing
  cli/         sr-cli package providing the sr binary
action.yml     GitHub Action composite wrapper (repo root)
```

### Core Traits

| Trait | Purpose |
|-------|---------|
| `GitRepository` | Tag discovery, commit listing, tag creation, push |
| `VcsProvider` | Remote release creation (GitHub) |
| `CommitParser` | Raw commit to conventional commit |
| `CommitClassifier` | Single source of truth for type → bump level / changelog section |
| `ChangelogFormatter` | Render changelog entries to text |
| `VersionFileHandler` | Detect, read, and bump version in a specific file format |
| `ReleaseStrategy` | Orchestrate plan + execute |

## Code Style

- `rustfmt` for formatting (`just fmt`)
- `clippy` with `-D warnings` (`just lint`)
- No `unsafe` code
- Prefer `Result` over panics
