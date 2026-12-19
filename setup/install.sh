#!/bin/bash
# Links this folder's files to where Rift and Hammerspoon look for them.
# Safe to run again. Anything in the way is moved to a backup folder.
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

for f in config.toml other-screen.sh; do link "rift/$f" "$HOME/.config/rift/$f"; done
# Rift draws the border itself now. Remove the old link only if it is ours.
old="$HOME/.config/borders/bordersrc"
if [ -L "$old" ] && in_this_repo "$old"; then
  rm -f "$old"
  echo "removed old link $old"
fi
# Rift handles mouse buttons and overview swipes itself now: remove the old scripts and
# built helpers only when they belong to this checkout.
for old in "$HOME/.config/rift/mouse.sh" "$HOME/.hammerspoon/dictation-glow.lua" "$HOME/.hammerspoon/trackpad-swipe.lua"; do
  if [ -L "$old" ] && in_this_repo "$old"; then
    rm -f "$old"
    echo "removed old link $old"
  fi
done
for helper in miclevel trackswipe; do
  old="$HOME/.hammerspoon/$helper"
  if [ -L "$old/$helper.swift" ] && in_this_repo "$old/$helper.swift"; then
    rm -f "$old/$helper.swift" "$old/$helper" "$old/$helper.new" "$old/.built-from"
    rmdir "$old" 2>/dev/null || true
    echo "removed old helper $old"
  fi
done
for f in "$here"/hammerspoon/*.lua; do link "hammerspoon/${f##*/}" "$HOME/.hammerspoon/${f##*/}"; done

[ -d "$backup" ] && echo "previous files kept in $backup"
[ -d /Applications/Hammerspoon.app ] || echo "note: Hammerspoon is not installed"
[ -x "$HOME/.local/bin/rift-cli" ] || echo "note: rift-cli is missing. Take it from the same rift-fork-arm64 artifact as your Rift.app (fork-build workflow) and put it at ~/.local/bin/rift-cli"
echo "done. Reload Hammerspoon to pick up script changes; Rift reloads its config by itself."
