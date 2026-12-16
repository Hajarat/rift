#!/bin/bash
# Exercise the real installer in a disposable checkout and home; no Swift build needed.
set -euo pipefail
cd "$(dirname "$0")/.."
fixture=$(mktemp -d "${TMPDIR:-/tmp}/rift-links.XXXXXXXX")
trap 'rm -rf "$fixture"' EXIT
fixture=$(cd "$fixture" && pwd -P)
export HOME="$fixture/home"
mkdir -p "$fixture/checkout" "$HOME/.config/borders" "$fixture/elsewhere"
cp -R setup "$fixture/checkout/"
setup="$fixture/checkout/setup"
for helper in trackswipe miclevel; do
  dir="$HOME/.hammerspoon/$helper"
  mkdir -p "$dir"
  touch "$dir/$helper"
  chmod +x "$dir/$helper"
  shasum -a 256 "$setup/hammerspoon/$helper/$helper.swift" | cut -d' ' -f1 > "$dir/.built-from"
done

rc="$HOME/.config/borders/bordersrc"
other="$fixture/elsewhere/bordersrc"
printf 'independent config\n' > "$other"
failed=0
check() {
  local name="$1" expected="$2" actual=removed
  bash "$setup/install.sh" > /dev/null
  if [ -L "$rc" ]; then
    actual=link
  elif [ -f "$rc" ]; then
    actual=file
  fi
  echo "$name: expected $expected, got $actual"
  if [ "$expected" != "$actual" ]; then failed=1; fi
  [ -f "$other" ]
  rm -f "$rc"
}

cp "$other" "$rc"
check regular-file file
ln -s "$other" "$rc"
check unrelated-link link
ln -s "$setup/borders/bordersrc" "$rc"
check old-absolute-link removed
ln -s "$setup/../../elsewhere/bordersrc" "$rc"
[ "$rc" -ef "$other" ]
check external-target-via-parent link
# A previous installation may have used a symlink to the same checkout.
ln -s "$fixture/checkout" "$fixture/alias"
[ "$fixture/alias/setup" -ef "$setup" ]
ln -s "$fixture/alias/setup/borders/bordersrc" "$rc"
check old-aliased-link removed
ln -s ../../../checkout/setup/borders/bordersrc "$rc"
[ "$(dirname "$rc")/../../../checkout/setup" -ef "$setup" ]
check old-relative-link removed
# Links are followed to the end, in both directions.
ln -s "$setup/borders/bordersrc" "$fixture/elsewhere/to-checkout"
ln -s "$fixture/elsewhere/to-checkout" "$rc"
check link-chain-into-checkout removed
ln -s "$other" "$fixture/checkout/to-elsewhere"
ln -s "$fixture/checkout/to-elsewhere" "$rc"
check link-chain-out-of-checkout link
# A neighbour whose name starts with the checkout's is not the checkout.
mkdir -p "$fixture/checkout-two/setup/borders"
ln -s "$fixture/checkout-two/setup/borders/bordersrc" "$rc"
check similarly-named-checkout link
ln -s bordersrc "$rc"
check link-to-itself link
exit "$failed"
