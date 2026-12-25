<p align="center"><img src="assets/nyxr.svg" width="112" alt=""></p>
<h1 align="center">nyxr</h1>
<p align="center">A small native client for <a href="https://fluxer.com">Fluxer</a> on Linux, Windows and macOS.</p>

![The Wired theme](docs/wired.png)

nyxr draws on the CPU and sleeps when nothing happens. Only sharing a screen
on Windows needs graphics memory. It is a single 21 MB program with no browser
inside.

| | nyxr | Official desktop app |
| --- | --- | --- |
| Memory | 19 MB | 516 MB |
| Graphics memory | 0 | 217 MB |
| Processor, window open | 0.3% | 8.3% |
| Processes | 1 | 9 |

Measured on one Wayland desktop. nyxr was showing a test server with animated
emoji and the official app a real account, so read this as a rough picture, not
a benchmark. Memory is PSS: shared memory is split between the programs using it.
In a voice call nyxr takes about 30 MB and 14% of one core, most of it for
taking out noise.
Watching a 1080p screen adds about 25 MB, and 10% of a core in the chat or 22% at
full size.

Unofficial. Not made or endorsed by Fluxer.

## What it does

- Servers and direct messages: send, reply, edit, delete, react. Three quick
  reactions sit on each message, and `+:wave:` reacts to the last one
- Pictures, files, GIFs, stickers and emoji, including animated ones
- Attach by dialog, paste or drag and drop, several files at once, with a
  preview, a description and a spoiler cover for each. Save received files
- Forward messages to other channels and people, with a comment if you like
- Unsent text is kept for each channel, also over a restart. A message that
  could not be sent stays, to be sent again, changed or removed
- Links to Fluxer channels and messages open inside nyxr
- Colours in code blocks
- Completion for people, roles, channels, `@everyone` and emoji, as far as your
  roles allow
- Threads and forums: posts with tags, search, archived ones, and who follows
- Polls: vote, change or remove your vote, see who voted where Fluxer shows it,
  write your own and end it early
- Friends, friend requests and blocking, and who is online, away or busy
- Unread direct messages stand above your servers, with the person's picture
- Report a message, person or server to Fluxer. Check the answers before sending
  and block the person afterwards if you want to
- An inbox: recent mentions, which you can filter, mark read or remove, and
  channels with something new
- Join a server with an invite link or code, after seeing its name, picture and
  size. Invite links in messages show as cards with a Join or Open button
- Create a server, leave one, or find a public one
- Group chats: start one, add people, remove them from your own, rename it,
  change its picture, leave
- Server folders and the order of your servers, as your account has them. Drag a
  server to move it, or onto another to make a folder
- Drag channels, categories and roles into order, and the lists to another width
- Favourite channels, emoji, stickers and saved media, in sync with your account
- Voice channels and calls, with noise and echo removal that run on your
  computer, and a volume for each person. Drag people to another channel
- Watch cameras in voice channels and direct calls. Send your own too
- Share one screen or window, up to 1080p and 30 frames a second. The
  sound of your other apps can go with it on Linux and on Windows 11
- Watch the screen that someone shares in a call, in the chat or in the whole
  window, or floating where you like, with zoom and its own volume
- Push to talk, your own loudness, and a way to try the microphone
- Calls also work where a network blocks UDP, over TCP or through a relay with TLS,
  if the voice server offers that
- Stage channels: listen, raise your hand, speak when invited, and run a stage if
  your roles allow
- Soft sounds for calls and notifications, each with a switch
- Message formatting, spoilers, link previews, mentions, notifications
- A question before a link or video leads to a site you didn't see named
- Member list, message search with filters, pinned messages and bookmarks
- Voice messages: record, listen and send, and play the ones you get
- Slash commands such as `/me`, `/nick`, `/msg` and `/gif`
- Select and copy text across messages
- Full profiles, and a clear tag on bots and webhooks
- Your own profile, status, notifications and privacy settings, and a
  nickname, picture, banner and about text for each server
