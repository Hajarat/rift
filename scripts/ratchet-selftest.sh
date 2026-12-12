#!/usr/bin/env bash
# Self-test of scripts/ratchet.sh: each case builds a throwaway crate in a git repo
# with this workspace's lints, commits a base, changes it, and checks what the ratchet
# says. CI runs it before the ratchet itself. Needs cargo clippy, git, jq and perl;
# the crates have no dependencies, so it runs offline.
set -euo pipefail
export LC_ALL=C

root=$(git rev-parse --show-toplevel)
ratchet=$root/scripts/ratchet.sh
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR=$scratch/target
lints=$(awk '/^\[/{ p = /^\[workspace\.lints\./ } p' "$root/Cargo.toml")
failures=0

# new_repo NAME LIB_RS: a repo whose first commit, origin/main, holds LIB_RS and a
# baseline written from it.
new_repo() {
  repo=$scratch/$1
  mkdir -p "$repo/src"
  printf '[package]\nname = "%s"\nversion = "0.1.0"\nedition = "2024"\n\n[workspace]\n\n[lints]\nworkspace = true\n\n%s\n' \
    "$1" "$lints" > "$repo/Cargo.toml"
  printf '%s\n' "$2" > "$repo/src/lib.rs"
  git -C "$repo" init -q -b main
  git -C "$repo" config user.email selftest@example.invalid
  git -C "$repo" config user.name selftest
  (cd "$repo" && cargo generate-lockfile --offline -q && "$ratchet" --write > /dev/null)
  git -C "$repo" add -A
  git -C "$repo" commit -q -m base
  git -C "$repo" update-ref refs/remotes/origin/main HEAD
}

# expect NAME WANT_EXIT PATTERN [BASE_REF]: run the ratchet in the current repo and
# check its exit status and that its output matches PATTERN.
expect() {
  local name=$1 want=$2 pattern=$3 base=${4-origin/main} out status=0
  out=$(cd "$repo" && RATCHET_BASE_REF=$base "$ratchet" 2>&1) || status=$?
  if [ "$status" -ne "$want" ] || ! grep -qE -- "$pattern" <<< "$out"; then
    echo "FAIL $name: exit $status (wanted $want), output did not match /$pattern/:"
    sed 's/^/    /' <<< "$out"
    failures=$((failures + 1))
  else
    echo "ok   $name"
  fi
}

new_repo chained 'pub fn f(x: Option<Option<i32>>) -> i32 { let _ = x.unwrap(); 0 }'
printf '%s\n' 'pub fn f(x: Option<Option<i32>>) -> i32 { x.unwrap().unwrap() }' > "$repo/src/lib.rs"
expect "a chained unwrap counts twice" 1 'unwrap_used rose to 2 \(baseline 1\)'

new_repo allowed 'pub fn f(x: Option<i32>) -> i32 { x.unwrap_or(0) }'
cat > "$repo/src/lib.rs" <<'EOF'
#[allow(clippy::unwrap_used, reason = "bypass")]
pub fn a(x: Option<i32>) -> i32 { x.unwrap() }
#[allow(clippy::todo, reason = "bypass")]
pub fn b() -> i32 { todo!() }
mod m {
    #![allow(unsafe_code, reason = "bypass")]
}
EOF
expect "every #[allow] and #![allow] counts" 1 'allow_attributes rose to 3 \(baseline 0\)'

new_repo expects 'pub fn clean() -> i32 { 0 }'
cat > "$repo/src/lib.rs" <<'EOF'
#[ expect(clippy::unwrap_used, reason = "spaces")]
pub fn a(x: Option<i32>) -> i32 { x.unwrap() }
#[cfg_attr(all(), expect(clippy::unwrap_used, reason = "cfg_attr"))]
pub fn b(x: Option<i32>) -> i32 { x.unwrap() }
EOF
cat > "$repo/build.rs" <<'EOF'
#[expect(clippy::unwrap_used, reason = "build scripts are linted too")]
fn main() { let _ = std::env::var("CARGO_PKG_NAME").unwrap(); }
EOF
expect "#[expect] with spaces, in cfg_attr and in build.rs counts" 1 \
  'expect_attributes rose to 3 \(baseline 0\)'
rm "$repo/build.rs"
printf '%s\n' '// A comment naming #[expect(clippy::unwrap_used)] or /* #[allow(x)] */ is no attribute.' \
  'pub fn clean() -> i32 { 0 }' > "$repo/src/lib.rs"
expect "attributes in comments do not count" 0 'none above the baseline'

new_repo report 'pub fn clean() -> i32 { 0 }'
cat > "$repo/src/lib.rs" <<'EOF'
#[expect(clippy::unwrap_used, reason = "counted")]
pub fn a(x: Option<i32>) -> i32 { x.unwrap() }
pub fn b() -> i32 {
    let x = 1;
    let ptr = &raw const x;
    // SAFETY: a valid local.
    unsafe { *ptr }
}
EOF
expect "every risen lint is reported" 1 'unsafe_code rose to 1'
expect "the expected baseline is printed" 1 'The counts at this commit'

new_repo baseref 'pub fn f(x: Option<i32>) -> i32 { x.unwrap_or(0) }'
printf '%s\n' 'pub fn f(x: Option<i32>) -> i32 { x.unwrap() }' > "$repo/src/lib.rs"
(cd "$repo" && "$ratchet" --write > /dev/null)
git -C "$repo" commit -qam "raise the baseline"
expect "a raised baseline in the change is refused" 1 'unwrap_used rose to 1 \(baseline 0\)'
expect "a base ref that does not resolve fails" 1 'does not name a commit' origin/missing
expect "the pushed commit as its own base fails" 1 'is this commit' HEAD
expect "a new branch (all-zero base) checks its own copy" 0 'none above the baseline' \
  0000000000000000000000000000000000000000

new_repo levels 'pub fn f(x: Option<i32>) -> i32 { x.unwrap_or(0) }'
sed -i.bak 's/^unwrap_used = "warn"/unwrap_used = "allow"/' "$repo/Cargo.toml"
expect "a lint level may not fall" 1 'lowers unwrap_used'
mv "$repo/Cargo.toml.bak" "$repo/Cargo.toml"
printf 'allow-unwrap-in-consts = true\n' > "$repo/clippy.toml"
expect "clippy.toml may not change" 1 'clippy.toml differs'

# The commit that sets the gates up, on a base with no baseline, may set them.
new_repo bootstrap 'pub fn f(x: Option<i32>) -> i32 { x.unwrap_or(0) }'
git -C "$repo" rm -q lint-baseline.toml
git -C "$repo" commit -qm "before the gates"
git -C "$repo" update-ref refs/remotes/origin/main HEAD
(cd "$repo" && "$ratchet" --write > /dev/null)
printf 'allow-unwrap-in-consts = true\n' > "$repo/clippy.toml"
expect "a base with no baseline lets the gates be set up" 0 'has no lint-baseline.toml yet'

if [ "$failures" -ne 0 ]; then
  echo "ratchet self-test: $failures case(s) failed"
  exit 1
fi
echo "ratchet self-test: all cases passed"
