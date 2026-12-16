#!/bin/bash
# Links this folder's files to where Rift and Hammerspoon look for them, and builds
# the two Swift helpers. Safe to run again. Anything in the way is moved to a backup folder.
# It does not install or restart any app.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
backup="$HOME/.local/state/rift-setup/backup-$(date +%Y%m%d-%H%M%S)"

link() { # link <file in setup/> <where the app looks>
  local from="$here/$1" to="$2"
  [ -f "$from" ] || { echo "missing $from" >&2; exit 1; }
  [ "$(readlink "$to" || true)" = "$from" ] && return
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

real_path() { # real_path <absolute path>: with every link and .. followed, even if the end no longer exists
  local rest="$1" at="" part to hops=0
  while [ -n "$rest" ]; do
    part="${rest%%/*}"
    case "$rest" in */*) rest="${rest#*/}" ;; *) rest="" ;; esac
    case "$part" in
      '' | .) ;;
      ..) at="${at%/*}" ;;
      *)
        if [ -L "$at/$part" ]; then
          hops=$((hops + 1))
          [ "$hops" -le 40 ] || return 1
          to=$(readlink "$at/$part")
          case "$to" in /*) at="" ;; esac
          rest="$to/$rest"
        else
          at="$at/$part"
        fi
        ;;
    esac
  done
  echo "$at"
}

in_this_repo() { # in_this_repo <absolute path>: compares folders, not names, so letter case and aliases don't matter
  local at
  at=$(real_path "$1") || return 1
  while [ -n "$at" ]; do
    [ "$at" -ef "$here/.." ] && return 0
    at="${at%/*}"
  done
  return 1
}

for f in config.toml mouse.sh other-screen.sh; do link "rift/$f" "$HOME/.config/rift/$f"; done
# Rift draws the border itself now. Remove the old link only if it is ours.
old="$HOME/.config/borders/bordersrc"
if [ -L "$old" ] && in_this_repo "$old"; then
  rm -f "$old"
  echo "removed old link $old"
fi
for f in "$here"/hammerspoon/*.lua; do link "hammerspoon/${f##*/}" "$HOME/.hammerspoon/${f##*/}"; done
for h in trackswipe miclevel; do
  link "hammerspoon/$h/$h.swift" "$HOME/.hammerspoon/$h/$h.swift"
  build "$h"
done

[ -d "$backup" ] && echo "previous files kept in $backup"
[ -d /Applications/Hammerspoon.app ] || echo "note: Hammerspoon is not installed"
[ -x "$HOME/.local/bin/rift-cli" ] || echo "note: rift-cli is missing. Take it from the same rift-fork-arm64 artifact as your Rift.app (fork-build workflow) and put it at ~/.local/bin/rift-cli"
echo "done. Reload Hammerspoon to pick up script changes; Rift reloads its config by itself."
