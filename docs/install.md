# Installing nyxr

[Linux](#linux) · [Windows](#windows) · [macOS](#macos) · [Updates](#updates)

On the first start, you can preview a layout and theme before signing in. You can
change either one later in **Settings → Look**.

Choose **Sign in**, then approve the code in your browser. Registration, password
recovery, CAPTCHA and two-step sign-in happen on the server's own website.

## Using another Fluxer server

Choose **Change server** before signing in, or **Settings → Account → Switch
server** while connected. nyxr asks first if that would end a call or lose
something that isn't sent. Enter an address like `chat.example.org` or
`chat.example.org:8443`, then choose **Continue**. Check the address above
**Sign in**. To return to the public service, choose **Use fluxer.com**. Where
you are signed in already, nyxr goes on with that account.

nyxr expects HTTPS and a trusted certificate. It checks `/.well-known/fluxer`
or `/api/.well-known/fluxer` without following redirects. For self-hosting,
serve the web app, public API and gateway on the same host and port, for
example at `/`, `/api` and `/gateway`. Separate HTTPS media, CDN, invite and
gift addresses are supported. HTTP is available only for localhost, loopback
and private IP addresses. Anyone on the network could read your session.
Choose **Use insecure HTTP** only on a network you trust.

## Several accounts

Right-click your name at the bottom left and choose **Switch account**, then **Add
account**. The new one can be on the same server or on another. After that you change
between accounts in the same place, without signing in again. **Ctrl+Shift+A** opens the
same list, and Enter goes to the next account.

With more than one account, they are also tabs at the top of the window. **Settings →
Interface → Show accounts as tabs at the top** turns those off.

The accounts you aren't using stay connected in the background. They notify you by their
own settings, and the notification says which account it is for. Click it to change to that
account and open the message. What waits for each is shown on its picture. Each
connection only keeps channels, read marks and settings, so it needs little memory. Other
people see these accounts as online. To connect only the account in use, open **Settings →
Notifications** and turn off **Stay connected to my other accounts**.

Every account has a folder of its own in `~/.config/nyxr/accounts`, readable only by you,
with its session, drafts, recent searches, tabs, last channels, folders, local mutes,
volumes and moderation preferences. A session is never sent to another server. **Sign
out** deletes that folder and ends this session only. Pictures are cached for each server.

The session, drafts and searches that a version without accounts left are taken over when
you sign in, and those of fluxer.com also stay where an earlier version looks for them. If
you once set another server by hand, that session didn't say which server it was from, so
you have to sign in again. nyxr then keeps it aside as `session.unbound`.

## Linux

    curl -fsSL https://raw.githubusercontent.com/Lumice/nyxr/main/get.sh | sh

This downloads the latest release for x86-64, checks that it arrived whole and installs
it to `~/.local`. Set `PREFIX` for another place. It needs glibc 2.35 or newer, which
came with Ubuntu 22.04 and Debian 12.

You can also [download the release](https://github.com/Lumice/nyxr/releases/latest)
yourself, unpack it and run `./install.sh`. Or build it with Rust:

    cargo build --release
    ./install.sh

It uses these programs when you have them:

| Program | For |
| --- | --- |
| `notify-send` | Notifications |
| `mpv` | Videos that nyxr can't play itself |
| `kdialog` or `zenity` | Attaching and saving files |
| `wl-clipboard` | Keeping what you copied after nyxr is closed |
| `xclip` | Copying pictures on X11 |

Calls and video need a few libraries that most desktops have. They are listed under
[calls](calls.md#libraries-on-linux).

There is also a [Flatpak](../flatpak/README.md) for x86-64 among the downloads. It runs in a
sandbox, and you update it by installing a newer one.

## Windows

nyxr runs on 64-bit Windows 10 and 11. This is new and has been tried much less than
the Linux version, so please report what goes wrong. Download the zip file of the latest release,
unpack it where you like and start `nyxr.exe`. There is nothing to install. To
remove it, delete it and the two folders below. Nobody has signed the program, so
Windows may warn you the first time: choose "More info", then "Run anyway".

To build it you need Rust, the C++ build tools of Visual Studio, and CMake.

What is different from Linux:

- Settings, themes and the session are in `%APPDATA%\nyxr`, pictures in
  `%LOCALAPPDATA%\nyxr`. Where these pages say `~/.config/nyxr`, read the first.
- nyxr sends VP8 and can show VP8 and H.264. On Windows N, install the Media
  Feature Pack under Optional features and restart Windows to watch H.264.
- It needs none of the programs above. Only `mpv` is still used, when it is in your
  `PATH`, for videos that nyxr can't play itself.
- The themes use fonts that come with Windows, Segoe UI and Consolas, unless you
  install the ones they name.
- While a notification is on screen there is an icon next to the clock. A click on
  either opens the channel.
- Without a choice in the settings, calls use the devices that Windows has set for
  communication. Windows may turn other programs down during a call. You can change
  that in its sound settings, under "Communications".

## macOS

nyxr runs on macOS 11 and newer, and has been tried on it even less than on Windows.
Download the zip file for your processor (`arm64` for Apple silicon, `x86_64` for
Intel), unpack it and move `nyxr.app` to Applications. Apple has not checked the app,
so the first start is refused: allow it in System Settings, Privacy & Security, with
"Open Anyway".

Or build it with Rust, for `~/Applications`. `APP_DIR` is another place:

    brew install opus   # for calls
    cargo build --release
    ./install.sh

What is different from Linux:

- Settings, themes and the session are in `~/Library/Application Support/nyxr`,
  pictures in `~/Library/Caches/nyxr`. Where these pages say `~/.config/nyxr`, read
  the first.
- It needs none of the programs above. Only `mpv` is still used, when it is
  installed, for videos that nyxr can't play itself. Opus is inside the app.
- Sharing a screen or window needs macOS 12.3 or later, and its sound macOS 13.
  From macOS 14 the system's own picker asks what to share.
- Use Command instead of Ctrl. Back and forward are Cmd+[ and Cmd+]. Option moves by
  words, and Cmd+Left and Cmd+Right go to the ends of the line. Ctrl+click is a
  right-click. In `config.toml`, `ctrl` means Command.
- The themes use fonts that come with macOS, unless you install the ones they name.
- macOS asks about notifications at the first one, about the microphone in your
  first call, and about the camera and screen when you first share them. After an
  update it may ask again.

## Starting and closing

nyxr shows an icon in the tray. **Settings → Desktop** can hide it, start nyxr when you
log in and keep it in the tray when you close the window. The last two are off at first.
On Linux your desktop has to offer a tray. Without one, the window stays in reach. If you
move nyxr, start it once by hand so that starting at login finds it again.

## Updates

Official builds ask GitHub for updates shortly after startup and then about
twice a day. They send no account details. To turn this off, go to **Settings →
About** or set `auto_update = false` in `config.toml`. You can still check by
hand there. Builds you compile or get from a package manager leave updates to you.

When an update is ready, open **What's new** to read the changes and restart,
or keep chatting and get the new version next time. If nyxr can't write to its
folder, it only tells you about the release. The version before
stays in the same folder in case you need to go back. It has `nyxr-old` in its name, or
is the hidden `.nyxr-previous.app` on macOS.

nyxr checks the download against a SHA-256 checksum from the same GitHub release.
That catches damage in transit. Someone who controls the GitHub account could
replace both the download and the checksum.
