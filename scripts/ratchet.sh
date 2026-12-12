#!/usr/bin/env bash
# The lint ratchet (foundation spec, appendix C): the counted lints may never rise.
#
#   scripts/ratchet.sh            check the counts against lint-baseline.toml
#   scripts/ratchet.sh --write    rewrite lint-baseline.toml with the current counts
#
# It counts each clippy and rustc warning once per source location, keyed by lint,
# plus the #[expect(...)] attributes in the workspace. CI sets RATCHET_BASE_REF to
# the branch it merges into (origin/main): no count may rise above that branch's
# baseline, so raising the numbers in a PR's own copy does not help. The PR's copy
# must also match the counts exactly, so a fall is recorded in the same change.
set -euo pipefail
export LC_ALL=C

cd "$(git rev-parse --show-toplevel)"
baseline=lint-baseline.toml
mode=check
case "${1:-}" in
  --write) mode=write ;;
  "") ;;
  *) echo "usage: $0 [--write]" >&2; exit 2 ;;
esac

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# One line per warning: lint, then its location. Duplicates come from targets that
# compile the same file twice (the library and its test harness).
status=0
cargo clippy --workspace --all-targets --locked --message-format=json --quiet \
  > "$work/clippy.json" || status=$?
if [ "$status" -ne 0 ]; then
  jq -r 'select(.reason == "compiler-message") | .message
    | select(.level == "error") | .rendered' "$work/clippy.json" >&2 || true
  echo "cargo clippy failed (exit $status)" >&2
  exit 1
fi
jq -r 'select(.reason == "compiler-message") | .message
  | select(.level == "warning" and .code != null)
  | (.spans[] | select(.is_primary)) as $s
  | [.code.code, $s.file_name, $s.line_start, $s.column_start] | @tsv' \
  "$work/clippy.json" | sort -u > "$work/warnings.tsv"

{
  cut -f1 "$work/warnings.tsv" | sort | uniq -c | awk '{ print $2 "\t" $1 }'
  expects=$({ grep -rEo '#!?\[expect\(' --include='*.rs' src crates tests fuzz 2>/dev/null || true; } | wc -l | tr -d ' ')
  if [ "$expects" -gt 0 ]; then printf 'expect_attributes\t%s\n' "$expects"; fi
} | sort > "$work/actual.tsv"

render() {
  echo "# Lint ratchet counts, written by scripts/ratchet.sh --write. Counts may only fall."
  echo "# A lint missing here may not occur at all."
  echo "[counts]"
  awk -F'\t' '{ printf "\"%s\" = %s\n", $1, $2 }' "$1"
}

if [ "$mode" = write ]; then
  render "$work/actual.tsv" > "$baseline"
  echo "wrote $baseline"
  exit 0
fi

# Reads a baseline file into "lint<TAB>count" lines.
parse() { sed -nE 's/^"([^"]+)"[[:space:]]*=[[:space:]]*([0-9]+).*/\1\t\2/p' "$1" | sort; }

[ -f "$baseline" ] || { echo "$baseline is missing; run $0 --write" >&2; exit 1; }
parse "$baseline" > "$work/own.tsv"
cp "$work/own.tsv" "$work/allowed.tsv"
if [ -n "${RATCHET_BASE_REF:-}" ] && git cat-file -e "$RATCHET_BASE_REF:$baseline" 2>/dev/null; then
  git show "$RATCHET_BASE_REF:$baseline" > "$work/base.toml"
  parse "$work/base.toml" > "$work/allowed.tsv"
  echo "comparing with the baseline on $RATCHET_BASE_REF"
fi

# lint, actual, allowed (from the base branch), recorded (in this tree)
join -t $'\t' -a1 -a2 -e 0 -o 0,1.2,2.2 "$work/actual.tsv" "$work/allowed.tsv" \
  | join -t $'\t' -a1 -a2 -e 0 -o 0,1.2,1.3,2.2 - "$work/own.tsv" > "$work/table.tsv"

failed=0
while IFS=$'\t' read -r lint actual allowed recorded; do
  if [ "$actual" -gt "$allowed" ]; then
    echo "::error::$lint rose to $actual (baseline $allowed)"
    grep -F "$lint"$'\t' "$work/warnings.tsv" | cut -f2- | head -20 | sed 's/^/  /'
    failed=1
  elif [ "$actual" -ne "$recorded" ]; then
    echo "::error::$baseline is stale: $lint is $actual, recorded $recorded. Run $0 --write."
    failed=1
  fi
done < "$work/table.tsv"

if [ "$failed" -ne 0 ]; then
  echo
  echo "The counts at this commit, as $baseline would hold them:"
  render "$work/actual.tsv"
  exit 1
fi
echo "ratchet: $(wc -l < "$work/actual.tsv" | tr -d ' ') counts, none above the baseline"
