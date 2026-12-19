#!/bin/bash
# Links this folder's files to where Rift looks for them.
# Safe to run again. Anything in the way is moved to a backup folder.
# It does not install or restart any app.
set -euo pipefail
installer=$(perl -MCwd=abs_path -e 'print(abs_path(shift) // die $!)' -- "$0")
here=${installer%/*}
backup="$HOME/.local/state/rift-setup/backup-$(date +%Y%m%d-%H%M%S)-$$" # one per run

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

installed_from_here() { # installed_from_here <link> <former path under setup/>
  # The installer writes links as <setup folder>/<path>, so the first hop that ends in <path> names
  # the folder that installed it. Only that folder is compared: another setup whose files happen to
  # lead here, or whose folders are reached from here, keeps its own links.
  perl -e '
    my ($link, $rel, $setup) = @ARGV;
    my @here = stat $setup or exit 1;
    for (1 .. 40) {
      my $to = readlink($link) // exit 1;
      $to = ($link =~ s{[^/]*\z}{}r) . $to unless $to =~ m{^/};
      if ($to =~ s{/\Q$rel\E\z}{}) {
        my @there = stat $to or exit 1;
        exit($here[0] == $there[0] && $here[1] == $there[1] ? 0 : 1);
      }
      $link = $to;
    }
    exit 1;
  ' -- "$1" "$2" "$here"
}

remove_old_link() { # remove_old_link <installed link> <former path under setup/>
  if [ -L "$1" ] && installed_from_here "$1" "$2"; then
    rm -f "$1"
    echo "removed old link $1"
  fi
}

is_stamp() { [ -f "$1" ] && [ ! -L "$1" ] && grep -Eq '^[0-9a-f]{64}$' "$1"; }

built_with_stamp() { # built_with_stamp <binary> <stamp>
  # The old installer put the binary in place and wrote the stamp straight after. Replacing or editing
  # the binary moves its change time past the stamp, also with cp -p, mv or touch, which keep or set
  # only the modification time. A stamp touched later no longer follows the binary closely.
  perl -MTime::HiRes=lstat -e '
    my @bin = lstat $ARGV[0] or exit 1;
    -f _ or exit 1;
    my @stamp = lstat $ARGV[1] or exit 1;
    my $gap = $stamp[9] - $bin[10];
    exit($gap >= 0 && $gap <= 5 ? 0 : 1);
  ' -- "$1" "$2"
}

remove_old_helper() { # remove_old_helper <miclevel|trackswipe>
  local dir="$HOME/.hammerspoon/$1" rel="hammerspoon/$1"
  local link="$dir/$1.swift" bin="$dir/$1" stamp="$dir/.built-from"
  [ -L "$link" ] && installed_from_here "$link" "$rel/$1.swift" || return 0
  if [ -L "$dir" ]; then
    echo "kept $dir: it is a link to another folder. Delete the old helper there yourself if you don't need it"
    return
  fi
  if is_stamp "$stamp" && built_with_stamp "$bin" "$stamp"; then
    mkdir -p "$backup/$rel"
    mv "$bin" "$backup/$rel/"
  fi
  # Also reached when an earlier run stopped right after moving the binary.
  if is_stamp "$stamp" && [ ! -e "$bin" ] && [ ! -L "$bin" ]; then
    mkdir -p "$backup/$rel"
    mv "$stamp" "$backup/$rel/"
  fi
  # The link is what proves the rest is ours, so it goes last.
  rm -f "$link"
  if rmdir "$dir" 2>/dev/null; then
    echo "removed old helper $dir"
  else
    echo "kept $dir: it holds files this script can't tell it made. Delete them yourself if you don't need them"
  fi
}

link "rift/config.toml" "$HOME/.config/rift/config.toml"
# Rift does all of these jobs itself now.
# Remove each old link and built helper only when this checkout put it there.
remove_old_link "$HOME/.config/borders/bordersrc" "borders/bordersrc"
remove_old_link "$HOME/.config/rift/mouse.sh" "rift/mouse.sh"
remove_old_link "$HOME/.config/rift/other-screen.sh" "rift/other-screen.sh"
remove_old_link "$HOME/.hammerspoon/dictation-glow.lua" "hammerspoon/dictation-glow.lua"
remove_old_link "$HOME/.hammerspoon/trackpad-swipe.lua" "hammerspoon/trackpad-swipe.lua"
remove_old_link "$HOME/.hammerspoon/open-here.lua" "hammerspoon/open-here.lua"
remove_old_link "$HOME/.hammerspoon/rift-fit.lua" "hammerspoon/rift-fit.lua"
remove_old_link "$HOME/.hammerspoon/desktop-merge.lua" "hammerspoon/desktop-merge.lua"
remove_old_link "$HOME/.hammerspoon/init.lua" "hammerspoon/init.lua"
remove_old_helper miclevel
remove_old_helper trackswipe

[ -d "$backup" ] && echo "previous files kept in $backup"
[ -x "$HOME/.local/bin/rift-cli" ] || echo "note: rift-cli is missing. Take it from the same rift-fork-arm64 artifact as your Rift.app (fork-build workflow) and put it at ~/.local/bin/rift-cli"
echo "done. Rift reloads its config by itself."