- Muting for a while or for good, and all, mentions or nothing, for a server, a
  category or a channel
- Private notes about people, the list of signed-in devices, and keyboard
  shortcuts you can change
- Streamer mode: keeps your account details, private notes, connected accounts
  and invite links off the screen, and silences notifications and ringing
- Server administration: roles, channels and who can use them, invites, bans,
  emoji, stickers, webhooks, nicknames, timeouts, kicks and the audit log, who
  may write, the media filter, default notifications, where new members are
  announced and the server's own invite link. You only see what your roles allow
- Icons with their name and key when you rest on them, or words if you like
  those better
- Scrolling with the middle mouse button
- Short, cheap movements when you scroll or open something. They can be turned off
- Eight themes, light and dark, your own from three colours, and separate sizes
  for text, emoji and reactions

Not yet: the sound of a shared screen on macOS. Files over 100 MB in the first
message of a forum post. Signing another device out (Fluxer asks for your password,
which nyxr never does). The key for push to talk works while the nyxr window has focus: niri,
for one, offers programs no keys beyond that.

| | |
| --- | --- |
| ![The Dusk theme with the GIF picker](docs/gifs.png) | ![A profile](docs/profile.png) |

## Install

    curl -fsSL https://raw.githubusercontent.com/Lumice/nyxr/main/get.sh | sh

This downloads the latest release for Linux on x86-64, checks that it arrived whole
and installs it. You can run it again to update by hand. It needs glibc 2.35 or newer, which came
with Ubuntu 22.04 and Debian 12.

You can also [download the release](https://github.com/Lumice/nyxr/releases/latest)
yourself, unpack it and run `./install.sh`. Or build it with Rust:

    cargo build --release
    ./install.sh

All of them install to `~/.local`. Set `PREFIX` for another place.

Optional programs it uses when present: `notify-send`
(notifications), `mpv` (videos), `kdialog` or `zenity` (attach and save), and
`wl-clipboard` (keeps what you copied after nyxr is closed).
Calls need `libopus` and the PulseAudio client library, which most desktops
already have, and PipeWire or PulseAudio. The list of microphones and speakers
needs `pactl`. Watching cameras or a shared screen needs FFmpeg's `libavcodec`, version 61, 62
or 63, with H.264 or VP8.

When someone has a camera on, choose **Watch cameras** on the call bar.
Click a picture to enlarge it, then the grid to see everyone again. The page
button cycles through groups of four. A screen you watch can join the grid.
Use the same buttons to float the picture or fill the window.

On Linux, choose **Turn on camera** and pick a device. Your own picture is
mirrored only for you. Closing the grid leaves your camera on. Use **Turn
off camera** to stop sending, then pick again to switch devices. A lost
connection turns it off. This needs a V4L2 camera with YUYV, NV12 or MJPEG
and the same FFmpeg libraries as screen sharing. Video goes out at up to
720p and 30 frames a second.

In a call, choose **Share screen** on the call bar or in its menu. Pick one
screen or window in the desktop dialog. Use **Stop sharing** to end it.
The microphone stays separate. If the call reconnects, choose again to resume
sharing.

Choose **Include sound from other apps** to send that too. It is
everything your other apps play, not only the window you picked, and never the
call itself. You can turn it off without stopping the picture. On Windows this
needs Windows 11, or Server 2022. On Linux it needs PipeWire
with WirePlumber, `pw-dump`, `pw-record` and coreutils. If nyxr can't be sure
that the call stays out of it, it sends no sound.

On Linux, sharing uses the ScreenCast portal (xdg-desktop-portal and a backend for your
desktop), libsystemd for the session bus and PipeWire for the picture. It needs
a PipeWire library with `pw_loop_iterate`, and a source that offers shared
memory. FFmpeg's `libswscale` resizes the picture and `libavcodec` (61, 62 or
63 with libvpx) encodes it in VP8 on the CPU. nyxr loads these libraries at
run time.

### Windows

