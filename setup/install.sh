#!/bin/bash
# Links this folder's files to where Rift and Hammerspoon look for them, and builds
# the Swift helper. Safe to run again. Anything in the way is moved to a backup folder.
# It does not install or restart any app.
set -euo pipefail
installer=$(perl -MCwd=abs_path -e 'print(abs_path(shift) // die $!)' -- "$0")
here=${installer%/*}
backup="$HOME/.local/state/rift-setup/backup-$(date +%Y%m%d-%H%M%S)"

link() { # link <file in setup/> <where the app looks>
  local from="$here/$1" to="$2"
  [ -f "$from" ] || { echo "missing $from" >&2; exit 1; }
  if [ -L "$to" ] && perl -e 'exit((readlink($ARGV[0]) // "") eq $ARGV[1] ? 0 : 1)' -- "$to" "$from"; then
    return
  fi
  mkdir -p "$(dirname "$to")"
  if [ -e "$to" ] || [ -L "$to" ]; then
    mkdir -p "$backup/$(dirname "$1")"
    cp -P -p "$to" "$backup/$1"
  fi
  # Swap in one step, so a running app never finds the file missing.
  ln -s "$from" "$to.new-link"
  mv -f "$to.new-link" "$to"
  echo "linked $to"
}

build() { # build <name>: compiled next to the link, only when the source has changed
  local dir="$HOME/.hammerspoon/$1" src="$here/hammerspoon/$1/$1.swift" sum
  sum=$(shasum -a 256 "$src" | cut -d' ' -f1)
  [ -x "$dir/$1" ] && [ "$(cat "$dir/.built-from" 2>/dev/null || true)" = "$sum" ] && return
  if [ -e "$dir/$1" ]; then
    mkdir -p "$backup/hammerspoon/$1"
    cp -p "$dir/$1" "$backup/hammerspoon/$1/$1"
  fi
  swiftc -O "$src" -o "$dir/$1.new"
  mv -f "$dir/$1.new" "$dir/$1"
  echo "$sum" > "$dir/.built-from"
  echo "built $dir/$1"
}

in_this_repo() {
  # Keep link bytes out of shell command substitution (it drops trailing newlines).
  # Follow links even at the leaf: the old target itself can already be gone.
  perl -MErrno=ENOENT -e '
    my ($root, $link) = @ARGV;
    my @repo = stat($root) or exit 1;
    if ($link =~ m{^/}) { chdir "/" or exit 1 }
    my @parts = split m{/}, $link;
    my $hops = 0;
    while (@parts) {
      my $part = shift @parts;
      next if $part eq "" || $part eq ".";
      unless (lstat $part) {
        # Only a plain missing suffix has a known containing directory.
        exit 1 unless $! == ENOENT;
        exit 1 if grep { $_ eq ".." } @parts;
        last;
      }
      if (-l _) {
        exit 1 if ++$hops > 40;
        my $to = readlink($part) // exit 1;
        if ($to =~ m{^/}) { chdir "/" or exit 1 }
        unshift @parts, split m{/}, $to;
      } elsif (-d _) {
        chdir $part or exit 1;
      } else {
        exit 1 if @parts;
      }
    }
    while (1) {
      my @dir = stat(".") or exit 1;
      exit 0 if $dir[0] == $repo[0] && $dir[1] == $repo[1];
      chdir ".." or exit 1;
      my @parent = stat(".") or exit 1;
      exit 1 if $dir[0] == $parent[0] && $dir[1] == $parent[1];
    }
  ' -- "$here/.." "$1"
}

for f in config.toml mouse.sh; do link "rift/$f" "$HOME/.config/rift/$f"; done
# Rift draws the border itself now. Remove the old link only if it is ours.
old="$HOME/.config/borders/bordersrc"
if [ -L "$old" ] && in_this_repo "$old"; then
  rm -f "$old"
  echo "removed old link $old"
fi
# Rift draws the dictation glow itself now: remove the old script's link and the mic helper,
# but only what this checkout put there.
old="$HOME/.hammerspoon/dictation-glow.lua"
if [ -L "$old" ] && in_this_repo "$old"; then
  rm -f "$old"
  echo "removed old link $old"
fi
old="$HOME/.hammerspoon/miclevel"
if [ -L "$old/miclevel.swift" ] && in_this_repo "$old/miclevel.swift"; then
  rm -f "$old/miclevel.swift" "$old/miclevel" "$old/miclevel.new" "$old/.built-from"
  rmdir "$old" 2>/dev/null || true
  echo "removed old helper $old"
fi
# Rift does these jobs itself now.
for old in "$HOME/.config/rift/other-screen.sh" "$HOME/.hammerspoon/open-here.lua" \
  "$HOME/.hammerspoon/rift-fit.lua" "$HOME/.hammerspoon/desktop-merge.lua"; do
  if [ -L "$old" ] && in_this_repo "$old"; then
    rm -f "$old"
    echo "removed old link $old"
  fi
done
for f in "$here"/hammerspoon/*.lua; do link "hammerspoon/${f##*/}" "$HOME/.hammerspoon/${f##*/}"; done
for h in trackswipe; do
  link "hammerspoon/$h/$h.swift" "$HOME/.hammerspoon/$h/$h.swift"
  build "$h"
done

[ -d "$backup" ] && echo "previous files kept in $backup"
[ -d /Applications/Hammerspoon.app ] || echo "note: Hammerspoon is not installed"
[ -x "$HOME/.local/bin/rift-cli" ] || echo "note: rift-cli is missing. Take it from the same rift-fork-arm64 artifact as your Rift.app (fork-build workflow) and put it at ~/.local/bin/rift-cli"
echo "done. Reload Hammerspoon to pick up script changes; Rift reloads its config by itself."
