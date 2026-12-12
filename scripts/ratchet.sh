#!/usr/bin/env bash
# The lint ratchet: the counted lints may never rise.
#
#   scripts/ratchet.sh            check the counts against lint-baseline.toml
#   scripts/ratchet.sh --write    rewrite lint-baseline.toml with the current counts
#
# It counts each clippy and rustc warning once per source span, keyed by lint, plus
# every #[allow(...)] and #[expect(...)] attribute in the Rust sources (a new one
# silences a lint, so it raises a count instead). RATCHET_BASE_REF names the commit
# to compare with (CI's workflow chooses it). No count may rise above that commit's
# baseline, so raising the numbers in the
# change's own copy does not help, and the lint levels in Cargo.toml and the options
# in clippy.toml may not be weakened. The change's copy must also match the counts
# exactly, so a fall is recorded in the same change.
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

# One line per warning: lint, then its span. Duplicates come from targets that compile
# the same file twice (the library and its test harness). The whole span is the key:
# x.unwrap().unwrap() gives two warnings that start at the same place.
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
  | [.code.code, $s.file_name, $s.line_start, $s.column_start, $s.line_end, $s.column_end]
  | @tsv' \
  "$work/clippy.json" | sort -u > "$work/warnings.tsv"

# Lint attributes in every Rust source git knows of or would add, build scripts too.
# Comments are dropped first; the pattern takes #[allow(, #![allow(, spaces inside
# the brackets and cfg_attr(..., allow(...)), and the same for expect.
attributes() {
  git ls-files -z --cached --others --exclude-standard -- '*.rs' \
    | xargs -0 -r perl -0777 -e '
        my $kind = shift;
        my $n = 0;
        for my $file (@ARGV) {
          open(my $fh, "<", $file) or next;
          local $/;
          my $text = <$fh>;
          $text =~ s{/\*.*?\*/}{}gs;
          $text =~ s{//[^\n]*}{}g;
          $n += () = $text =~ /#!?\[\s*(?:cfg_attr\s*\((?:[^()]|\([^()]*\))*?,\s*)?$kind\s*\(/g;
        }
        print "$n\n";' "$1"
}

{
  cut -f1 "$work/warnings.tsv" | sort | uniq -c | awk '{ print $2 "\t" $1 }'
  for kind in allow expect; do
    count=$(attributes "$kind" | awk '{ n += $1 } END { print n + 0 }')
    if [ "$count" -gt 0 ]; then printf '%s_attributes\t%s\n' "$kind" "$count"; fi
  done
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

failed=0
base="${RATCHET_BASE_REF:-}"
# GitHub gives an all-zero commit before a push that creates a branch: no base.
if [[ "$base" =~ ^0+$ ]]; then base=""; fi
if [ -n "$base" ]; then
  # A base that does not resolve fails closed: falling back to this tree's own
  # baseline would let a raised baseline through.
  base_commit=$(git rev-parse --verify --quiet "$base^{commit}") || {
    echo "::error::RATCHET_BASE_REF=$base does not name a commit here (not fetched?)"
    exit 1
  }
  # On a push to main, origin/main is the pushed commit itself; comparing a clean tree
  # with its own commit would let anything through.
  if [ "$base_commit" = "$(git rev-parse HEAD)" ] && [ -z "$(git status --porcelain)" ]; then
    echo "::error::RATCHET_BASE_REF=$base is this commit, so it cannot gate it"
    exit 1
  fi
  if git cat-file -e "$base_commit:$baseline" 2>/dev/null; then
    git show "$base_commit:$baseline" > "$work/base.toml"
    parse "$work/base.toml" > "$work/allowed.tsv"
    echo "comparing with the baseline on $base"

    # Once the base has a baseline, the lint levels in Cargo.toml may not fall and
    # clippy.toml may not change; the commit that sets the gates up may set them.
    levels() {
      awk '
        /^\[/ { section = ($0 ~ /^\[(workspace\.)?lints\./) ? $0 : ""; next }
        section != "" && /=/ {
          name = $1; gsub(/"/, "", name)
          level = $0
          if (level ~ /level[[:space:]]*=/) sub(/.*level[[:space:]]*=[[:space:]]*"/, "", level)
          else sub(/^[^=]*=[[:space:]]*"/, "", level)
          sub(/".*/, "", level)
          print section "\t" name "\t" level
        }' | sort
    }
    rank() { case "$1" in forbid) echo 3 ;; deny) echo 2 ;; warn) echo 1 ;; *) echo 0 ;; esac; }
    if git cat-file -e "$base_commit:Cargo.toml" 2>/dev/null; then
      git show "$base_commit:Cargo.toml" | levels > "$work/base-levels.tsv"
      levels < Cargo.toml > "$work/levels.tsv"
      while IFS=$'\t' read -r section name level; do
        now=$(awk -F'\t' -v s="$section" -v n="$name" '$1 == s && $2 == n { print $3 }' "$work/levels.tsv")
        if [ "$(rank "$now")" -lt "$(rank "$level")" ]; then
          echo "::error::Cargo.toml lowers $name in $section from $level to ${now:-nothing}"
          failed=1
        fi
      done < "$work/base-levels.tsv"
    fi
    if ! diff -q <(git show "$base_commit:clippy.toml" 2>/dev/null || true) \
        <(cat clippy.toml 2>/dev/null || true) > /dev/null; then
      echo "::error::clippy.toml differs from $base; its options can switch lints off"
      failed=1
    fi
  else
    echo "$base has no $baseline yet; comparing with this tree's copy"
  fi
fi

# lint, actual, allowed (from the base branch), recorded (in this tree)
join -t $'\t' -a1 -a2 -e 0 -o 0,1.2,2.2 "$work/actual.tsv" "$work/allowed.tsv" \
  | join -t $'\t' -a1 -a2 -e 0 -o 0,1.2,1.3,2.2 - "$work/own.tsv" > "$work/table.tsv"

while IFS=$'\t' read -r lint actual allowed recorded; do
  if [ "$actual" -gt "$allowed" ]; then
    echo "::error::$lint rose to $actual (baseline $allowed)"
    { grep -F "$lint"$'\t' "$work/warnings.tsv" || true; } | cut -f2- | head -20 | sed 's/^/  /'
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