nyxr runs on 64-bit Windows 10 and 11. This is new and has been tried much less than
the Linux version, so please report what goes wrong. Download the zip file of the latest release,
unpack it where you like and start `nyxr.exe`. There is nothing to install. To
remove it, delete it and the two folders below. Nobody has signed the program, so
Windows may warn you the first time: choose "More info", then "Run anyway".

To build it you need Rust, the C++ build tools of Visual Studio, and CMake.

What is different from Linux:

- Settings, themes and the session are in `%APPDATA%\nyxr`, pictures in
  `%LOCALAPPDATA%\nyxr`. Where this page says `~/.config/nyxr`, read the first.
- On Windows 10 version 1903 or later and Windows 11, use **Share screen** and
  choose a monitor or window in the Windows picker. Windows marks what you
  share. Closing that window stops the share. To watch, click **live** next
  to a person's name.
- **Turn on camera** sends your own, up to 720p and 30 frames a second. Windows N
  needs the Media Feature Pack for it.
- nyxr sends VP8 and can show VP8 and H.264. On Windows N, install the Media
  Feature Pack under Optional features and restart Windows to watch H.264.
- It needs none of the programs above. Only `mpv` is still used for videos when it
  is in your `PATH`.
- The themes use fonts that come with Windows, Segoe UI and Consolas, unless you
  install the ones they name. Emoji look the way Windows draws them, but flat.
- While a notification is on screen there is an icon next to the clock. A click on
  either opens the channel.
- Without a choice in the settings, calls use the devices that Windows has set for
  communication. Windows may turn other programs down during a call. You can change
  that in its sound settings, under "Communications".

### macOS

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
  pictures in `~/Library/Caches/nyxr`. Where this page says `~/.config/nyxr`, read
  the first.
- It needs none of the programs above. Only `mpv` is still used for videos when it
  is installed. Opus is inside the app.
- Sharing a screen or window needs macOS 12.3 or later, and goes without its sound.
  From macOS 14 the system's own picker asks what to share.
- nyxr tells you about a new version but doesn't install it: download it and replace
  the app.
- Use Command instead of Ctrl. Back and forward are Cmd+[ and Cmd+]. Option moves by
  words, and Cmd+Left and Cmd+Right go to the ends of the line. Ctrl+click is a
  right-click. In `config.toml`, `ctrl` means Command.
- The themes use fonts that come with macOS, unless you install the ones they name.
- macOS asks about notifications at the first one, about the microphone in your
  first call, and about the camera and screen when you first share them. After an update it may ask again.

### First start

Sign in with the button and approve the code in your browser. The session is
stored in `~/.config/nyxr/session`, readable only by you. Signing out deletes it
and ends the session at Fluxer.

### Updates

Official builds ask GitHub for updates shortly after startup and then about
twice a day. They send no account details. To turn this off, go to **Settings →
About** or set `auto_update = false` in `config.toml`. You can still check by
hand there. Builds you compile or get from a package manager leave updates to you.

When an update is ready, open **What's new** to read the changes and restart,
or keep chatting and get the new version next time. If nyxr can't write to its
folder, and always on macOS, it only tells you about the release.

nyxr checks the download against a SHA-256 checksum from the same GitHub release.
That catches damage in transit. Someone who controls the GitHub account could
replace both the download and the checksum.

## Keys

These are the keys as shipped. Change them in Settings, under Keys. Copying,
pasting, Up, Shift+Enter and Esc stay as they are.

