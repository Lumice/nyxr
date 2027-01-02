# Flatpak

Download the file ending in `.flatpak` from the
[latest release](https://github.com/Lumice/nyxr/releases/latest), then install it.
It needs an x86-64 processor. Flatpak gets the Freedesktop runtime from Flathub.

    flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
    flatpak install --user --bundle ./nyxr-v*-x86_64.flatpak
    flatpak run io.github.lumice.nyxr

Install a newer bundle to update this copy. Settings, themes and sessions live
in `~/.var/app/io.github.lumice.nyxr/config/nyxr`, with a separate cache.

## Permissions

- Network for Fluxer, attachments, and calls.
- Wayland and fallback X11 for the window and clipboard. Shared IPC lets X11
  draw through its shared-memory extension.
- PulseAudio for the microphone and speakers, including on PipeWire desktops.
- Access to `org.kde.StatusNotifierWatcher` for the tray on desktops that support it.

File dialogs, web links, notification banners and screen capture use desktop
portals. Choose a file in the dialog if dropping or pasting its path from a
file manager fails. Host mpv is outside the sandbox, so the external video
action opens the link in your browser. The video formats and fonts available
depend on the runtime and desktop. The notification portal omits inline
replies. Screen sharing with sound from other apps is unavailable.

In a call, choose **Turn on camera** and allow access when your desktop asks.
nyxr shows a choice if PipeWire finds several cameras. It uses the chosen
camera until you turn it off or leave the call.

In **Settings → Desktop**, turn on **Start nyxr when I sign in** to ask the
desktop to start the Flatpak at login. **Start in the tray** hides the window
on login if a tray is available. **Close to the tray** asks whether nyxr can
keep running after you close the window.

The camera needs PipeWire camera support and an Access portal. Login startup
and closing to the tray need a Background portal as well. GNOME and KDE
Plasma provide both backends. On niri, the default portal configuration uses
GTK for Access and can use the GNOME backend for Background. A desktop
session also needs to run XDG autostart entries for login startup.

The exported desktop entry offers nyxr as a handler for `fluxer:` links.
Opening a link a second time uses the running Flatpak window, with a separate
instance from any native install.

## Build inputs

The Flatpak workflow builds the bundle for releases, on demand and on pushes to
`test/flatpak*` branches.

From the repository root, prepare the sources from a clean checkout.

    git archive --prefix=nyxr/ -o flatpak/nyxr-source.tar.gz HEAD
    python3 flatpak/cargo-sources.py > flatpak/cargo-sources.json

The source archive includes the local str0m patch. The generated list takes
registry versions and checksums from Cargo.lock. Flatpak Builder fetches the
archives before the build, then Cargo builds offline with the lockfile.
