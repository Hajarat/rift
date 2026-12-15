#!/bin/bash
# "The other screen" for Rift, however the screens are arranged (Rift itself only knows
# directions, numbers and UUIDs). With three or more screens it cycles through them.
#   other-screen.sh send   move the focused window to the other screen and follow it
#   other-screen.sh go     move focus to the other screen
R="$HOME/.local/bin/rift-cli"
other=$($R query displays | /usr/bin/jq -r '
  (map(.is_active_context) | index(true)) as $i
  | if length < 2 or $i == null then empty else .[($i + 1) % length].uuid end')
[ -n "$other" ] || exit 0   # only one screen
if [ "$1" = send ]; then
  $R execute display move-window --uuid "$other" || exit 1
  sleep 0.15
fi
$R execute display focus --uuid "$other"
[ "$1" = send ] && /usr/bin/open -g "hammerspoon://rift-fit"   # it can arrive too narrow, see ~/.hammerspoon/rift-fit.lua
exit 0
