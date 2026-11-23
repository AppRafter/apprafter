# AppRafter Desktop

AppRafter Desktop is the graphical twin of the `apprafter` CLI, for Linux, macOS and Windows
([ADR 0067](../docs/adr/0067-desktop-app-and-apprafter-core.md)).

It is not released yet. There is no signed installer and no automatic update: you build the
app from this repository, on Linux install a test package that CI builds, and on macOS and
Windows request an unsigned installed candidate from a manual CI dispatch (see those
sections).

What works today:

- The window and its settings.
- The app lock. With **Require unlock** on in Settings, the app locks on **Lock now** and,
  as you choose, when it starts, when the computer sleeps or locks, or after a time without
  use. It unlocks only after the operating system's own sign-in confirms that you are the
  person signed in to this computer.
- If nothing on the computer can confirm you, the lock stays off and a banner says so.
- The Targets page: the target store the CLI uses, every target with its provider, region,
  server type and tier, the CLI default marked, and targets whose `config.yaml` cannot be read
  shown with the reason. Each target opens in its own tab, and **Make default for the CLI** makes
  it the CLI default. A target whose `config.yaml` cannot be read cannot be opened, but its card
  can remove it, with the same confirmation as the Target screen.
- The Target screen: what `apprafter target show` prints for the tab's target, and these
  changes to it:
  - Rename it. Its config, credentials and local state move to the new name, and the tab
    follows.
  - Renew its API token. The app checks the new token with the provider before it saves it.
  - Change its SSH key, picked from the public keys in `~/.ssh` or given as a full path (or one
    that starts with `~/`). Only the key changes: the app does not ask for the API token and
    leaves it as it is.
  - Make it the CLI default.
  - Remove it from this computer. You type the target's name, then the operating system
    confirms that it is you. Nothing changes at the provider: a server keeps running. Where
    nothing on the computer can confirm you, the app cannot remove a target;
    `apprafter target remove <name>` in a terminal still can.

  The Targets page reads only each target's `config.yaml`, so a target whose
  `credentials.yaml` cannot be read has an ordinary card and opens here. The screen says why it
  cannot show the target, and its Danger zone can still remove it. Until the file is fixed, the
  target cannot be made the CLI default. When a target's files cannot be read, the confirmation
  names the file. If the target's local state records a server, it also says that the app can
  neither check nor destroy that server.

  The Machine row shows the server type the target is set to. For a target with a server it
  also names the server and gives the CLI commands that move it to another machine.

Each target tab also shows three read-only cluster screens — **Overview**, **Nodes** and
**Platform** — fed by the same live reads as the CLI's status, top and platform output, with
the Live/Paused switch, manual refresh and the last-successful-read age in the tab's header.
The remaining cluster screens are not connected yet.

Node inspection connects over SSH with the target's own key: the private half of the SSH
key configured on the target — the file `apprafter target show` displays — resolved from
the conventional pair (the same name without `.pub`, in the same directory). A target that
names no key uses Desktop's default (`~/.ssh/id_ed25519`). When the pair cannot be resolved
safely — the private half missing, encrypted (Desktop never asks for a passphrase), not
matching the configured public key or carrying none of its own to prove the match, or the
configured path not a conventional `*.pub` name —
the inspection refuses with the reason and tries no other key. As before, Desktop's SSH reads
no `~/.ssh/config`, uses no agent, and accepts only host keys already recorded for the target.

## Get the source

Clone the whole repository. `desktop/` does not build on its own: it uses the CLI's crates in
`cli/`, and its build runs `scripts/cue` against the CUE module at the repository root.

```sh
git clone https://github.com/AppRafter/apprafter
cd apprafter
```

The first build downloads Rust crates and npm packages, so it needs network access.

## Build requirements (every OS)

