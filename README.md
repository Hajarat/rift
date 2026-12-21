<!-- Modified in the Hajarat/rift fork, December 2026: three layouts (bsp, master_stack, scrolling) and a workspace floating flag, utility windows that float by themselves, and the overview. -->
<div align="center">

# rift
  <p>rift is a tiling window manager for macOS that focuses on performance and usability. </p>
  <img src="assets/demo.gif" alt="Rift demo" />

  <p>
    <a href="https://github.com/acsandmann/rift/actions/workflows/rust.yml">
      <img src="https://img.shields.io/github/actions/workflow/status/acsandmann/rift/rust.yml?style=flat-square" alt="Rust CI Status" />
    </a>
    <a href="https://github.com/acsandmann/rift/commits/main">
      <img src="https://img.shields.io/github/last-commit/acsandmann/rift?style=flat-square" alt="Last Commit" />
    </a>
    <a href="https://github.com/acsandmann/rift/issues">
      <img src="https://img.shields.io/github/issues/acsandmann/rift?style=flat-square" alt="Open Issues" />
    </a>
    <a href="https://github.com/acsandmann/rift/stargazers">
      <img src="https://img.shields.io/github/stars/acsandmann/rift?style=flat-square" alt="GitHub stars" />
    </a>
    <a href="https://matrix.to/#/%23rift:matrix.org">
      <img src="https://img.shields.io/matrix/rift%3Amatrix.org?style=flat-square" alt="Matrix" />
    </a>
  </p>
</div>

## features
- three layout styles
  - binary space partitioning (bspwm-like), the default
  - master-stack (dwm-like)
  - scrolling columns (niri-style)
- floating workspaces: one flag floats every window of a workspace, and turning it off tiles them again
- menubar icon that opens a menu for switching workspaces, changing layouts, and accessing quick rift controls <details> <summary><sup>click to see the menu bar icon</sup></summary><img src="assets/menu_menu.png" alt="Rift menu bar icon" /></details>
- save and restore layouts from the menu bar or CLI, with reusable layouts listed from a configurable folder <details> <summary><sup>click to see the menu</sup></summary><img src="assets/menu_layouts.png" alt="Rift menu for restoring layouts" /></details>
- utility windows float at their own size on a tiled workspace: fixed-size, settings and progress windows, and independently confirmed app installers in Finder. Finder must expose the mounted disk image root as its window URL and show icons for a running app bundle there and a symlink to /Applications. Without that evidence, including for an unopened app, ordinary placement applies. Use **Float this window** in Overview to float it manually
- a mission control overview with a preview of every window of every workspace, for switching and for dragging windows around; right-click a preview to float or tile that window, or save a rule <details><summary><sup>click to see mission control</sup></summary><img src="assets/mission_control_demo.gif" alt="Rift Mission Control view" /></details>
- focus follows the mouse with auto raise
<!-- - drag windows over one another to swap positions -->
- does **not** require disabling SIP
- handles native macOS tabs (in Finder, Terminal, etc.)
- performant animations <sup>(as seen in the [demo](#rift))</sup>
- trackpad gestures for switching workspaces<sup>(just like native macOS)</sup> and resizing/moving windows
- hot reloadable configuration
- mach port based IPC for communicating with rift from <a href="https://rift.software/ecosystem/plugins/">third-party programs</a> (sketchybar, etc)
- works with "Displays have separate Spaces" enabled (unlike all other major WMs)

## quick start
Get up and running via the docs:
<br>

[<kbd><br>config<br></kbd>][config_link]

[<kbd><br>quick start<br></kbd>][quick_start]
<br>

## community

Join [#rift:matrix.org](https://matrix.to/#/#rift:matrix.org) for discussion, support, and development.

## support

If rift is part of your daily workflow, consider [sponsoring its development](https://github.com/sponsors/acsandmann).

## motivation
Aerospace worked well for me, but I missed animations and the ability to use fullscreen on one display while working on the other. I also prefer leveraging private/undocumented APIs as they tend to be more reliable (due to the OS being built on them and all the public APIs) and performant.
<sup><sup>for more on why rift exists and what rift strives to do, see the [manifesto](manifesto.md)</sup></sup>

<!---------------------------------------------------------------------------->

[config_link]: https://rift.software/reference/configuration/
[quick_start]: https://rift.software/quick-start/
