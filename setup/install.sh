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

points_to_former_target() {
  # points_to_former_target <link> <relative path under setup/>
  # Keep link bytes out of shell command substitution (it drops trailing newlines).
  # Follow links even at the leaf: the old target itself can already be gone.
  perl -MCwd=abs_path -MErrno=ENOENT -e '
    sub resolve_path {
      my ($path) = @_;
      if ($path =~ m{^/}) { chdir "/" or return () }
      my @parts = split m{/}, $path, -1;
      my @tail;
      my $hops = 0;
      while (@parts) {
        my $part = shift @parts;
        next if $part eq "" || $part eq ".";
        if (@tail) {
          return () if $part eq "..";
          push @tail, $part;
          next;
        }
        unless (lstat $part) {
          return () unless $! == ENOENT;
          push @tail, $part;
          next;
        }
        if (-l _) {
          return () if ++$hops > 40;
          my $to = readlink($part) // return ();
          if ($to =~ m{^/}) { chdir "/" or return () }
          unshift @parts, split m{/}, $to, -1;
        } elsif (-d _) {
          chdir $part or return ();
        } else {
          return () if @parts;
          push @tail, $part;
        }
      }
      my $base = abs_path(".") // return ();
      return ($base, @tail);
    }
    my ($setup_dir, $rel, $link) = @ARGV;
    my @got = resolve_path($link);
    my @want = resolve_path("$setup_dir/$rel");
    exit(@got && @want && join("/", @got) eq join("/", @want) ? 0 : 1);
  ' -- "$here" "$2" "$1"
}

remove_old_link() { # remove_old_link <installed link> <former relative path under setup/>
  local old="$1" rel="$2"
  if [ -L "$old" ] && points_to_former_target "$old" "$rel"; then
    rm -f "$old"
    echo "removed old link $old"
  fi
}

remove_old_helper() { # remove_old_helper <miclevel|trackswipe>
  local helper="$1"
  local old="$HOME/.hammerspoon/$helper"
  local stamp="$old/.built-from"
  local bin="$old/$helper"
  local removed_bin=0
  if [ -L "$old/$helper.swift" ] && points_to_former_target "$old/$helper.swift" "hammerspoon/$helper/$helper.swift"; then
    # Remove the compiled binary only when .built-from proves this installer built it
    # and the binary is a regular file not replaced after the stamp was written.
    if [ -f "$stamp" ] && [ ! -L "$stamp" ] && grep -Eq '^[0-9a-f]{64}$' "$stamp"; then
      if [ ! -e "$bin" ] && [ ! -L "$bin" ]; then
        rm -f "$stamp"
      elif [ -f "$bin" ] && [ ! -L "$bin" ] && [ ! "$bin" -nt "$stamp" ]; then
        mkdir -p "$backup/hammerspoon/$helper"
        cp -p "$bin" "$backup/hammerspoon/$helper/$helper"
        rm -f "$bin" "$stamp"
        removed_bin=1
        if [ -f "$old/$helper.new" ] && [ ! -L "$old/$helper.new" ]; then
          rm -f "$old/$helper.new"
        fi
      fi
    fi
    # Remove the .swift link last so an interrupted backup can be retried cleanly.
    rm -f "$old/$helper.swift"
    rmdir "$old" 2>/dev/null || true
    if [ "$removed_bin" -eq 1 ]; then
      echo "removed old helper $old (backed up to $backup/hammerspoon/$helper/$helper)"
    else
      echo "removed old link $old/$helper.swift"
    fi
  fi
}

for f in config.toml other-screen.sh; do link "rift/$f" "$HOME/.config/rift/$f"; done
# Rift draws the border, dictation glow, mouse buttons and overview swipes itself now.
# Remove each old link and built helper only when it belongs to this exact checkout.
remove_old_link "$HOME/.config/borders/bordersrc" "borders/bordersrc"
remove_old_link "$HOME/.config/rift/mouse.sh" "rift/mouse.sh"
remove_old_link "$HOME/.hammerspoon/dictation-glow.lua" "hammerspoon/dictation-glow.lua"
remove_old_link "$HOME/.hammerspoon/trackpad-swipe.lua" "hammerspoon/trackpad-swipe.lua"
for helper in miclevel trackswipe; do
  remove_old_helper "$helper"
done
for f in "$here"/hammerspoon/*.lua; do link "hammerspoon/${f##*/}" "$HOME/.hammerspoon/${f##*/}"; done

[ -d "$backup" ] && echo "previous files kept in $backup"
[ -d /Applications/Hammerspoon.app ] || echo "note: Hammerspoon is not installed"
[ -x "$HOME/.local/bin/rift-cli" ] || echo "note: rift-cli is missing. Take it from the same rift-fork-arm64 artifact as your Rift.app (fork-build workflow) and put it at ~/.local/bin/rift-cli"
echo "done. Reload Hammerspoon to pick up script changes; Rift reloads its config by itself."