- **Rust** through [rustup](https://rustup.rs). `desktop/rust-toolchain.toml` selects
  Rust 1.98, and rustup installs it on the first build.
- **bun 1.4.x** from [bun.sh](https://bun.sh), or through [mise](https://mise.jdx.dev)
  (`mise install` at the repository root; `mise.toml` pins it). bun 1.3 cannot read
  `desktop/bun.lock`.
- **cue v0.17.1**, which the build runs. `scripts/cue` uses `$CUE` or `$CUE_BIN` when one is
  set, then a `cue` on `PATH` that reports exactly v0.17.1, then `nix run .#cue` (x86_64 Linux
  only), and as a last resort any other `cue` on `PATH`, with only a warning.
  Without Nix, install that version from its
  [release page](https://github.com/cue-lang/cue/releases/tag/v0.17.1). On Linux, with `curl`:

  ```sh
  mkdir -p ~/.local/bin
  curl -fsSL https://github.com/cue-lang/cue/releases/download/v0.17.1/cue_v0.17.1_linux_amd64.tar.gz \
    | tar -xz -C ~/.local/bin cue
  ```

  Make sure `~/.local/bin` is on your `PATH`. If another `cue` comes first, set
  `CUE_BIN=~/.local/bin/cue`.

Always build through `bun run tauri …`. A plain `cargo build` makes a development binary that
expects the Vite dev server on `localhost:1420`.

## Linux

What is tested: CI builds the app on Ubuntu 24.04 (x86_64) and installs its packages into
Debian 13 and Fedora 44 containers. The polkit and PAM sign-in is tested in Debian 13
containers. Builds on Debian, Fedora or Arch, and on other architectures, are not tested.

### System packages

Debian and Ubuntu:

```sh
sudo apt-get install build-essential pkg-config file libwebkit2gtk-4.1-dev librsvg2-dev libpam0g-dev
```

Fedora:

```sh
sudo dnf group install c-development && sudo dnf install pkgconf-pkg-config file webkit2gtk4.1-devel librsvg2-devel pam-devel
```

Arch:

```sh
sudo pacman -S --needed base-devel webkit2gtk-4.1 librsvg pam
```

NixOS: see [NixOS](#nixos).

### Install from a package (Debian, Ubuntu, Fedora)

Build the package from `desktop/`:

```sh
cd desktop
bun install --frozen-lockfile
bun run tauri build --bundles deb    # or --bundles rpm; --bundles deb,rpm builds both
```

The packages are `desktop/target/release/bundle/deb/apprafter-desktop_0.1.0_amd64.deb` and
`desktop/target/release/bundle/rpm/apprafter-desktop-0.1.0-1.x86_64.rpm`. CI builds both on
Ubuntu.

Install one, still in `desktop/`:

```sh
sudo apt install ./target/release/bundle/deb/apprafter-desktop_*_amd64.deb   # Debian, Ubuntu
sudo dnf install ./target/release/bundle/rpm/apprafter-desktop-*.x86_64.rpm  # Fedora
```

dnf warns that it skipped OpenPGP checks for 1 package from repository `@commandline`, its name
for a package file given on the command line. That is expected for a package you built. Start
the app from your applications menu (**AppRafter**) or with `apprafter-desktop`.

Every build has version 0.1.0, so installing a newer build the same way can keep the installed
one: dnf always keeps it, and apt keeps it when the package's metadata, such as its installed
size, has not changed. To update, build again and reinstall:

```sh
sudo apt install --reinstall ./target/release/bundle/deb/apprafter-desktop_*_amd64.deb   # Debian, Ubuntu
sudo dnf reinstall ./target/release/bundle/rpm/apprafter-desktop-*.x86_64.rpm            # Fedora
```

The package installs:

| Path | What it is |
| --- | --- |
| `/usr/bin/apprafter-desktop` | The app. |
| `/usr/share/applications/apprafter-desktop.desktop` | The launcher: **AppRafter** in your applications menu. |
| `/usr/share/icons/hicolor/` | The app's icons. |
| `/usr/share/polkit-1/actions/dev.apprafter.desktop.policy` | The polkit policy, owned by root and readable by everyone. |

It depends on WebKitGTK, GTK and the PAM library, and recommends the polkit daemon (`polkitd`
on Debian and Ubuntu, `polkit` on Fedora), which apt and dnf install by default. polkit reads
the new policy by itself. To check that it did:

```sh
pkaction --action-id dev.apprafter.desktop.unlock --verbose   # the "implicit active" line says auth_self
```

On Linux the package, its binary, launcher and icons are named `apprafter-desktop`, after the
binary. The polkit policy keeps the app's identifier, `dev.apprafter.desktop`.

Build a package on a distribution no newer than the one you install it on: the app needs the
glibc it was built against, or a newer one. Never build packages on NixOS. A binary built there
uses the `/nix/store` loader and does not start on other distributions.

#### Packages from CI

Each run of the `test` workflow that touches `desktop/` builds both packages on Ubuntu 24.04,
in the job **desktop Linux packages (deb, rpm)**. The job installs each package into a fresh
Debian 13 or Fedora 44 container, and checks that `pkaction` shows both actions, that `ldd`
resolves every library, and that the binary loads: it starts far enough to refuse an empty
`APPRAFTER_DESKTOP_DATA_DIR`, before it opens any window. Only if every check passes does it
upload the packages, as the artefact `apprafter-desktop-linux-packages`, kept for 30 days.

Download the artefact from the run's summary page on GitHub (this needs a GitHub account with
access to the repository) and unzip it. It holds `deb/apprafter-desktop_0.1.0_amd64.deb` and
`rpm/apprafter-desktop-0.1.0-1.x86_64.rpm`. Use a run on commit 55ce0d72 or later: older
artefacts hold the package under an earlier name, `app-rafter`. In the directory you unzipped
it into:

```sh
sudo apt install ./deb/apprafter-desktop_0.1.0_amd64.deb     # Debian, Ubuntu
sudo dnf install ./rpm/apprafter-desktop-0.1.0-1.x86_64.rpm  # Fedora
```

These are unsigned test builds, and nothing updates them. Every one has version 0.1.0, so to
update, download a newer artefact and reinstall:

```sh
sudo apt install --reinstall ./deb/apprafter-desktop_0.1.0_amd64.deb   # Debian, Ubuntu
sudo dnf reinstall ./rpm/apprafter-desktop-0.1.0-1.x86_64.rpm          # Fedora
```

They are built against Ubuntu 24.04's glibc (2.39), so they need a distribution at least that
new.

### Other distributions

Build the app without packages, then install the binary and the polkit policy by hand:

```sh
cd desktop
bun install --frozen-lockfile
bun run tauri build --no-bundle
install -Dm755 target/release/apprafter-desktop ~/.local/bin/apprafter-desktop
sudo install -Dm644 packaging/linux/dev.apprafter.desktop.policy \
  /usr/share/polkit-1/actions/dev.apprafter.desktop.policy
```

- Keep `--no-bundle`. Without it the build also makes the deb, the rpm and an AppImage.
- The binary is `desktop/target/release/apprafter-desktop`, unless `CARGO_TARGET_DIR` or a
  Cargo config sets another target directory.
- Copy the policy file; do not symlink it. polkit runs as its own user and cannot read files in
  your home directory. It notices the new file by itself; check it with `pkaction` as above.
- No launcher is installed. Start the app from a terminal with `apprafter-desktop`
  (`~/.local/bin` must be on your `PATH`). On Wayland its window then shows a generic icon.
  [A launcher and the window icon](#a-launcher-and-the-window-icon) adds both: run its step
  from the repository root, with `Exec=$HOME/.local/bin/apprafter-desktop` in place of its
  `Exec` line.
- To update, pull the repository, build again and repeat the install step.

### NixOS

Build and run the app inside the repository's dev shell, `nix develop .#desktop`. It needs
flakes enabled and exists for x86_64-linux only. It provides WebKitGTK, GTK, PAM, `pkg-config`
and cue v0.17.1. It does not provide Rust or bun:

- Rust: install nixpkgs' `rustup`, which patches the toolchains it downloads so they run on
  NixOS.
- bun 1.4.x: the flake's nixpkgs has bun 1.3, which cannot read `bun.lock`. Use the `bun` of a
  newer nixpkgs, or the binary from bun.sh with `programs.nix-ld.enable = true;`.

From the repository root:

```sh
nix develop .#desktop --command bash -c 'cd desktop && bun install --frozen-lockfile && bun run tauri build --no-bundle'
nix develop .#desktop --command ./desktop/target/release/apprafter-desktop
```

Start it through the dev shell, which provides its libraries, GIO modules and GSettings
schemas. Started any other way, it may stop with `error while loading shared libraries`.

Use the release build above for your own targets. The Nix shell supplies the libraries; the
**build profile** controls live reads. `just desktop-dev`, `--debug` builds and builds with the
`test-build` feature allow cluster reads and notification checks only for target stores inside
`APPRAFTER_SANDBOX`. If it is unset, those builds show “Live reads are off in this build”
before contacting a cluster. An ordinary release build needs no sandbox variable.

#### A launcher and the window icon

Nothing above installs a launcher. On Wayland the window and its taskbar entry then show a
generic icon: a Wayland desktop finds a window's icon through the launcher whose file name is
the window's app ID, and the app's ID is its binary's name, `apprafter-desktop`. Under X11 the
window carries its own icon. To add a launcher and the icon, run this from the repository root
after the build:

```sh
install -Dm644 desktop/src-tauri/icons/32x32.png ~/.local/share/icons/hicolor/32x32/apps/apprafter-desktop.png
install -Dm644 desktop/src-tauri/icons/128x128.png ~/.local/share/icons/hicolor/128x128/apps/apprafter-desktop.png
install -Dm644 desktop/src-tauri/icons/128x128@2x.png ~/.local/share/icons/hicolor/256x256/apps/apprafter-desktop.png
mkdir -p ~/.local/share/applications
cat > ~/.local/share/applications/apprafter-desktop.desktop <<EOF
[Desktop Entry]
Type=Application
Name=AppRafter
Exec=nix develop "$PWD#desktop" --command "$PWD/desktop/target/release/apprafter-desktop"
Icon=apprafter-desktop
StartupWMClass=apprafter-desktop
Categories=Development;
Terminal=false
EOF
```

- Keep the file name `apprafter-desktop.desktop`: the desktop finds the icon by it. The
  packages install a launcher of the same name.
- The launcher holds the repository's path, which `$PWD` fills in. If you move the repository,
  run the step again.
- **AppRafter** then appears in your applications menu and starts the app through the dev
  shell. A window opened after the step shows the app's icon; quit and start again an app that
  was already running.

#### The polkit policy on NixOS

polkit on NixOS does not read `/usr/share/polkit-1/actions`. Install the policy through your
system configuration instead. Copy `desktop/packaging/linux/dev.apprafter.desktop.policy` next
to your `configuration.nix` (in a flake-based configuration, also `git add` it), then add:

```nix
{ pkgs, ... }:
{
  security.polkit.enable = true;
  environment.systemPackages = [
    (pkgs.writeTextDir "share/polkit-1/actions/dev.apprafter.desktop.policy"
      (builtins.readFile ./dev.apprafter.desktop.policy))
  ];
}
```

Run `sudo nixos-rebuild switch`, which restarts polkit for you. Check with
`pkaction --action-id dev.apprafter.desktop.unlock --verbose`.

To try the policy until the next reboot, without a rebuild:

```sh
sudo install -Dm644 desktop/packaging/linux/dev.apprafter.desktop.policy /run/polkit-1/actions/dev.apprafter.desktop.policy
sudo systemctl reload polkit
```

Without the policy the app still works: its password field is checked through the `login` PAM
service.

### How the app confirms it is you

- With the policy installed, unlocking opens the system's polkit dialog, as long as a polkit
  authentication agent runs in your session. GNOME and KDE Plasma start one. On a window
  manager such as sway, Hyprland or i3, start one yourself, for example `hyprpolkitagent` or
  the one from `polkit-gnome`. With the shipped policy, the dialog asks for your own password,
  not an administrator's, and polkit keeps no grant for later. A polkit rule set by your
  administrator can change either.
- Otherwise the lock screen shows its own **System password** field, which PAM checks: without
  the policy, without polkitd, without an agent, outside an active local session (over SSH, for
  example), or when polkit would let the app through without asking (a polkit rule, or the app
  running as root). PAM uses the first of `common-auth`, `system-auth` and `login` that it
  finds in `/etc/pam.d` or `/usr/lib/pam.d`.
- Neither appears, and the lock stays off, when an administrator's polkit rule refuses the app
  in your active local session, or when the app would show the field but PAM finds no service
  to check it with or no account for the user running the app.
- Run the app as your own user, never with `sudo`: the password field checks the account that
  runs the app.

[Sign-in messages](#sign-in-messages) explains what the lock screen can say.

### Uninstall

Installed from a package:

```sh
sudo apt remove apprafter-desktop    # Debian, Ubuntu
sudo dnf remove apprafter-desktop    # Fedora
```

Installed by hand:

```sh
rm ~/.local/bin/apprafter-desktop
sudo rm /usr/share/polkit-1/actions/dev.apprafter.desktop.policy
```

If you added the launcher:

```sh
rm ~/.local/share/applications/apprafter-desktop.desktop
rm ~/.local/share/icons/hicolor/*/apps/apprafter-desktop.png
```

On NixOS, remove the policy from your configuration and rebuild, and remove the launcher as
above.

Uninstalling keeps the app's settings and logs. To remove them too:

```sh
rm -r ~/.config/dev.apprafter.desktop ~/.local/share/dev.apprafter.desktop
```

Do not delete `~/.config/apprafter`. It belongs to the `apprafter` CLI, whose target store the
app shares.

### Troubleshooting

- **A blank or white window, flicker, a crash on resize, or
  `Gdk-Message: Error 71 (Protocol error) dispatching to Wayland display`.** These are
  WebKitGTK graphics problems, most often on NVIDIA.
  - When the NVIDIA driver is loaded and the window opens on Wayland, the app turns
    WebKitGTK's DMA-BUF renderer off by itself: that renderer is what closes the window with
    `Error 71` there. At start, before it opens anything, the app restarts itself once with
    `WEBKIT_DISABLE_DMABUF_RENDERER=1`, and with `APPRAFTER_DESKTOP_DMABUF_RESTARTED` set to
    its process ID to mark the restart. Its log then has a `WebKitGTK's DMA-BUF renderer is
    off` line. It does this whenever the NVIDIA driver is loaded, also on a laptop whose screen
    another graphics chip drives.
  - Programs the app starts after that restart, such as a browser that opening a link starts,
    inherit `WEBKIT_DISABLE_DMABUF_RENDERER=1`, so a WebKitGTK program among them runs with
    that renderer off too. An AppRafter started from one of them takes the inherited value as
    one you set: its log says `WEBKIT_DISABLE_DMABUF_RENDERER="1" is set`.
  - Started through the dynamic loader (`/lib64/ld-linux-x86-64.so.2 apprafter-desktop`, as
    some repackaged AppImages do), the app cannot restart itself. Its log then has a warning
    that it `could not restart itself`; start it with `WEBKIT_DISABLE_DMABUF_RENDERER=1`.
  - To keep the renderer on, start the app with `WEBKIT_DISABLE_DMABUF_RENDERER=0`. The app
    never changes a value you set yourself, whatever it is.
  - Tauri's [Linux graphics notes](https://tauri.app/develop/debug/linux-graphics/) give more
    workarounds to try in order: the kernel parameter `nvidia_drm.modeset=1` (NVIDIA drivers
    older than 545), then `__NV_DISABLE_EXPLICIT_SYNC=1` and
    `WEBKIT_DISABLE_COMPOSITING_MODE=1`. Set a variable for one start, for example
    `WEBKIT_DISABLE_COMPOSITING_MODE=1 apprafter-desktop`. These have not been tested with
    this app.
- **Theme set to System, but the app does not follow the desktop's light or dark mode.** On
  Linux the app reads the desktop's colour scheme from the XDG desktop portal
  (`org.freedesktop.portal.Desktop`) at start, again whenever a portal starts after it, and
  follows each change the portal announces. A portal older than 1.17.1 is read through its
  older `Read` method. Without a portal, or when the portal has no preference, the app uses
  `gtk-application-prefer-dark-theme` from your GTK settings (`~/.config/gtk-3.0/settings.ini`)
  as it was when the app started, and light without that. A portal that is running but does
  not answer within 3 seconds counts as none until the scheme changes or the portal restarts.
  The log says what the app found:
  - A `the XDG desktop portal's colour scheme` line, at start and each time a portal starts:
    `color_scheme=Some(1)` is dark, `Some(2)` light, `Some(0)` no preference, and `None` no
    answer. When the portal answered with an error or not in time, the line before it,
    `the XDG desktop portal did not say the colour scheme: …`, says which.
  - A `the desktop's colour scheme cannot be followed (…)` line instead when the app could not
    reach the session bus or subscribe on it, for example when `DBUS_SESSION_BUS_ADDRESS` names
    a bus that is gone.
- **Launching the app again opens a second app instead of bringing the first to the front.**
  On Linux the app keeps that lock as a name on the session bus. When it cannot use the bus,
  it starts without the lock, and its log has a `single-instance is off` warning that says
  why. This happens when `DBUS_SESSION_BUS_ADDRESS` is set but empty or is not a D-Bus address,
  when no bus is at that address, or when the bus does not answer within 2 seconds. Start the
  app from your desktop session, or with `DBUS_SESSION_BUS_ADDRESS` unset, so the bus at
  `$XDG_RUNTIME_DIR/bus` is used.
- **Only the password field, never the system dialog.** Check that the policy is installed
  (`pkaction`, as above), that polkitd is installed and running, that a polkit agent runs in
  your session, and that you run the app as yourself (not with `sudo`) in a local desktop
  session (not over SSH). If you started the agent while the app showed the password field,
  the dialog comes back the next time the app locks.
- **Nothing in the terminal.** A release build writes its own log lines only to its log file;
  see [Files and logs](#files-and-logs). Only a failure to start or to open the log, a crash,
  and GTK's and WebKitGTK's own messages reach the terminal.
- **Anything else.** Attach that day's log file when you report it.

## macOS

Besides the [build requirements](#build-requirements-every-os), you need macOS 13 or later and
the Xcode Command Line Tools (`xcode-select --install`). Put `cue` v0.17.1 on your `PATH`
(`cue_v0.17.1_darwin_arm64.tar.gz` on Apple silicon, `cue_v0.17.1_darwin_amd64.tar.gz` on
Intel), or set `CUE_BIN`.

```sh
cd desktop
bun install --frozen-lockfile
bun run tauri build --no-bundle
./target/release/apprafter-desktop
```

The app unlocks with Touch ID or your Mac password. CI builds and tests this bare binary on
macOS, and builds the installed candidate on demand —
[the same bundle from CI](#the-same-bundle-from-ci) below.

The menu-bar item and Dock badge use the same approval count. For example,
`1?` means one known pending approval and at least one target whose count is
unknown. A paused protected store shows no numeric label. The count updates
have been tested with fixtures and the tray adapter has been type-checked for
Apple silicon. Its appearance on a Mac still needs a desktop-session check.

### An installed candidate: AppRafter.app

The bare binary above is the quick build, and where installed identity does not matter that
is enough. On macOS only the AppRafter **application bundle** can send approval
notifications: a bare binary has no notification identity of its own, and a development run
delivers under Terminal's identity. For the notification walk, use the bundle instead.

Build it locally:

```sh
cd desktop
bun install --frozen-lockfile
bun run tauri build --bundles app
open target/release/bundle/macos/AppRafter.app
```

This is a normal release build (never `--debug`, never the `test-build` feature), packed as
`desktop/target/release/bundle/macos/AppRafter.app`. Its identity is the bundle's:
`defaults read AppRafter.app/Contents/Info.plist CFBundleIdentifier` must print
`dev.apprafter.desktop`. The bundle is unsigned — no Developer ID, no notarization — so
Gatekeeper steps in front of a downloaded copy. For a bundle you built yourself, or
downloaded from this repository's own CI runs, `xattr -dr com.apple.quarantine
AppRafter.app` (or right-click → **Open** on first launch) clears it. Do not do this for a
bundle from anywhere else.

### The same bundle from CI

On GitHub, open Actions › **test** › **Run workflow**, choose the branch or tag whose tests
are green, tick **Build the unsigned installed-identity desktop packages (macOS .app tar,
Windows NSIS)** — the `walk_packages` input — and run. Nothing else in the workflow runs:
this input is off by default, and a run without it skips packaging, as do every PR and
push. The macOS leg uploads the artefact `apprafter-desktop-walk-macos-latest`: the whole
`.app` inside a single `tar.gz` (tar keeps the symlinks, the executable bit and the bundle
layout that a zip would destroy), plus `manifest.txt` and `SHA256SUMS`.

`manifest.txt` is the provenance record: `commit=` is the exact source commit the run
checked out, `os=` the build OS, `artifact=` the file name, `sha256=` its checksum. To
check a downloaded artefact, unzip it and run from inside the folder:

```sh
cat manifest.txt                  # read the commit and the expected sha256 here
shasum -a 256 -c SHA256SUMS       # must say OK
tar -xzf apprafter-desktop-walk-macos-<commit>.tar.gz
```

The commit in `manifest.txt` is the commit of the run you picked — check it against the
commit you tested. These are unsigned test candidates built on demand, not releases:
nothing publishes or updates them. The packaging job itself has never been dispatched yet —
its first real run is the pending macOS platform check — and the notification, permission
and tray behaviour of an installed build still needs a desktop-session observation on a
Mac.

## Windows

Besides the [build requirements](#build-requirements-every-os), you need:

- Visual Studio Build Tools with the **Desktop development with C++** workload.
- rustup with `x86_64-pc-windows-msvc` as its default host triple, which is rustup-init's
  default on Windows (`winget install --id Rustlang.Rustup`).
- WebView2, which Windows 11 includes (and Windows 10 from version 1803).
- `cue.exe` v0.17.1 (`cue_v0.17.1_windows_amd64.zip`) on your `PATH`. On Windows the build
  cannot run `scripts/cue` and uses the `cue` on `PATH`, so `CUE_BIN` has no effect.

To build and start a release build in Git Bash:

```sh
cd desktop
bun install --frozen-lockfile
bun run tauri build --no-bundle
./target/release/apprafter-desktop.exe
```

The app unlocks with Windows Hello, or with your Windows password when Hello is not set up or
**Prefer biometrics** is off. Hello's prompt needs Windows 11; on older Windows the password
dialog stands in. CI tests the app on Windows and builds it there in Git Bash, as a debug
build (`bun run tauri build --debug --no-bundle`) that it does not start. For an installed
build, see [An installed candidate: the NSIS installer](#an-installed-candidate-the-nsis-installer).

On Windows the approval count belongs to the notification-area icon. There is
no taskbar overlay. The tray adapter has been type-checked for Windows; its
appearance and interaction in a Windows session have not yet been verified.

### An installed candidate: the NSIS installer

The bare `target/release/apprafter-desktop.exe` above is the quick build, and where
installed identity does not matter that is enough. On Windows a copied exe is not an
installed app: the notification sender verifies the app through the Start-menu shortcut
(`AppRafter.lnk`) that only an installation creates, so a copied binary reports
"the installation could not be verified" instead of sending. For the notification walk,
install from the NSIS installer instead.

Build it locally:

```sh
cd desktop
bun install --frozen-lockfile
bun run tauri build --bundles nsis
```

This is a normal release build (never `--debug`, never the `test-build` feature), and the
installer is `desktop/target/release/bundle/nsis/AppRafter_0.1.0_x64-setup.exe`. Run it on
the machine that will run the app: it installs for the current user and creates the
Start-menu shortcut the notification identity needs. It is unsigned, so SmartScreen shows
"Windows protected your PC". For an installer you built yourself, or downloaded from this
repository's own CI runs, **More info** → **Run anyway** is the expected path. Do not do
this for an installer from anywhere else.

### The same installer from CI

The same dispatch as for macOS — Actions › **test** › **Run workflow** on the tested
commit with the `walk_packages` input ticked
([the steps](#the-same-bundle-from-ci) are under the macOS section). The Windows leg
uploads the artefact `apprafter-desktop-walk-windows-latest`: the NSIS installer itself —
never the bare exe from `target/release` — plus `manifest.txt` and `SHA256SUMS`. As on
macOS, `manifest.txt` records the exact source commit (`commit=`), the OS, the file name
and the sha256; check the download from inside the folder it unzipped into:

```sh
cat manifest.txt                # read the commit and the expected sha256 here
sha256sum -c SHA256SUMS         # Git Bash; must say OK
```

The same caveats, one platform over: unsigned test candidates built on demand, not
releases — nothing publishes or updates them, and the packaging job has never been
dispatched yet. What an installed Windows build actually displays — banners and their
clicks — still needs an owner-side run, as does the tray's appearance and interaction in a
Windows session.

## Trying it without your own targets

Point the app at a scratch target store and data directory. A new store is empty, so add a
target to it with the CLI first:

```sh
export APPRAFTER_CONFIG_DIR=$(mktemp -d)
apprafter target add lab --provider hetzner-cloud --region nbg1 --tier solo \
  --token <token> --no-ping --no-interactive
APPRAFTER_DESKTOP_DATA_DIR=$(mktemp -d) just desktop-dev
```

`APPRAFTER_CONFIG_DIR` is the target store, for the CLI and the app alike;
`APPRAFTER_DESKTOP_DATA_DIR` holds the app's own settings and logs. With `--no-ping` the CLI
stores the token without checking it with the provider. A `HCLOUD_TOKEN` exported for the CLI
has no effect on the app: [Files and logs](#files-and-logs) lists what the app reads from its
environment.

To see the interface in a browser with made-up targets (`prod-eu`, `staging`, `lab`, and
`broken`, whose files cannot be read) and no Rust build, use the browser preview under
[Development and tests](#development-and-tests).

## Sign-in messages

What the lock screen, and the confirmation of an operation, can say when the system does not
confirm you:

| Message | What it means | What to do |
| --- | --- | --- |
| The system could not show its password prompt. | Linux: no polkit authentication agent runs in your session. | Use the **System password** field that appears, or start an agent. |
| Use your system password here instead. | Linux: polkit refused because the app is not in an active local session, for example over SSH. | Type your password in the **System password** field, which takes over. |
| This computer's settings do not allow AppRafter to ask for your password here. | An administrator's rule refuses the app here: a polkit rule on Linux, a restriction on the account on Windows. This is final. | Ask whoever administers the computer. Trying again does not change it. |
| Your system password has expired. Change it, then try again. | Windows: the password is right, but it has expired or must be changed at the next sign-in. | Change it in Windows, then try again. |
| Too many failed attempts. Try again in 30 s. | After repeated failures the app refuses attempts for a while, and counts down. | Wait for the countdown to end. |
| Too many failed attempts. The system will let you try again later. | The system's own limit holds (an account lockout, Touch ID, PAM), and it does not say for how long. | Wait, or unlock the account in the system. |

## Files and logs

| | Linux | macOS | Windows |
| --- | --- | --- | --- |
| Settings (`settings.json`) | `~/.config/dev.apprafter.desktop/` | `~/Library/Application Support/dev.apprafter.desktop/` | `%APPDATA%\dev.apprafter.desktop\` |
| Logs | `~/.local/share/dev.apprafter.desktop/logs/` | `~/Library/Logs/dev.apprafter.desktop/` | `%LOCALAPPDATA%\dev.apprafter.desktop\logs\` |

On Linux, `XDG_CONFIG_HOME` and `XDG_DATA_HOME` move these as usual, and the window's web
storage is in `~/.local/share/dev.apprafter.desktop/` too.

`APPRAFTER_DESKTOP_DATA_DIR=<dir>` puts the settings in `<dir>` and the logs in `<dir>/logs`,
and runs the app as a separate instance. The app's own code reads only that variable,
`APPRAFTER_CONFIG_DIR` and, on Linux and Windows, `PATH` from its environment (a test build
reads two more), so `HCLOUD_TOKEN`, `KUBECONFIG` and `RUST_LOG` have no effect on it. `PATH` is
where the app looks for the tools it runs (`kubectl`, `helm`, `restic`, `git`, `ssh`, `cue`);
on macOS it asks your login shell for one instead. On Linux it also reads `WAYLAND_DISPLAY`,
`XDG_SESSION_TYPE`, `GDK_BACKEND`, `WEBKIT_DISABLE_DMABUF_RENDERER` and its own
`APPRAFTER_DESKTOP_DMABUF_RESTARTED`, only for the NVIDIA workaround under
[Troubleshooting](#troubleshooting). Variables that the system and the libraries the app uses
read still apply, such as `HOME`, `XDG_CONFIG_HOME` and the graphics ones under
Troubleshooting. See
[Environment variables](../docs/reference/environment.md#apprafter-desktop).

### The log

The app writes one log file per day, `apprafter-desktop.YYYY-MM-DD.log`, dated in UTC, and
keeps the newest 14. A release build writes its log lines only to that file. A development
build (`just desktop-dev`, or any `--debug` build) also prints every line in the terminal.

Two things go to the terminal and not to the log: why the app could not start (for example,
`APPRAFTER_DESKTOP_DATA_DIR` is set but empty), and why it runs without a log file. On Windows
a release build has no console of its own, so they may not show; a debug build started from a
terminal shows them.

To follow today's log on Linux:

```sh
tail -f ~/.local/share/dev.apprafter.desktop/logs/apprafter-desktop.$(date -u +%F).log
```

What the system can confirm you with is one `what can verify the owner here` line, logged at
its first answer, which the app asks for at start, and whenever that changes. Every answer the
system gives to a sign-in request is one `the OS answered` line. For example, at start and then
at an unlock through polkit's dialog:

```
2026-10-09T11:19:00.977514Z  INFO apprafter_desktop::auth_cache: what can verify the owner here available=true method=polkit unavailable=none password_field=false biometrics_choice=false
2026-10-09T11:19:14.042318Z  INFO apprafter_desktop::auth_cache: the OS answered purpose=unlock way=prompt outcome=verified took_ms=3120 method=polkit available=true password_field=false
```

| Field | Values |
| --- | --- |
| `purpose` | `unlock`, or `confirm(<verb>)` for an operation. Never the target's name. |
| `way` | `prompt` (the system's own dialog) or `password_field` (the app's field). |
| `outcome` | `verified`; `cancelled(by=user)`, `cancelled(by=app)` or `cancelled(by=system)`; `failed(exhausted=…)`, with `,retry_in_ms=…` while the app holds further attempts; `busy`; `unavailable(reason=…)`, with the reason in snake_case, such as `policy_missing` or `no_agent`. |
| `took_ms` | How long the system took to answer. |
| `method` | `polkit`, `pam`, `windows_hello`, `windows_credential`, `mac_local_authentication` or `none`. In `the OS answered`, `unanswered` before the system's first answer. |
| `unavailable` | Why nothing can confirm you, in snake_case, or `none`. |
| `available`, `password_field` | Whether anything can confirm you, and whether the app shows its own password field. |
| `messages` | On the password field only: how many messages PAM sent. Never their text. |

The log never contains a password.

The OS session watch, which locks the app when the computer sleeps or locks, logs
`the OS session watch listens listening=Listening { lock: …, sleep: … }` at start, and
`the OS session locked or is going to sleep event=Locked` (or `event=Sleeping`) each time it
hears one. If the system reports neither locks nor sleeps, it logs
`the OS reports neither the session's locks nor sleeps to the app here: lock-on-sleep has nothing to follow`
at start instead, and the app cannot lock when the computer sleeps or locks.

## Development and tests

```sh
just desktop-dev        # the app with hot reload
just desktop-check      # fmt, clippy, cargo test, the lock and IPC-type checks, bun lint and tests
just desktop-build      # a debug build without packages: desktop/target/debug/apprafter-desktop
just desktop-ipc-types  # after changing a type in desktop/ipc; commit the result
```

On Linux, `desktop-dev`, `desktop-build` and `desktop-check` first check the
[system packages](#system-packages) with `pkg-config`. The Linux tests also start a private
D-Bus daemon of their own, so they need `dbus-daemon` (the `dbus-daemon` package on Debian and
Ubuntu). On NixOS, run the recipes inside `nix develop .#desktop`, which has it. On Windows,
run `just` from a Git Bash shell: its recipes run with bash, and its shebang recipes need Git
Bash's `cygpath`.

A development build asks the real system for sign-in. A test build,
`cd desktop && bun run tauri dev --features test-build`, uses a scripted stand-in instead (see
`APPRAFTER_DESKTOP_TEST_PASSWORD` in
[Environment variables](../docs/reference/environment.md#apprafter-desktop)).

The interface in a browser, on mocked data, without building any Rust:

```sh
cd desktop
bun install --frozen-lockfile
bun run dev:mock    # http://localhost:1420
```

Unlock, open a cluster from the Targets page (the mock ships `prod-eu`), and the tab shows
the read screens: **Overview** (the status read's health, approvals, applications, backups,
resources and nodes), **Nodes** (the node and resource read, the node chooser and the node
inspection) and **Platform** (the platform stack, raw). The sidebar's section items are the
only generic navigation between them. When plans are waiting for a decision, the read's own
approvals banner leads the Overview; a node name in Overview's Nodes table drills into Nodes
with exactly that node chosen. The header's switch pauses Live, **Refresh** re-reads the
section shown, and the state line ages the last successful read — also while reads are
refused or the window is hidden (the app then says Paused).

One command checks that journey and everything else the bun suite covers, and fails rather
than passing partially when the browser step cannot run:

```sh
cd desktop
bun run check:d5    # the bun suite + the browser integration gate
```

The gate is the Playwright D5 screen specs on Chromium (dark theme): the read-screens spec
and the layout spec — the real app in a browser over the mock IPC — unlock, tabs, section
cycles, read failures kept local, pause and manual refresh with the read's own age, the
hidden-window pause, the approvals banner, the node drill-down, recovery after a refused
read, and the shell frame's measured geometry (the content scrolls alone, the sidebar stays
put, the cards keep readable insets). It needs a Chromium: Playwright's
own (`npx playwright install chromium`), or, offline with no installs, set
`D5_CHROMIUM_EXECUTABLE` to a local Chromium build. The gate covers the browser app on
mocked data only — the native window (tray, OS notifications, real sign-in), a real cluster
and packaging are tested separately — and the WebKit projects run only where Playwright's
browsers are installed.

The browser tests (Playwright) also need Node.js:

```sh
cd desktop
bun install --frozen-lockfile
npx --no-install playwright install --with-deps chromium webkit   # once; drop --with-deps off Debian and Ubuntu
bun run e2e
```

On NixOS, the browsers Playwright downloads need `programs.nix-ld.enable = true;` and, in
`programs.nix-ld.libraries`, the libraries they load, which nix-ld's default set does not
include (NSS, ALSA, Mesa and GTK among them).

To follow a new approval end to end on Linux, run `bun run check:d5:approvals` from `desktop/`
in the desktop development shell with the locked dependencies installed. The command builds
the frontend, the native app with `test-build` authentication, and its test notification
service. It runs one WebView on Xvfb against a loopback Kubernetes fixture and a private D-Bus.
The tray must change from zero pending approvals to one, the Inbox must show the entry, and
the notification’s click must open the issuing target’s **Approvals** section. A repeat poll
must leave exactly one Inbox approval and one system notification. Screenshots and the
per-run results are written under `e2e/native/.artifacts/`.

To test what happens when a notification arrives while AppRafter is locked, run
`bun run check:d5:approvals:locked` from the same directory. This check uses a
file-backed test store, so polling continues while the window is locked. Clicking
the notification must leave the lock screen visible. After unlocking, no target
should be open until you choose **Open** on the saved Inbox entry.

For the **protected store**, run `bun run check:d5:approvals:protected`. The app’s
Security wizard protects a disposable store before the test locks the window. The
fixture then adds an approval and watches for reads and notifications for longer
than one polling interval. Both must stay at zero until unlock. After unlock,
the approval must appear once in the Inbox, with one notification; the next
poll must not add another of either.

For the **Overview access** walk, run `bun run check:d5:access` from `desktop/`
in the desktop development shell with the locked dependencies installed. The
check builds the frontend and a `test-build` app (never `tauri dev` and never
a regular build, which have no fixture authentication), then drives one real
WebView on its own virtual display and private D-Bus: unlock, open the fixture
target with its ordinary **Open** button, and the Overview first shows fresh
data — a Platform card with "Current version 0.2.81", Backups "Not enabled",
healthy applications, no access panel. The fixture then refuses only the
platform read with a real HTTP 403: the Platform card localizes the refusal
("was not read", "Forbidden") and the Applications card switches to a newly
held marker the baseline never showed — a real re-read, with no access panel
and no offline wording. A real HTTP 401 replaces the cards with the
refused-credentials panel — the target "refused this computer’s credentials",
the cached-kubeconfig guidance, kubectl's own Unauthorized words in the
detail, **Retry** and **Run doctor** — and never an offline classification.
When access is restored, the same tab shows fresh data again (a distinct
"Current version 0.2.82") and the panel is gone, without a restart. The reads
run the app's own read path and the real pinned kubectl against a fake
Kubernetes API on a loopback port: no kind cluster, no real RBAC integration,
no live cluster or ambient credentials, no network beyond that listener.
Screenshots and per-stage results land under `e2e/native/.artifacts/`; the
check's exit is its verdict. It covers Linux only.

For the narrower protocol and Shell checks, run these from the same directory:

```sh
cargo test --locked --offline -p apprafter-desktop --test notifier_native_bus
bun test src/shell/Shell.notice.test.tsx
```

The Rust test starts its own D-Bus notification service. It receives one notification for
two new approvals on one target, sends the default click action and checks which target the
native adapter passes to its handler. The Shell test covers the other end: while target A
is open, a navigation event for B opens B’s Approvals section. Neither test displays a
system notification on your desktop.

On Windows, the sender requires an `AppRafter.lnk` shortcut in the user or common Start
menu, either directly under Programs or in its AppRafter folder. The shortcut must name
AppRafter’s app ID and point to the running executable. A copied development binary does
not acquire notification permission from another installation. For a verified installation,
the app reads the current Windows notification setting before each send, without prompting.

Settings › Notifications shows the same facts on Windows: each time you open it, the app
re-checks the verified identity and reads the current Windows notification setting, and the
note says what the OS records — that Windows allows the notifications, that it is set not to
allow them (it does not promise you can change a denial, which a policy can set), that the
setting could not be determined, or that the installation could not be verified. Nothing is
requested and nothing is remembered for asking on Windows: the permission ask and the
once-per-installation introduction belong to macOS alone, and an unlock or a switch toggles
no read. What Windows then actually displays — banners and their clicks — is not verified by
AppRafter; an owner-side run on an installed Windows build is still needed before delivery
on Windows can be called verified.

On macOS, only the AppRafter application bundle can send approval notifications. A development
binary does not use Terminal’s notification permission. Before each send, the app checks
the bundle’s current authorization without opening a permission prompt. If macOS has not
already authorized notifications for AppRafter, it does not send one.

When you unlock the app with approval notifications enabled and macOS has not recorded a
choice, AppRafter explains why it needs permission. **Continue** asks macOS; **Not now**
leaves your notification setting unchanged. AppRafter remembers that it showed the
introduction, so restarting the app does not bring it back. You can turn **Notify about new approvals**
on in Settings to ask. If macOS has denied permission, Settings shows where to change it
instead of prompting again. The system dialog, banner and click-through still need a check
on a Mac.

`scripts/test-osauth-linux.sh` tests Linux sign-in against a real polkit and PAM, and the OS
session watch against real D-Bus daemons. Each case runs in a fresh Debian 13 container with
its own D-Bus, polkitd and PAM, and touches nothing of your machine's polkit, D-Bus or PAM. The
script builds the tests in `desktop/target` and leaves the image
`localhost/apprafter-osauth-linux:dev` in podman's store. From the repository root:

```sh
PODMAN='sudo podman' bash scripts/test-osauth-linux.sh               # every case, as CI runs it
PODMAN='sudo podman' bash scripts/test-osauth-linux.sh <test_name>   # one case
```

It needs cargo, cue, the PAM development files, podman and network access. Rootless podman
works only under a systemd user session that delegates the cgroup tree.

`scripts/test-desktop-packages.sh` installs the Linux packages into fresh Debian 13 and Fedora
44 containers and checks them as CI does. Build them first in `desktop/`
(`bun run tauri build --bundles deb,rpm`, or only the format you need), then run it from the
repository root, naming only the packages you built:

```sh
PODMAN='sudo podman' bash scripts/test-desktop-packages.sh \
  desktop/target/release/bundle/deb/*.deb desktop/target/release/bundle/rpm/*.rpm
```

It needs podman and network access. Both scripts fail, rather than skip, when podman is
missing.
