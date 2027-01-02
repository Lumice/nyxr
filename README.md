<p align="center"><img src="assets/nyxr.svg" width="112" alt=""></p>
<h1 align="center">nyxr</h1>
<p align="center">A small native client for <a href="https://fluxer.com">Fluxer</a> on Linux, Windows and macOS.<br>One 26 MB program, with no browser inside.</p>
<p align="center"><a href="https://github.com/Lumice/nyxr/releases/latest">Download</a> · <a href="docs/install.md">Install</a> · <a href="docs/keys.md">Keys</a> · <a href="docs/themes.md">Themes</a> · <a href="CHANGELOG.md">What's new</a></p>

![A channel in the Dusk theme](docs/dusk.png)

## Install

On Linux:

    curl -fsSL https://raw.githubusercontent.com/Lumice/nyxr/main/get.sh | sh

On Windows and macOS, [download the latest release](https://github.com/Lumice/nyxr/releases/latest).
Both are new and have been tried much less than Linux, and neither program is signed, so
your system asks before the first start. [How to install it](docs/install.md) has the
details, and how to build it yourself.

## What it does

- **Chat:** replies, threads, forums, polls, reactions, GIFs, stickers, voice messages,
  files, search, pins and bookmarks
- **Translation:** translate a message, the messages on screen or a draft with Google
- **Calls:** noise and echo removal, a volume for each person, cameras and
  [screen sharing](docs/calls.md). Watch on a second monitor while you chat
- **Servers:** roles, channels, invites, bans, timeouts, the audit log and a mod view, as
  far as your roles allow
- **Yours:** themes, text sizes and keys you can change, folders, and a streamer mode
- **Private:** your session stays on your computer and only goes to Fluxer. nyxr adds no
  tracking

| | |
| --- | --- |
| ![The GIF picker](docs/gifs.png) | ![A profile](docs/profile.png) |

## Translation

Hover over a message or hold it on a phone to translate it. The button by a draft
translates what you wrote. Check it before sending, or undo to get your words back.
Pick the language with a right click or a long press. Auto uses languages already
known here and asks you to pick one if needed.

The channel button (under More on a phone) asks before sending visible messages to
Google. This includes new messages and ones you scroll to. Each channel or DM is a
separate choice, saved for that account until you turn it off. When translating into
English, nyxr tries to skip messages that already look English.

In-app translation uses an unofficial Google Translate address. Google gets the text,
the target language and your IP address. nyxr leaves out closed spoilers, hidden
messages and your account details. Anything private in the words themselves goes
along. “Open in Google Translate” uses your browser and its own Google sign-in.
Turn off “Offer to translate messages with Google” in chat settings to hide the
buttons and stop translating.

## How small it is

| | nyxr | Official desktop app |
| --- | --- | --- |
| Memory | 50 MB | 516 MB |
| Graphics memory | 0 | 217 MB |
| Processor, window open | 1.2% | 8.3% |
| Processes | 1 | 9 |

A rough picture from one Linux desktop with a real account, not a benchmark. nyxr 0.5.1
had been open for nine minutes, and it uses more as you open more pictures and channels.

nyxr isn't a browser inside a window, which is where most of the difference comes from.
It also draws without the graphics card, so that memory stays free for games. Memory
shared between processes is counted once (PSS).

## Themes

![All the themes](docs/themes.webp)

There are 16. Pick one with Ctrl+T, make your own from three colours, or
[write one by hand](docs/themes.md).

## Contributing

Bug reports and small fixes are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Licence

[AGPL-3.0-or-later](LICENSE). Noise removal uses
[DPDFNet](https://github.com/ceva-ip/DPDFNet) by Ceva under
[Apache-2.0](assets/voice.LICENSE). The programs for Windows and macOS
contain [Opus](https://opus-codec.org) under a [BSD licence](assets/opus.LICENSE).
They also contain the
[VP8 encoder and decoder](https://github.com/AlakazamLabs/vp8).
Emoji are [Twemoji](https://github.com/jdecked/twemoji), copyright Twitter, Inc and
other contributors, under [CC-BY-4.0](assets/twemoji.LICENSE). You can copy the
licence in Settings under About.
The sounds of the official app come from
[Fluxer](https://github.com/fluxerapp/fluxer), under the
[same licence as nyxr](assets/fluxer-sounds/LICENSE.txt).
A release lists the libraries inside it, with their licences, in
`THIRD-PARTY.txt` and
`THIRD-PARTY-rust.html`.

nyxr is unofficial. It is not made or endorsed by Fluxer.
