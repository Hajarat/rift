#!/usr/bin/env bash
# Self-test of scripts/ratchet.sh: each case builds a throwaway crate in a git repo
# with this workspace's lints, commits a base, changes it, and checks what the ratchet
# says. CI runs it before the ratchet itself. Needs cargo clippy, git and jq; the
# crates have no dependencies, so it runs offline.
set -euo pipefail
export LC_ALL=C

root=$(git rev-parse --show-toplevel)
ratchet=$root/scripts/ratchet.sh
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR=$scratch/target
lints=$(awk '/^\[/{ p = /^\[workspace\.lints\./ } p' "$root/Cargo.toml")
failures=0

# new_repo NAME LIB_RS: a repo whose first commit, origin/main, holds LIB_RS, the
# root clippy.toml and a baseline written from them.
new_repo() {
  repo=$scratch/$1
  mkdir -p "$repo/src"
  printf '[package]\nname = "%s"\nversion = "0.1.0"\nedition = "2024"\n\n[workspace]\n\n[lints]\nworkspace = true\n\n%s\n' \
    "$1" "$lints" > "$repo/Cargo.toml"
  printf '%s\n' "$2" > "$repo/src/lib.rs"
  cp "$root/clippy.toml" "$repo/clippy.toml"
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

new_repo silenced 'pub fn clean() -> i32 { 0 }'
cat > "$repo/src/lib.rs" <<'EOF'
#![allow(clippy::unwrap_used, reason = "an inner allow")]
pub fn a(x: Option<i32>) -> i32 { x.unwrap() }
#[expect(clippy::unwrap_used, reason = "an expect")]
pub fn b(x: Option<i32>) -> i32 { x.unwrap() }
#[cfg_attr(all(), cfg_attr(all(), allow(clippy::unwrap_used, reason = "nested cfg_attr")))]
pub fn c(x: Option<i32>) -> i32 { x.unwrap() }
#[allow(dead_code, clippy::unwrap_used, reason = "appended to an existing allow")]
pub fn d(x: Option<i32>) -> i32 { x.unwrap() }
#[path = "../elsewhere/e.rs"]
mod e;
EOF
mkdir -p "$repo/elsewhere"
printf '%s\n' '#[allow(clippy::unwrap_used, reason = "included by path")]' \
  'pub fn e(x: Option<i32>) -> i32 { x.unwrap() }' > "$repo/elsewhere/e.rs"
cat > "$repo/build.rs" <<'EOF'
#[expect(clippy::unwrap_used, reason = "build scripts are linted too")]
fn main() { let _ = std::env::var("CARGO_PKG_NAME").unwrap(); }
EOF
expect "no allow, expect, cfg_attr or #[path] hides an unwrap" 1 \
  'unwrap_used rose to 6 \(baseline 0\)'

new_repo manifest 'pub fn clean() -> i32 { 0 }'
printf '%s\n' 'pub fn a(x: Option<i32>) -> i32 { if x.is_none() { todo!() } x.unwrap() }' \
  > "$repo/src/lib.rs"
sed -i.bak -e 's/^workspace = true$/unwrap_used = "allow"/' -e 's/^\[lints\]$/[lints.clippy]/' \
  -e 's/^todo = "deny"/todo = "allow" # level = "deny"/' "$repo/Cargo.toml"
printf '%s\n' '[workspace.lints.clippy.restriction]' 'level = "allow"' 'priority = 1' >> "$repo/Cargo.toml"
expect "a [lints] table or a priority group does not lower a lint" 1 'unwrap_used rose to 1'
expect "a level hidden behind a comment does not lower a lint" 1 'clippy::todo rose to 1'
mv "$repo/Cargo.toml.bak" "$repo/Cargo.toml"

new_repo flags 'pub fn clean() -> i32 { 0 }'
printf '%s\n' 'pub fn a(x: Option<i32>) -> i32 { x.unwrap() }' > "$repo/src/lib.rs"
RUSTFLAGS="--cap-lints allow" expect "RUSTFLAGS cannot cap the lints" 1 'unwrap_used rose to 1'

new_repo macros 'macro_rules! deref { ($x:expr) => { unsafe { let p = &raw const $x; *p } }; }
pub fn f(x: i32) -> i32 { deref!(x) }'
cat >> "$repo/src/lib.rs" <<'EOF'
pub fn g(x: i32) -> i32 { deref!(x) }
pub fn h(x: i32) -> i32 { deref!(x) }
EOF
expect "each macro call site counts" 1 'unsafe_code rose to 3 \(baseline 1\)'

new_repo names 'pub fn clean() -> i32 { 0 }'
cat > "$repo/src/lib.rs" <<'EOF'
#[allow(dead_code)]
fn unused() {}
pub fn a(x: Option<i32>) -> i32 { x.unwrap() }
pub fn b(x: Option<i32>) -> i32 { x.expect("b") }
pub fn c() { panic!("c") }
pub fn d() { todo!() }
pub fn e() { unimplemented!() }
pub fn f() { unreachable!() }
pub fn g(x: i32) -> i32 { let p = &raw const x; unsafe { *p } }
pub fn h(x: i32) -> i32 {
    let p = &raw const x;
    // SAFETY: valid locals.
    unsafe { *p + *p }
}
#[allow(unsafe_op_in_unsafe_fn, reason = "the lint rustc reports as E0133")]
pub unsafe fn i(p: *const i32) -> i32 { *p }
EOF
for lint in clippy::unwrap_used clippy::expect_used clippy::panic clippy::todo \
  clippy::unimplemented clippy::unreachable clippy::undocumented_unsafe_blocks \
  clippy::multiple_unsafe_ops_per_block clippy::allow_attributes_without_reason unsafe_code \
  unsafe_op_in_unsafe_fn; do
  expect "$lint is counted under its own name" 1 "::error::$lint rose to"
done

new_repo tests 'pub fn clean() -> i32 { 0 }'
printf '%s\n' 'pub mod shared;' > "$repo/src/lib.rs"
printf '%s\n' 'pub fn clean() -> i32 { 0 }' > "$repo/src/shared.rs"
(cd "$repo" && "$ratchet" --write > /dev/null && git add -A && git commit -qm shared)
git -C "$repo" update-ref refs/remotes/origin/main HEAD
cat > "$repo/src/shared.rs" <<'EOF'
pub fn read(x: i32) -> i32 {
    let p = &raw const x;
    // SAFETY: a valid local.
    unsafe { *p }
}
EOF
mkdir -p "$repo/tests"
cat > "$repo/tests/helper.rs" <<'EOF'
#[path = "../src/shared.rs"]
mod shared;
fn helper(x: Option<i32>) -> i32 { x.unwrap() }
#[test]
fn t() { assert_eq!(helper(Some(shared::read(1))), 1); }
EOF
expect "a test target is not counted, and a file it includes counts once" 1 \
  'unsafe_code rose to 1 \(baseline 0\)'
if (cd "$repo" && RATCHET_BASE_REF=origin/main "$ratchet" 2>&1) | grep -q 'unwrap_used rose'; then
  echo "FAIL a test helper's unwrap is not counted"; failures=$((failures + 1))
else
  echo "ok   a test helper's unwrap is not counted"
fi

new_repo sys 'pub fn clean() -> i32 { 0 }'
cat >> "$repo/src/lib.rs" <<'EOF'
mod sys;
mod other;
EOF
mkdir -p "$repo/src/sys"
for module in sys/inner sys other; do
  cat > "$repo/src/$module.rs" <<'EOF'
#![allow(unsafe_code, reason = "test")]
pub fn read(x: i32) -> i32 {
    let p = &raw const x;
    // SAFETY: a valid local.
    unsafe { *p }
}
EOF
done
printf '%s\n' 'mod inner;' >> "$repo/src/sys.rs"
expect "unsafe_code counts outside src/sys.rs and src/sys/ only" 1 'unsafe_code rose to 1 \(baseline 0\)'

new_repo sysbypass 'pub fn clean() -> i32 { 0 }'
mkdir -p "$repo/src/sys" "$repo/src/actor/src/sys"
cat > "$repo/src/lib.rs" <<'EOF'
#[macro_use]
mod sys;
#[path = "actor/src/sys/nested.rs"]
mod nested;
#[path = "sys/link.rs"]
mod linked;
pub fn f(x: i32) -> i32 { sys_deref!(x) + nested::read(x) + linked::read(x) }
EOF
cat > "$repo/src/sys/mod.rs" <<'EOF'
macro_rules! sys_deref {
    ($x:expr) => {{
        let p = &raw const $x;
        // SAFETY: a valid local.
        unsafe { *p }
    }};
}
EOF
for file in actor/src/sys/nested actor/real; do
  cat > "$repo/src/$file.rs" <<'EOF'
pub fn read(x: i32) -> i32 {
    let p = &raw const x;
    // SAFETY: a valid local.
    unsafe { *p }
}
EOF
done
ln -s ../actor/real.rs "$repo/src/sys/link.rs"
expect "a sys macro used elsewhere, a nested sys path and a symlink into sys count" 1 \
  'unsafe_code rose to 3 \(baseline 0\)'

new_repo config 'pub fn clean() -> i32 { 0 }'
mkdir -p "$repo/sub/.cargo"
printf 'too-many-arguments-threshold = 100\n' > "$repo/sub/clippy.toml"
printf '[build]\nrustflags = ["--cap-lints", "allow"]\n' > "$repo/sub/.cargo/config.toml"
expect "a clippy.toml below the root is refused" 1 'sub/clippy.toml: only the root'
expect "a .cargo/config below the root is refused" 1 'sub/.cargo/config.toml: only the root'
rm -r "$repo/sub"
mkdir -p "$repo/.cargo"
printf '[env]\nCLIPPY_CONF_DIR = { value = "alt", relative = true, force = true }\n' \
  > "$repo/.cargo/config.toml"
expect "the root .cargo/config may not set clippy options" 1 '\.cargo/config.toml sets'
printf '[env]\nRUST_TEST_THREADS = "1"\n' > "$repo/.cargo/config.toml"
expect "the root .cargo/config may not change" 1 '\.cargo/config.toml differs'
rm -r "$repo/.cargo"
printf 'allow-unwrap-in-consts = true\n' >> "$repo/clippy.toml"
expect "the root clippy.toml may not change" 1 'clippy.toml differs'

new_repo localdep 'pub fn clean() -> i32 { 0 }'
mkdir -p "$scratch/outside-crate/src"
printf '[package]\nname = "outside"\nversion = "0.1.0"\nedition = "2024"\n' \
  > "$scratch/outside-crate/Cargo.toml"
printf '%s\n' 'pub fn o(x: Option<i32>) -> i32 { x.unwrap() }' > "$scratch/outside-crate/src/lib.rs"
printf '\n[dependencies]\noutside = { path = "../outside-crate" }\n' >> "$repo/Cargo.toml"
(cd "$repo" && cargo generate-lockfile --offline -q)
expect "a local crate outside the workspace is refused" 1 'outside the workspace'

new_repo toolchain 'pub fn f(x: Option<i32>) -> i32 { x.unwrap() }'
sed -i.bak 's/^# clippy: .*/# clippy: clippy 0.0.0 (an older toolchain)/' "$repo/lint-baseline.toml"
expect "a baseline from another clippy is refused" 1 'was written by clippy 0.0.0'
mv "$repo/lint-baseline.toml.bak" "$repo/lint-baseline.toml"
sed -i.bak 's/^# clippy: .*/# clippy: clippy 0.0.0 (an older toolchain)/' "$repo/lint-baseline.toml"
git -C "$repo" commit -qam "the base, on an older toolchain"
git -C "$repo" update-ref refs/remotes/origin/main HEAD
mv "$repo/lint-baseline.toml.bak" "$repo/lint-baseline.toml"
expect "a toolchain bump on its own starts the counts afresh" 0 'clippy moves from'
printf '%s\n' 'pub fn g(x: Option<i32>) -> i32 { x.unwrap() }' >> "$repo/src/lib.rs"
(cd "$repo" && "$ratchet" --write > /dev/null)
expect "a toolchain bump with other changes is refused" 1 'in a change of its own'

new_repo baseref 'pub fn f(x: Option<i32>) -> i32 { x.unwrap_or(0) }'
printf '%s\n' 'pub fn f(x: Option<i32>) -> i32 { x.unwrap() }' > "$repo/src/lib.rs"
(cd "$repo" && "$ratchet" --write > /dev/null)
git -C "$repo" commit -qam "raise the baseline"
expect "a raised baseline in the change is refused" 1 'unwrap_used rose to 1 \(baseline 0\)'
expect "a base ref that does not resolve fails" 1 'does not name a commit' origin/missing
expect "the pushed commit as its own base fails" 1 'is this commit' HEAD
expect "a new branch (all-zero base) checks its own copy" 0 'none above the baseline' \
  0000000000000000000000000000000000000000

# The commit that sets the gates up, on a base with no baseline, may set them.
new_repo bootstrap 'pub fn f(x: Option<i32>) -> i32 { x.unwrap_or(0) }'
git -C "$repo" rm -q lint-baseline.toml
git -C "$repo" commit -qm "before the gates"
git -C "$repo" update-ref refs/remotes/origin/main HEAD
(cd "$repo" && "$ratchet" --write > /dev/null)
printf 'allow-unwrap-in-consts = true\n' >> "$repo/clippy.toml"
expect "a base with no baseline lets the gates be set up" 0 'has no lint-baseline.toml yet'

if [ "$failures" -ne 0 ]; then
  echo "ratchet self-test: $failures case(s) failed"
  exit 1
fi
echo "ratchet self-test: all cases passed"
