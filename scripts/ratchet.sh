#!/usr/bin/env bash
# The lint ratchet (foundation spec, appendix C): the crash-bar lints may never rise.
#
#   scripts/ratchet.sh            check the counts against lint-baseline.toml
#   scripts/ratchet.sh --write    rewrite lint-baseline.toml with the current counts
#
# Clippy runs with each counted lint at --force-warn, which no #[allow], #[expect],
# cfg_attr, [lints] table, lint group or priority can lower, so every occurrence is
# counted where it is, once per source span and macro call site; one beneath an
# #[expect] counts too. unsafe_code is counted outside each member crate's src/sys.rs
# and src/sys/, where the crate allows it, judged on the real path of the outermost
# macro call site. Test and bench targets are not counted: they do not ship. One
# macro call that expands several identical warnings counts once (rustc reports it
# once). What could still lower the counts is refused or cleared: RUSTFLAGS and
# wrappers (cleared here), clippy.toml or .cargo/config anywhere but the root, a change
# to either root file once the base has a baseline, and a local crate outside the
# workspace, which clippy would not lint.
#
# RATCHET_BASE_REF names the commit to compare with (CI's workflow chooses it). No
# count may rise above that commit's baseline, so raising the numbers in the change's
# own copy does not help, and the change's copy must match the counts exactly, so a
# fall is recorded in the same change. Counts depend on the clippy version, so the
# baseline records the version that wrote it and the lint job pins that toolchain; a
# change that bumps it may change nothing but the toolchain and the baseline.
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

counted=(
  clippy::unwrap_used clippy::expect_used clippy::panic clippy::todo clippy::unimplemented
  clippy::unreachable clippy::undocumented_unsafe_blocks clippy::multiple_unsafe_ops_per_block
  clippy::allow_attributes_without_reason unsafe_code unsafe_op_in_unsafe_fn
)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failed=0
fail() { echo "::error::$*"; failed=1; }

# Configuration that could lower a lint: only the root copies may exist.
git ls-files -z --cached --others --exclude-standard > "$work/files"
while IFS= read -r -d '' file; do
  case "$file" in
    */clippy.toml | .clippy.toml | */.clippy.toml)
      fail "$file: only the root clippy.toml may configure clippy" ;;
    */.cargo/config | */.cargo/config.toml)
      fail "$file: only the root .cargo/config.toml may configure cargo" ;;
  esac
done < "$work/files"
for config in .cargo/config .cargo/config.toml; do
  if [ -f "$config" ] && grep -qiE 'rustflags|wrapper|clippy|lints' "$config"; then
    fail "$config sets rustflags, a wrapper or a clippy option, which can switch lints off"
  fi
done

base="${RATCHET_BASE_REF:-}"
# GitHub gives an all-zero commit before a push that creates a branch: no base.
if [[ "$base" =~ ^0+$ ]]; then base=""; fi
base_commit=""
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
    # Once the base has a baseline, the root configuration may not change; the commit
    # that sets the gates up may set it.
    for config in clippy.toml .cargo/config .cargo/config.toml; do
      if ! diff -q <(git show "$base_commit:$config" 2>/dev/null || true) \
          <(cat "$config" 2>/dev/null || true) > /dev/null; then
        fail "$config differs from $base; its options can switch lints off"
      fi
    done
  fi
fi
# Configuration that could switch lints off would also change what clippy reports.
[ "$failed" -eq 0 ] || exit 1

# Clippy's JSON messages, one per warning of each target. A library and its unit-test
# harness compile the same files, so the same warning comes twice; it is counted once
# below.
version=$(cargo clippy --version)
force=()
for lint in "${counted[@]}"; do force+=(--force-warn "$lint"); done
status=0
env -u RUSTFLAGS -u RUSTC_WRAPPER -u CARGO_BUILD_RUSTFLAGS -u CARGO_BUILD_RUSTC_WRAPPER \
  CARGO_ENCODED_RUSTFLAGS= CLIPPY_CONF_DIR="$PWD" \
  cargo clippy --workspace --all-targets --locked --message-format=json --quiet \
  -- "${force[@]}" > "$work/clippy.json" || status=$?
if [ "$status" -ne 0 ]; then
  jq -r 'select(.reason == "compiler-message") | .message
    | select(.level == "error") | .rendered' "$work/clippy.json" >&2 || true
  echo "cargo clippy failed (exit $status)" >&2
  exit 1
fi
printf '%s\n' "${counted[@]}" | jq -R . | jq -s . > "$work/counted.json"
# rustc reports unsafe_op_in_unsafe_fn under its error code, E0133. Integration-test
# and bench targets do not ship, so they are not counted; a file one includes by
# #[path] is counted where the library compiles it. Each line:
# lint, the span, the macro call sites it was expanded from (innermost first), each
# position as file<RS>line<RS>column with <US> between call sites.
jq -r --slurpfile counted "$work/counted.json" '
  def at: "\(.file_name)\u001e\(.line_start)\u001e\(.column_start)";
  def calls: if .expansion == null then [] else [.expansion.span | at] + (.expansion.span | calls) end;
  select(.reason == "compiler-message")
  | select(.target.kind | any(. == "test" or . == "bench") | not)
  | .message
  | select(.level == "warning" and .code != null)
  | (if .code.code == "E0133" then "unsafe_op_in_unsafe_fn" else .code.code end) as $lint
  | select($counted[0] | any(.[]; . == $lint))
  | (.spans[] | select(.is_primary)) as $s
  | [$lint, $s.file_name, $s.line_start, $s.column_start, $s.line_end, $s.column_end,
     ($s | calls | join("\u001f"))]
  | @tsv' "$work/clippy.json" > "$work/raw.tsv"
