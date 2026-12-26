<p align="center"><img src="assets/nyxr.svg" width="112" alt=""></p>
<h1 align="center">nyxr</h1>
<p align="center">A small native client for <a href="https://fluxer.com">Fluxer</a> on Linux, Windows and macOS.<br>One 22 MB program, with no browser inside.</p>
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
- **Calls:** noise and echo removal, a volume for each person, cameras, and
  [screen sharing](docs/calls.md)
- **Servers:** roles, channels, invites, bans, timeouts and the audit log, as far as your
  roles allow
- **Yours:** themes, text sizes and keys you can change, folders, and a streamer mode
- **Private:** your session stays on your computer and only goes to Fluxer. nyxr adds no
  tracking

Not there yet: the sound of a shared screen on macOS, files over 100 MB in the first
message of a forum post, and signing out your other devices.

| | |
| --- | --- |
| ![The GIF picker](docs/gifs.png) | ![A profile](docs/profile.png) |

## How small it is

| | nyxr | Official desktop app |
| --- | --- | --- |
| Memory | 89 MB | 516 MB |
| Graphics memory | 0 | 217 MB |
| Processor, window open | 0.9% | 8.3% |
| Processes | 1 | 9 |

A rough picture from one Linux desktop with a real account and nyxr 0.4.0, not a benchmark.
Memory is PSS, which splits shared memory between the programs using it. nyxr draws on
the processor and sleeps when nothing happens.

## Themes

![All eight themes](docs/themes.png)

Pick one with Ctrl+T, make your own from three colours, or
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
A release lists the libraries inside it, with their licences, in
`THIRD-PARTY.txt` and
`THIRD-PARTY-rust.html`.

nyxr is unofficial. It is not made or endorsed by Fluxer.
