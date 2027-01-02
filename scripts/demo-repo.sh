#!/usr/bin/env bash
# Make a small Rust project with one release and three new commits, for the
# README demo. Prints its path. Nothing is pushed: the remote is an example.
set -euo pipefail

dir="$(mktemp -d)/tagnotes"
mkdir -p "$dir/src"
cd "$dir"

export GIT_AUTHOR_NAME="Demo" GIT_AUTHOR_EMAIL="demo@example.com"
export GIT_COMMITTER_NAME="Demo" GIT_COMMITTER_EMAIL="demo@example.com"
day=0
commit() {
  day=$((day + 1))
  export GIT_AUTHOR_DATE="2026-01-0${day}T09:00:00Z" GIT_COMMITTER_DATE="2026-01-0${day}T09:00:00Z"
  echo "// $1" >> src/main.rs
  git add -A
  git -c commit.gpgsign=false commit -qm "$1"
}

git init -q -b main
git remote add origin https://github.com/example/tagnotes.git
git config core.pager cat
git config log.decorate no
printf '[package]\nname = "tagnotes"\nversion = "1.2.0"\nedition = "2024"\n' > Cargo.toml
echo 'fn main() {}' > src/main.rs
printf 'packages:\n  - path: .\n    version_files: [Cargo.toml]\n' > sr.yaml
commit "feat: first release"
git -c tag.gpgsign=false tag -a v1.2.0 -m v1.2.0
commit "fix: keep filters after a reload"
commit "docs: explain saved searches"
commit "feat: search notes by tag"

echo "$dir"
