# Documentation

`sr` turns conventional commits into releases. To cut a first release, start with the [Quick Start](../README.md#quick-start).

| Guide | Use it to |
|-------|-----------|
| [Install sr](guides/install.md) | Install with the script, cargo, a release binary or the GitHub Action |
| [Release to a protected branch](guides/branch-protection.md) | Sign release commits and pass a ruleset with a GitHub App |
| [Migration guide](../crates/cli/docs/migration.md) | Move between major versions |

| Reference | What it covers |
|-----------|----------------|
| [Configuration](reference/configuration.md) | Every `sr.yaml` field, publishers, version files and environment variables |
| [Commands](reference/cli.md) | Flags, JSON output, exit codes, release order and recovery |
| [GitHub Action](reference/github-action.md) | Workflows, inputs and outputs |
| [FAQ](reference/faq.md) | Common questions and edge cases |

Complete configs and workflows are in [`examples/`](../examples/README.md).
