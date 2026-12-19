# setup

The rest of the desktop that runs around this fork of Rift, kept here so it is versioned as one thing:
tiling, swipes and window keys. Fork-only; none of it goes upstream.

| Folder | What it is |
|---|---|
| `rift/` | Rift's config, and the scripts its shortcuts and the mouse buttons call |
| `hammerspoon/` | What Rift doesn't do yet. Each file's header says what it is for |

`./setup/install.sh` links these files into `~/.config` and `~/.hammerspoon` and builds the Swift helper.
Run it again after adding a file or changing a `.swift` file.

- The links make this checkout live: editing a file here changes the running desktop, and a branch without
  `setup/` breaks it. Keep the checkout that is installed on `main`, and work on other branches elsewhere.
- Rift itself is not installed from here. Take the app from the `fork-build` workflow.
- When a feature moves into Rift, remove its Hammerspoon script in the same change, or both will react.
  The border and the dictation glow have moved (Settings › Border and Settings › Dictation Glow), and so
  have opening apps on the focused screen and merging desktops when a screen is unplugged (both in
  Settings › General), and the “other screen” shortcuts (the `next` display). `install.sh` removes their
  old links when they point into this checkout.
- In macOS settings, three-finger trackpad swipes are off and double-clicking a title bar does nothing, so
  they don't compete with these.