# Paths are made canonical (symlinks and .. resolved, relative to the root) before the
# sys exemption and the dedup. unsafe_code is exempt only where its outermost call
# site, or its own span outside any macro, is in a member crate's src/sys.rs or
# src/sys/; a macro from src/sys/ expanded elsewhere counts there.
perl -MCwd=realpath -e '
  use strict; use warnings;
  my $root = realpath(".");
  my %cache;
  sub canon {
    my ($path) = @_;
    return $cache{$path} //= do {
      my $real = realpath($path) // $path;
      $real =~ s{^\Q$root\E/}{};
      $real;
    };
  }
  while (my $line = <STDIN>) {
    chomp $line;
    my ($lint, $file, $l1, $c1, $l2, $c2, $calls) = split /\t/, $line, -1;
    my @calls = map { my ($f, $l, $c) = split /\x1e/; canon($f) . ":$l:$c" }
      grep { length } split /\x1f/, ($calls // "");
    $file = canon($file);
    my $outer = @calls ? (split /:/, $calls[-1])[0] : $file;
    next if $lint eq "unsafe_code" && $outer =~ m{^(crates/[^/]+/)?src/sys(\.rs|/)};
    print join("\t", $lint, $file, $l1, $c1, $l2, $c2, join(" ", @calls)), "\n";
  }' < "$work/raw.tsv" | sort -u > "$work/warnings.tsv"

for lint in "${counted[@]}"; do
  printf '%s\t%s\n' "$lint" "$(awk -F'\t' -v l="$lint" '$1 == l' "$work/warnings.tsv" | wc -l | tr -d ' ')"
done | sort > "$work/actual.tsv"

# A local crate that is not a workspace member is never linted.
cargo metadata --format-version 1 --locked --quiet > "$work/metadata.json"
jq -r '.workspace_members as $members | .packages[]
  | select(.source == null and (.id as $id | $members | index($id) | not))
  | .manifest_path' "$work/metadata.json" | while IFS= read -r manifest; do
  echo "::error::$manifest is a local crate outside the workspace, so clippy does not lint it"
  echo outside >> "$work/outside"
done
[ -s "$work/outside" ] && failed=1

render() {
  echo "# Lint ratchet counts, written by scripts/ratchet.sh --write. Counts may only fall."
  echo "# clippy: $version"
  echo "[counts]"
  awk -F'\t' '{ printf "\"%s\" = %s\n", $1, $2 }' "$1"
}

if [ "$mode" = write ]; then
  [ "$failed" -eq 0 ] || exit 1
  render "$work/actual.tsv" > "$baseline"
  echo "wrote $baseline"
  exit 0
fi

# Reads a baseline file into "lint<TAB>count" lines, and its clippy version.
parse() { sed -nE 's/^"([^"]+)"[[:space:]]*=[[:space:]]*([0-9]+).*/\1\t\2/p' "$1" | sort; }
recorded_version() { sed -n 's/^# clippy: //p' "$1"; }

[ -f "$baseline" ] || { echo "$baseline is missing; run $0 --write" >&2; exit 1; }
parse "$baseline" > "$work/own.tsv"
cp "$work/own.tsv" "$work/allowed.tsv"
own_version=$(recorded_version "$baseline")
if [ "$own_version" != "$version" ]; then
  fail "$baseline was written by ${own_version:-an unrecorded clippy}, this is $version; the lint job must run the toolchain the baseline records"
fi

if [ -s "$work/base.toml" ]; then
  base_version=$(recorded_version "$work/base.toml")
  if [ "$base_version" = "$version" ]; then
    parse "$work/base.toml" > "$work/allowed.tsv"
    echo "comparing with the baseline on $base"
  else
    # A toolchain bump changes what clippy finds, so its counts start afresh, from a
    # change that touches nothing else.
    merge_base=$(git merge-base "$base_commit" HEAD)
    others=$({ git diff --name-only "$merge_base"; git ls-files --others --exclude-standard; } \
      | grep -vxE "$baseline|\.github/workflows/[^/]+\.ya?ml|rust-toolchain(\.toml)?" || true)
    if [ -n "$others" ]; then
      fail "this change moves clippy from ${base_version:-an unrecorded version} to $version and also changes $(echo $others); bump the toolchain in a change of its own"
    else
      echo "notice: clippy moves from ${base_version:-an unrecorded version} to $version; the counts are this change's own"
    fi
  fi
elif [ -n "$base" ]; then
  echo "$base has no $baseline yet; comparing with this tree's copy"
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
echo "ratchet: ${#counted[@]} lints counted, none above the baseline"
