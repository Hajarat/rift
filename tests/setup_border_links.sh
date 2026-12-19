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

rc="$HOME/.config/borders/bordersrc"
other="$fixture/elsewhere/bordersrc"
printf 'independent config\n' > "$other"
failed=0
check() {
  local name="$1" expected="$2" actual=removed
  bash "${3:-$setup/install.sh}" > /dev/null
  if [ -L "$rc" ]; then
    actual=link
  elif [ -f "$rc" ]; then
    actual=file
  fi
  if [ ! "$HOME/.config/rift/config.toml" -ef "$setup/rift/config.toml" ]; then
    echo "$name: config link does not resolve to this checkout" >&2
    ls -l "$HOME/.config/rift/config.toml" >&2
    failed=1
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

# A custom HOME can itself be an alias, as can the path used to invoke setup.
ln -s home "$fixture/custom home"
export HOME="$fixture/custom home"
rc="$HOME/.config/borders/bordersrc"
ln -s ../../../alias/setup/borders/bordersrc "$rc"
check aliased-home-and-checkout removed "$fixture/alias/setup/install.sh"
ln -s ../../../elsewhere/bordersrc "$rc"
[ "$rc" -ef "$other" ]
check aliased-home-external link "$fixture/alias/setup/install.sh"

# A symlink target may end in a newline. This directory is a sibling, not the checkout.
separate="$fixture/checkout"$'\n'
mkdir "$separate"
cp "$other" "$separate/bordersrc"
ln -s "$separate" "$fixture/dotfiles"
ln -s "$fixture/dotfiles/bordersrc" "$rc"
[ "$rc" -ef "$separate/bordersrc" ]
check external-directory-with-trailing-newline link

# The kernel follows the alias before resolving .., even with a second setup next door.
cp -R setup "$fixture/elsewhere/"
ln -s "$setup" "$fixture/elsewhere/current"
installer="$fixture/elsewhere/current/../setup/install.sh"
[ "$installer" -ef "$setup/install.sh" ]
[ ! "$installer" -ef "$fixture/elsewhere/setup/install.sh" ]
ln -s "$other" "$rc"
[ "$rc" -ef "$other" ]
check external-link-via-aliased-installer link "$installer"
# A newline on the final component is significant too, in either direction.
ln -s "$separate" "$rc"
check newline-on-final-target link
ln -s "$setup/borders/bordersrc" "$separate/legacy"
ln -s "$fixture/dotfiles/legacy" "$rc"
check newline-alias-back-to-checkout removed "$installer"

# A link to the script itself must not make its parent the checkout.
ln -s "$setup/install.sh" "$fixture/elsewhere/setup/run"
ln -s "$other" "$rc"
check script-symlink link "$fixture/elsewhere/setup/run"

# A missing component followed by .. has no physical parent to verify.
ln -s "$setup/missing/../bordersrc" "$rc"
check ambiguous-parent link

valid_stamp="0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"

# The old dictation glow: its links and built mic helper go only when they are this checkout's.
glow="$HOME/.hammerspoon/dictation-glow.lua"
mic="$HOME/.hammerspoon/miclevel"
mkdir -p "$mic"
ln -s "$setup/hammerspoon/dictation-glow.lua" "$glow"
ln -s "$setup/hammerspoon/miclevel/miclevel.swift" "$mic/miclevel.swift"
printf 'built-miclevel-bytes\n' > "$mic/miclevel"
printf '%s\n' "$valid_stamp" > "$mic/.built-from"
rm -rf "$HOME/.local/state/rift-setup"
ln -s "$other" "$rc"
check old-glow-removed link "$installer"
if [ -e "$glow" ] || [ -L "$glow" ] || [ -e "$mic" ]; then
  echo "old-glow-removed: the old glow link or mic helper is still there" >&2
  failed=1
fi
if ! grep -rqx 'built-miclevel-bytes' "$HOME/.local/state/rift-setup"/backup-*/hammerspoon/miclevel/miclevel 2>/dev/null; then
  echo "old-glow-removed: compiled miclevel binary was not backed up before removal" >&2
  failed=1
fi
mkdir -p "$mic"
ln -s "$other" "$glow"
ln -s "$other" "$mic/miclevel.swift"
touch "$mic/miclevel"
ln -s "$other" "$rc"
check unrelated-glow-kept link "$installer"
if [ ! -L "$glow" ] || [ ! -f "$mic/miclevel" ]; then
  echo "unrelated-glow-kept: a glow file that is not this checkout's was removed" >&2
  failed=1
fi

# Scripts whose jobs Rift does itself: each link goes only when it is this checkout's.
for script in rift/other-screen.sh hammerspoon/open-here.lua hammerspoon/rift-fit.lua \
  hammerspoon/desktop-merge.lua hammerspoon/init.lua; do
  case "$script" in
    rift/*) old="$HOME/.config/$script" ;;
    *) old="$HOME/.$script" ;;
  esac
  mkdir -p "$(dirname "$old")"
  ln -s "$setup/$script" "$old"
  ln -s "$other" "$rc"
  check "old-${script##*/}-removed" link "$installer"
  if [ -L "$old" ]; then
    echo "old-${script##*/}-removed: the old link is still there" >&2
    failed=1
  fi
  ln -s "$other" "$old"
  ln -s "$other" "$rc"
  check "unrelated-${script##*/}-kept" link "$installer"
  if [ ! "$old" -ef "$other" ]; then
    echo "unrelated-${script##*/}-kept: a link that is not this checkout's was removed" >&2
    failed=1
  fi
  rm -f "$old"
