# setup

The desktop configuration for this fork of Rift, kept here so it is versioned alongside the app.
Fork-only; none of it goes upstream.

| Folder | What it is |
|---|---|
| `rift/` | Rift's config |

`./setup/install.sh` links `rift/config.toml` into `~/.config/rift/`.
Run it again after updating to clean up links and helpers from earlier scripts.

- The link makes this checkout live: editing `rift/config.toml` here changes the running desktop, and a
  branch without `setup/` breaks it. Keep the checkout that is installed on `main`, and work on other
  branches elsewhere.
- Rift itself is not installed from here. Take the app from the `fork-build` workflow.
- All of the former border, dictation glow, placement, desktop-merge, overview swipe, mouse button,
  window key, and title-bar double-click scripts have moved into Rift. `install.sh` removes the old
  links and helpers this checkout installed for them; a built helper goes to the backup folder, and
  one that was replaced since stays where it is.
- In macOS settings, three-finger trackpad swipes are off and double-clicking a title bar does nothing, so
  they don't compete with these.
