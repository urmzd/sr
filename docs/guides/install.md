# Install sr

This guide covers every way to install `sr`. You need `git`. `sr release` also needs a GitHub token in `GH_TOKEN` or `GITHUB_TOKEN`, except with `--dry-run`.

## Script (macOS / Linux)

```sh
curl -fsSL https://raw.githubusercontent.com/urmzd/sr/main/install.sh | sh
```

The installer adds `~/.local/bin` to your `PATH` in your shell profile (`.zshrc`, `.bashrc`, or `config.fish`).

The script installs the latest version. Set these variables to change that:

| Variable | Effect |
|----------|--------|
| `SR_VERSION` | Version to install, for example `v9.0.9` |
| `SR_INSTALL_DIR` | Install directory. The default is `~/.local/bin` |
| `SR_SHA256` | Expected SHA256 checksum of the binary. Without it, the script skips the check |

## crates.io

```sh
cargo install sr-cli
```

## GitHub Action

```yaml
- uses: urmzd/sr@v9
  with:
    github-token: ${{ secrets.GITHUB_TOKEN }}
```

The GitHub Action sets the token from its `github-token` input. See [GitHub Action](../reference/github-action.md) for workflows, inputs and outputs.

## Release binary

Download a pre-built binary from the [releases page](https://github.com/urmzd/sr/releases/latest):

| Target | File |
|--------|------|
| Linux x86_64 (glibc) | `sr-x86_64-unknown-linux-gnu` |
| Linux aarch64 (glibc) | `sr-aarch64-unknown-linux-gnu` |
| Linux x86_64 (musl/static) | `sr-x86_64-unknown-linux-musl` |
| Linux aarch64 (musl/static) | `sr-aarch64-unknown-linux-musl` |
| macOS x86_64 | `sr-x86_64-apple-darwin` |
| macOS aarch64 | `sr-aarch64-apple-darwin` |
| Windows x86_64 | `sr-x86_64-pc-windows-msvc.exe` |

Prefer the statically linked musl variants on Linux: they run on any distribution (Alpine, Debian, RHEL, etc.).

```bash
mkdir -p ~/.local/bin
chmod +x sr-* && mv sr-* ~/.local/bin/sr
```

## Build from source

Run this from a checkout of the repository:

```bash
cargo install --path crates/cli
```

## Shell completions

```bash
sr completions bash >> ~/.bashrc
```

zsh, fish, powershell and elvish also work.

## Check the install

```sh
sr --version
```

Run `sr update` to get a newer version later.
