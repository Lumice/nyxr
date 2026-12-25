<p align="center"><img src="assets/nyxr.svg" width="112" alt=""></p>
<h1 align="center">nyxr</h1>
<p align="center">A small native client for <a href="https://fluxer.com">Fluxer</a> on Linux and macOS.</p>

![The Wired theme](docs/wired.png)

nyxr draws on the CPU, so it uses no graphics memory of its own, and it sleeps
when nothing happens. It is a single 20 MB program with no browser
inside.

| | nyxr | Official desktop app |
| --- | --- | --- |
| Memory | 18 MB | 516 MB |
| Graphics memory | 0 | 217 MB |
| Processor, window open | 0.3% | 8.3% |
| Processes | 1 | 9 |

Measured on one Wayland desktop. nyxr was showing a test server with animated
emoji and the official app a real account, so read this as a rough picture, not
a benchmark. Memory is PSS: shared memory is split between the programs using it.
In a voice call nyxr takes about 30 MB and 14% of one core, most of it for
taking out noise.

Unofficial. Not made or endorsed by Fluxer.

## What it does

- Servers and direct messages: send, reply, edit, delete, react
- Pictures, files, GIFs, stickers and emoji, including animated ones
- Threads and forums: posts with tags, search, archived ones, and who follows
- Friends, friend requests and blocking
- Favourite channels and saved media, in sync with your account
- Voice channels and calls, with noise and echo removal that run on your
  computer, and a volume for each person
- Message formatting, spoilers, link previews, mentions, notifications
- Member list, message search with filters, and pinned messages
- Select and copy text across messages
- Full profiles, and a clear tag on bots and webhooks
- Your own profile, status, notifications and privacy settings
- Notification settings for each server
- Server administration: roles, channels and who can use them, invites, bans,
  emoji, nicknames, timeouts, kicks and the audit log. You only see what your
  roles allow
- Your own themes, and separate sizes for text, emoji and reactions

Not yet: video, screen sharing and stage channels. Calls need UDP, which some
work and school networks block.

| | |
| --- | --- |
| ![The Dusk theme with the GIF picker](docs/gifs.png) | ![A profile](docs/profile.png) |

## Install

### Linux

Download the latest Linux release, unpack it and run `./install.sh`. Or build
it with Rust:

    cargo build --release
    ./install.sh

Both install to `~/.local`. Set `PREFIX` for another place.

Optional programs it uses when present: `wl-clipboard` (paste and copy),
`notify-send` (notifications), `mpv` (videos), `kdialog` or `zenity` (attach).
Calls need `libopus` and the PulseAudio client library, which most desktops
already have, and PipeWire or PulseAudio. The list of microphones and speakers
needs `pactl`.

### macOS

Download the Mac release for your processor (`arm64` for Apple silicon, `x86_64`
for Intel), unpack it and move `nyxr.app` to Applications. It needs macOS 11 or
newer. Apple has not checked the app, so the first start is refused: allow it in
System Settings, Privacy & Security, with "Open Anyway".

Or build and install it with Rust:

    brew install opus   # for voice calls
    cargo build --release
    ./install.sh

This makes `~/Applications/nyxr.app`; set `APP_DIR` for another place. The app
gets its own copy of opus. macOS asks once about notifications and, in your first
call, about the microphone. After an update it may ask again. Videos open in `mpv`
when it is installed.

Sign in with the button and approve the code in your browser. The session is
stored in `~/.config/nyxr/session` on Linux and
`~/Library/Application Support/nyxr/session` on a Mac, readable only by you.

## Keys

Use Command instead of Ctrl on a Mac. There, Cmd+[ and Cmd+] go back and forward,
Option moves by words, and Cmd+Left and Cmd+Right go to the ends of the line.

| Key | Action |
| --- | --- |
| Ctrl+K | Find a channel or person |
| Ctrl+F | Search messages: `from:name`, `in:channel`, `has:image` |
| Ctrl+U | Show or hide the member list |
| Ctrl+Shift+M | Mute or unmute yourself in a call |
| Ctrl+Shift+D | Deafen: hear nobody and be muted |
| Ctrl+C | Copy the selected text |
| Ctrl+S | Saved media |
| Ctrl+G | GIFs |
| Ctrl+E | Emoji |
| Ctrl+, | Settings and your profile |
| Ctrl+T | Themes and sizes |
| Ctrl+Plus, Ctrl+Minus, Ctrl+0 | Zoom, also Ctrl+scroll |
| Alt+Left, Alt+Right | Back and forward, also the side mouse buttons |
| Up | Edit your last message |
| Shift+Enter | New line |
| Esc | Close, or cancel a reply or edit |
| Ctrl+Q | Quit |

Click a name or avatar for the profile. Double-click a word or drag to select
text. Right-click messages, people, channels, servers and GIFs for more.

## Themes

`wired` and `dusk` are built in. Add your own as
`~/.config/nyxr/themes/NAME.toml` on Linux or
`~/Library/Application Support/nyxr/themes/NAME.toml` on a Mac, then pick it
with Ctrl+T. A theme only needs what it changes. Saved edits show up when you
focus the window again.

    base = "wired"

    [colors]
    bg = "#101418"
    accent = "#7fd1b9"

    [fonts]
    ui = "Inter"
    size = 15.0

    [shape]
    radius = 6
    author_prefix = ""
    author_suffix = ""

Every setting is listed in [themes/wired.toml](themes/wired.toml).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Changes are listed in
[CHANGELOG.md](CHANGELOG.md).

## Licence

[AGPL-3.0-or-later](LICENSE). Noise removal uses
[DPDFNet](https://github.com/ceva-ip/DPDFNet) by Ceva under
[Apache-2.0](assets/voice.LICENSE).
