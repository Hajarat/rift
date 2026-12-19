# setup

The rest of the desktop that runs around this fork of Rift, kept here so it is versioned as one thing:
tiling, swipes and window keys. Fork-only; none of it goes upstream.

| Folder | What it is |
|---|---|
| `rift/` | Rift's config, and the remaining display-switching script its shortcuts call |
| `hammerspoon/` | What Rift doesn't do yet. Each file's header says what it is for |

`./setup/install.sh` links these files into `~/.config` and `~/.hammerspoon`.
Run it again after adding or removing a file.

- The links make this checkout live: editing a file here changes the running desktop, and a branch without
  `setup/` breaks it. Keep the checkout that is installed on `main`, and work on other branches elsewhere.
- Rift itself is not installed from here. Take the app from the `fork-build` workflow.
- When a feature moves into Rift, remove its Hammerspoon script in the same change, or both will react.
  The border, dictation glow, overview swipes, mouse buttons, window keys and title-bar double-click
  have moved into Rift, and `install.sh` removes the links and helpers this checkout installed for them.
  A built helper goes to the backup folder. One that was replaced since stays where it is.
- In macOS settings, three-finger trackpad swipes are off and double-clicking a title bar does nothing, so
  they don't compete with these.
