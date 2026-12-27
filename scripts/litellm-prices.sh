#!/usr/bin/env bash
# Regenerate the bundled price table from LiteLLM at a pinned commit.
#
#   scripts/litellm-prices.sh            # newest commit touching the file
#   scripts/litellm-prices.sh <sha>      # a given commit
#
# Writes crates/agendar-core/src/pricing/litellm-prices.json. The trimming is
# the same Rust code the app's daily refresh runs (agendar_core::pricing::trim).
set -euo pipefail

repo="BerriAI/litellm"
file="model_prices_and_context_window.json"
root="$(cd "$(dirname "$0")/.." && pwd)"
out="$root/crates/agendar-core/src/pricing/litellm-prices.json"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

api="https://api.github.com/repos/$repo/commits"
if [[ $# -ge 1 ]]; then
  curl -fsS "$api/$1" -o "$work/commit.json"
else
  curl -fsS "$api?path=$file&per_page=1" -o "$work/commits.json"
  node -e 'const c=require(process.argv[1]);require("fs").writeFileSync(process.argv[2],JSON.stringify(c[0]))' \
    "$work/commits.json" "$work/commit.json"
fi
read -r sha date < <(node -e 'const c=require(process.argv[1]);console.log(c.sha, c.commit.committer.date)' "$work/commit.json")

curl -fsS "https://raw.githubusercontent.com/$repo/$sha/$file" -o "$work/full.json"
cargo run --quiet -p agendar-core --example litellm_prices -- "$work/full.json" "$sha" "$date" > "$work/table.json"
mv "$work/table.json" "$out"
echo "wrote $out ($(wc -c < "$out") bytes) from $repo@$sha ($date)"