done

# The old mouse script, trackpad swipe script, and trackswipe helper go only when they are ours.
mouse="$HOME/.config/rift/mouse.sh"
swipe="$HOME/.hammerspoon/trackpad-swipe.lua"
trackswipe="$HOME/.hammerspoon/trackswipe"
mkdir -p "$trackswipe"
ln -s "$setup/rift/mouse.sh" "$mouse"
ln -s "$setup/hammerspoon/trackpad-swipe.lua" "$swipe"
ln -s "$setup/hammerspoon/trackswipe/trackswipe.swift" "$trackswipe/trackswipe.swift"
printf 'built-trackswipe-bytes\n' > "$trackswipe/trackswipe"
printf '%s\n' "$valid_stamp" > "$trackswipe/.built-from"
rm -rf "$HOME/.local/state/rift-setup"
ln -s "$other" "$rc"
check old-input-helpers-removed link "$installer"
if [ -e "$mouse" ] || [ -L "$mouse" ] || [ -e "$swipe" ] || [ -L "$swipe" ] || [ -e "$trackswipe" ]; then
  echo "old-input-helpers-removed: an old mouse or swipe link or helper is still there" >&2
  failed=1
fi
if ! grep -rqx 'built-trackswipe-bytes' "$HOME/.local/state/rift-setup"/backup-*/hammerspoon/trackswipe/trackswipe 2>/dev/null; then
  echo "old-input-helpers-removed: compiled trackswipe binary was not backed up before removal" >&2
  failed=1
fi

# An interrupted helper backup keeps the .swift link so a retry cleans up and backs up.
mkdir -p "$trackswipe"
ln -s "$setup/hammerspoon/trackswipe/trackswipe.swift" "$trackswipe/trackswipe.swift"
printf 'retry-trackswipe-bytes\n' > "$trackswipe/trackswipe"
printf '%s\n' "$valid_stamp" > "$trackswipe/.built-from"
rm -rf "$HOME/.local/state/rift-setup"
mkdir -p "$HOME/.local/state"
printf 'block\n' > "$HOME/.local/state/rift-setup"
if "$installer" >/dev/null 2>&1; then
  echo "interrupted-helper-backup-retry: installer should fail when backup dir is blocked" >&2
  failed=1
fi
if [ ! -L "$trackswipe/trackswipe.swift" ] || [ ! -f "$trackswipe/trackswipe" ]; then
  echo "interrupted-helper-backup-retry: ownership link or binary lost before backup succeeded" >&2
  failed=1
fi
rm -f "$HOME/.local/state/rift-setup"
ln -s "$other" "$rc"
check interrupted-helper-backup-retry link "$installer"
if [ -e "$trackswipe" ] || ! grep -rqx 'retry-trackswipe-bytes' "$HOME/.local/state/rift-setup"/backup-*/hammerspoon/trackswipe/trackswipe 2>/dev/null; then
  echo "interrupted-helper-backup-retry: retry did not back up and remove old helper" >&2
  failed=1
fi
mkdir -p "$trackswipe"
ln -s "$other" "$mouse"
ln -s "$other" "$swipe"
ln -s "$other" "$trackswipe/trackswipe.swift"
touch "$trackswipe/trackswipe"
ln -s "$other" "$rc"
check unrelated-input-helpers-kept link "$installer"
if [ ! -L "$mouse" ] || [ ! -L "$swipe" ] || [ ! -f "$trackswipe/trackswipe" ]; then
  echo "unrelated-input-helpers-kept: a file that is not this checkout's was removed" >&2
  failed=1
