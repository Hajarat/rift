# setup

The rest of the desktop that runs around this fork of Rift, kept here so it is versioned as one thing:
tiling, the window border, the dictation glow, swipes and window keys. Fork-only; none of it goes upstream.

| Folder | What it is |
|---|---|
| `rift/` | Rift's config, and the scripts its shortcuts and the mouse buttons call |
| `hammerspoon/` | What Rift doesn't do yet. Each file's header says what it is for |
| `borders/` | Border colours and width. `dictation-glow.lua` uses the same colours |

`./setup/install.sh` links these files into `~/.config` and `~/.hammerspoon` and builds the two Swift helpers.
Run it again after adding a file or changing a `.swift` file.

- The links make this checkout live: editing a file here changes the running desktop, and a branch without
  `setup/` breaks it. Keep the checkout that is installed on `main`, and work on other branches elsewhere.
- Rift itself is not installed from here. Take the app from the `fork-build` workflow.
- When a feature moves into Rift, remove its Hammerspoon script in the same change, or both will react.
- In macOS settings, three-finger trackpad swipes are off and double-clicking a title bar does nothing, so
  they don't compete with these.
