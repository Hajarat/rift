#!/bin/bash
# Mouse-button actions for Rift, called by LinearMouse.
# (Rift ignores synthetic key presses, so the mouse drives rift-cli directly.)
R="$HOME/.local/bin/rift-cli"
echo "$(date "+%F %T") $1" >> /tmp/rift-mouse.log
N=3   # workspaces per display
case "$1" in
  prev)     $R execute workspace prev ;;
  next)     $R execute workspace next ;;
  overview) $R execute mission-control show-all ;;
  carry-prev|carry-next)
    cur=$($R query workspaces | /usr/bin/python3 -c "import json,sys;print([w['index'] for w in json.load(sys.stdin) if w['is_focused']][0])")
    [ "$1" = carry-next ] && t=$(( (cur + 1) % N )) || t=$(( (cur + N - 1) % N ))
    $R execute workspace move-window "$t" --follow ;;
esac