fi
rm -rf "$glow" "$mic" "$mouse" "$swipe" "$trackswipe"

# A nested setup inside this checkout (e.g. .worktrees/other/setup) is not this setup.
nested="$fixture/checkout/.worktrees/other/setup"
mkdir -p "$nested/rift" "$nested/borders" "$nested/hammerspoon/miclevel" "$nested/hammerspoon/trackswipe"
touch "$nested/borders/bordersrc" "$nested/rift/mouse.sh" "$nested/hammerspoon/dictation-glow.lua" \
  "$nested/hammerspoon/trackpad-swipe.lua" "$nested/hammerspoon/miclevel/miclevel.swift" \
  "$nested/hammerspoon/trackswipe/trackswipe.swift"
mkdir -p "$mic" "$trackswipe"
ln -s "$nested/borders/bordersrc" "$rc"
ln -s "$nested/rift/mouse.sh" "$mouse"
ln -s "$nested/hammerspoon/dictation-glow.lua" "$glow"
ln -s "$nested/hammerspoon/trackpad-swipe.lua" "$swipe"
ln -s "$nested/hammerspoon/miclevel/miclevel.swift" "$mic/miclevel.swift"
touch "$mic/miclevel"
printf '%s\n' "$valid_stamp" > "$mic/.built-from"
ln -s "$nested/hammerspoon/trackswipe/trackswipe.swift" "$trackswipe/trackswipe.swift"
touch "$trackswipe/trackswipe"
printf '%s\n' "$valid_stamp" > "$trackswipe/.built-from"
check nested-worktree-setup-kept link "$installer"
for kept in "$mouse" "$glow" "$swipe" "$mic/miclevel.swift" "$mic/miclevel" "$mic/.built-from" \
  "$trackswipe/trackswipe.swift" "$trackswipe/trackswipe" "$trackswipe/.built-from"; do
  if [ ! -e "$kept" ] && [ ! -L "$kept" ]; then
    echo "nested-worktree-setup-kept: deleted $kept from nested setup" >&2
    failed=1
  fi
done
rm -rf "$glow" "$mic" "$mouse" "$swipe" "$trackswipe"

# Replaced helper binaries (symlink, regular file without .built-from, or newer regular file)
# must survive when the old .swift link is cleaned up, for both miclevel and trackswipe.
custom_bin="$fixture/elsewhere/custom-helper"
printf 'custom helper\n' > "$custom_bin"
chmod +x "$custom_bin"
for helper in miclevel trackswipe; do
  hdir="$HOME/.hammerspoon/$helper"
  # 1. Symlink replacement without .built-from
  mkdir -p "$hdir"
  ln -s "$setup/hammerspoon/$helper/$helper.swift" "$hdir/$helper.swift"
  ln -s "$custom_bin" "$hdir/$helper"
  ln -s "$other" "$rc"
  check "replaced-symlink-$helper-kept" link "$installer"
  if [ -L "$hdir/$helper.swift" ] || [ ! -L "$hdir/$helper" ] || [ ! "$hdir/$helper" -ef "$custom_bin" ]; then
    echo "replaced-symlink-$helper-kept: custom symlink lost or swift link left behind" >&2
    failed=1
  fi
  rm -rf "$hdir"

  # 2. Regular file replacement without .built-from
  mkdir -p "$hdir"
  ln -s "$setup/hammerspoon/$helper/$helper.swift" "$hdir/$helper.swift"
  cp "$custom_bin" "$hdir/$helper"
  ln -s "$other" "$rc"
  check "replaced-regular-no-stamp-$helper-kept" link "$installer"
  if [ -L "$hdir/$helper.swift" ] || [ ! -f "$hdir/$helper" ]; then
    echo "replaced-regular-no-stamp-$helper-kept: custom binary lost or swift link left behind" >&2
    failed=1
  fi
  rm -rf "$hdir"

  # 3. Regular file replacement newer than .built-from
  mkdir -p "$hdir"
  ln -s "$setup/hammerspoon/$helper/$helper.swift" "$hdir/$helper.swift"
  printf '%s\n' "$valid_stamp" > "$hdir/.built-from"
  touch -t 202001010000 "$hdir/.built-from"
  cp "$custom_bin" "$hdir/$helper"
  ln -s "$other" "$rc"
  check "replaced-newer-$helper-kept" link "$installer"
  if [ -L "$hdir/$helper.swift" ] || [ ! -f "$hdir/$helper" ]; then
    echo "replaced-newer-$helper-kept: newer custom binary lost or swift link left behind" >&2
    failed=1
  fi
  rm -rf "$hdir"