| Key | Action |
| --- | --- |
| Ctrl+K | Find a channel or person |
| Ctrl+Shift+I | Inbox: mentions and unread channels |
| Ctrl+F | Search messages. Filters such as `from:@me`, `has:` and `during:` are offered as you type |
| Ctrl+Shift+U | Show or hide the member list |
| Ctrl+Shift+M | Mute or unmute yourself in a call |
| Ctrl+Shift+D | Deafen: hear nobody and be muted |
| Right Ctrl, held | Speak, with push to talk on. Pick another key in Settings, Voice |
| Ctrl+C | Copy the selected text |
| Ctrl+S | Saved media |
| Ctrl+G | GIFs |
| Ctrl+E | Emoji |
| Ctrl+, | Settings and your profile |
| Ctrl+T | Themes and sizes |
| Ctrl+Plus, Ctrl+Minus, Ctrl+0 | Zoom, also Ctrl+scroll |
| Alt+Left, Alt+Right | Back and forward, also the side mouse buttons |
| Up | Edit your last message |
| Ctrl+Enter | Post the poll you are writing. Tab and Enter move between its fields |
| Shift+Enter | New line |
| Ctrl+B, Ctrl+I, Ctrl+U | Bold, italic or underlined, for what you selected or type next |
| Ctrl+Shift+S, Ctrl+Shift+E, Ctrl+Shift+P | Struck through, code, or a spoiler |
| Tab, Shift+Tab | Move between everything you can click. From the text box, Shift+Tab goes to the messages |
| Arrows, Enter | Move in lists and menus, and choose. Shift+Enter does what a right-click would |
| Ctrl+Tab | Leave the fields of a form for its buttons |
| Ctrl+Enter | Send a forwarded message to the places you ticked |
| Esc | Close, or cancel a reply or edit |
| Ctrl+Q | Quit |

Camera controls are on the call bar and in its menu. Esc leaves full-window video.
Streamer mode has no key until you give it one.

Changed keys are kept in `~/.config/nyxr/config.toml`, where they can also be
written by hand. An empty value takes a key away:

    [keys]
    find = "ctrl+p"
    streamer = "ctrl+shift+s"
    saved = ""

Click a name or avatar for the profile. Double-click a word or drag to select
text. Right-click messages, people, channels, categories, servers, GIFs and
waiting files for more.

## Themes

![The page, plain, pitch, beacon, carbon and tram themes](docs/themes.png)

| Theme | Looks like |
| --- | --- |
| `wired` | A text-mode screen with VGA names. The one you start with |
| `dusk` | Warm violet, soft corners |
| `plain` | Neutral dark grey and a calm blue |
| `page` | Light, in book type, for long reading |
| `pitch` | True black for OLED screens |
| `beacon` | High contrast, larger type |
| `carbon` | A typed form in blue ink on yellow paper |
| `tram` | Bottle green enamel, cream letters, yellow signs |

Pick one with Ctrl+T. "Make" there builds a theme from a background, a text
colour and an accent, and starts with the fonts of the theme you use. The other
colours are worked out so that everything stays readable. "Copy" puts a theme on
the clipboard as text, and "Paste" or Ctrl+V on that page adds one from a friend.

Themes are files, `~/.config/nyxr/themes/NAME.toml`. You can also write one by
hand. It only needs what it changes. Saved edits show up when you focus the
window again.

    base = "wired"

    [colors]
    bg = "#101418"
    accent = "#7fd1b9"

    [fonts]
    ui = "Inter, Noto Sans"
    size = 15.0

    [shape]
    radius = 6
    author_prefix = ""
    author_suffix = ""

A font can be a list; the first one you have is used. `contrast` under `[shape]`
is how readable the colours of roles are made, from 1 to 7. Every setting is
listed in [themes/page.toml](themes/page.toml).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Changes are listed in
[CHANGELOG.md](CHANGELOG.md).

## Licence

[AGPL-3.0-or-later](LICENSE). Noise removal uses
[DPDFNet](https://github.com/ceva-ip/DPDFNet) by Ceva under
[Apache-2.0](assets/voice.LICENSE). The programs for Windows and macOS
contain [Opus](https://opus-codec.org) under a [BSD licence](assets/opus.LICENSE).
They also contain the
[VP8 encoder and decoder](https://github.com/AlakazamLabs/vp8).
A release lists the libraries inside it, with their licences, in
`THIRD-PARTY.txt` and `THIRD-PARTY-rust.html`.
