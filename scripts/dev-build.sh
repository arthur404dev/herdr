#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

commit="$(git rev-parse HEAD)"
short_commit="$(git rev-parse --short=12 HEAD)"
if [[ -z "$(git status --porcelain --untracked-files=all)" ]]; then
    build_id="$short_commit"
else
    source_hash="$({
        git diff --binary --no-ext-diff HEAD
        while IFS= read -r path; do
            printf 'untracked:%s\n' "$path"
            git hash-object "$path"
        done < <(git ls-files --others --exclude-standard)
    } | git hash-object --stdin)"
    build_id="$short_commit-${source_hash:0:12}"
fi

channel="dev"
output_dir="$repo_root/.local/dev-builds/$build_id"

AXIS_BUILD_CHANNEL="$channel" \
AXIS_BUILD_ID="$build_id" \
AXIS_BUILD_COMMIT="$commit" \
cargo build --release --locked --bin axis

mkdir -p "$output_dir"
tmp="$output_dir/axis-dev.tmp.$$"
cp "$repo_root/target/release/axis" "$tmp"
chmod 0755 "$tmp"
mv -f "$tmp" "$output_dir/axis-dev"

if command -v sha256sum >/dev/null 2>&1; then
    sha256="$(sha256sum "$output_dir/axis-dev" | cut -d' ' -f1)"
else
    sha256="$(shasum -a 256 "$output_dir/axis-dev" | cut -d' ' -f1)"
fi

printf 'AXIS_DEV_BUILD_ID=%s\n' "$build_id"
printf 'AXIS_DEV_BUILD_VERSION=%s\n' "$("$output_dir/axis-dev" --version)"
printf 'AXIS_DEV_BUILD_PATH=%s\n' "$output_dir/axis-dev"
printf 'AXIS_DEV_BUILD_SHA256=%s\n' "$sha256"