done

# What the old installer left is cleaned up; whatever it can't be shown to have made stays in place.
older="$fixture/elsewhere/older-build"
printf 'independent older build\n' > "$older"
touch -t 202001010000 "$older"
put_old_helper() { # put_old_helper <link target>: what the previous installer left, in the order it wrote it
  rm -rf "$hdir" "$HOME/.local/state/rift-setup"
  mkdir -p "$hdir"
  ln -s "$1" "$hdir/$helper.swift"
  printf 'our build\n' > "$hdir/$helper"
  printf '%s\n' "$valid_stamp" > "$hdir/.built-from"
  # Keep later changes out of the same clock tick.
  sleep 0.05
}
holds() { [ -f "$1" ] && [ "$(cat "$1")" = "$2" ]; } # holds <file> <content>
gone() { [ ! -e "$1" ] && [ ! -L "$1" ]; }
backed_up() { holds "$(echo "$HOME/.local/state/rift-setup"/backup-*/hammerspoon/"$helper/$helper")" 'our build'; }
whole() { [ -L "$hdir/$helper.swift" ] && holds "$hdir/$helper" 'our build' && [ -f "$hdir/.built-from" ]; }
expect() { # expect <case> <condition...>: run the installer, then check
  local name="$1-$helper"
  shift
  ln -s "$other" "$rc"
  check "$name" link "$installer"
  if ! "$@"; then
    echo "$name: wrong files removed or kept" >&2
    find "$hdir" "$HOME/.local/state/rift-setup" -ls >&2 || true
    failed=1
  fi
}
for helper in miclevel trackswipe; do
  hdir="$HOME/.hammerspoon/$helper"
  ours="$setup/hammerspoon/$helper/$helper.swift"

  put_old_helper "$ours"
  cleaned() { gone "$hdir" && backed_up; }
  expect owned-helper-cleaned cleaned
  expect second-run-changes-nothing cleaned

  # An earlier run can stop after moving the binary.
  put_old_helper "$ours"
  rm "$hdir/$helper"
  expect half-cleaned-helper-finished gone "$hdir"

  put_old_helper "$ours"
  printf 'staged by hand\n' > "$hdir/$helper.new"
  staged_kept() { holds "$hdir/$helper.new" 'staged by hand' && gone "$hdir/$helper" && backed_up; }
  expect staged-build-kept staged_kept

  # Both leave a modification time older than the stamp.
  replacement_kept() { holds "$hdir/$helper" 'independent older build' && gone "$hdir/$helper.swift"; }
  put_old_helper "$ours"
  cp -p "$older" "$hdir/$helper"
  expect copied-over-with-old-date-kept replacement_kept
  put_old_helper "$ours"
  cp -p "$older" "$fixture/elsewhere/to-move"
  mv "$fixture/elsewhere/to-move" "$hdir/$helper"
  expect moved-over-with-old-date-kept replacement_kept
  put_old_helper "$ours"
  cp -p "$older" "$hdir/$helper"
  touch -t 203001010000 "$hdir/.built-from"
  expect replaced-then-stamp-redated-kept replacement_kept

  # A folder the user linked in from elsewhere is theirs to clean.
  put_old_helper "$ours"
  mv "$hdir" "$fixture/elsewhere/linked-helper"
  ln -s "$fixture/elsewhere/linked-helper" "$hdir"
  expect linked-helper-folder-kept whole
  rm -rf "$hdir" "$fixture/elsewhere/linked-helper"

  # Two setups can reach one file. The folder named in the link is the one that installed it.
  mkdir -p "$setup/hammerspoon" "$fixture/elsewhere/third"
  ln -s "$nested/hammerspoon/$helper" "$setup/hammerspoon/$helper"
  put_old_helper "$nested/hammerspoon/$helper/$helper.swift"
  expect other-setup-reached-from-here-kept whole
  put_old_helper "$ours"
  expect own-link-through-other-setup-cleaned cleaned
  rm "$setup/hammerspoon/$helper"
  ln -s "$setup/hammerspoon" "$fixture/elsewhere/third/hammerspoon"
  put_old_helper "$fixture/elsewhere/third/hammerspoon/$helper/$helper.swift"
  expect other-setup-leading-here-kept whole
  rm -rf "$hdir" "$fixture/elsewhere/third" "$setup/hammerspoon"
done

# The installer must not mistake a different config link for the current one either.
config="$HOME/.config/rift/config.toml"
rm "$config"
ln -s "$setup/rift/config.toml"$'\n' "$config"
check config-link-with-newline removed
exit "$failed"
