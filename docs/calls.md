# Calls, cameras and screens

Noise and echo are removed on your own computer. Each person has their own volume, and
there is push to talk in Settings, under Voice. Its key works while the nyxr window
has focus. Calls also work where a network blocks UDP, over TCP or through a relay with
TLS, if the voice server offers that.

## Watching

When someone has a camera on, choose **Watch cameras** on the call bar.
Click a picture to enlarge it, then the grid to see everyone again. The page
button cycles through groups of four. A screen you watch can join the grid.
Use the same buttons to float the picture or fill the window.

To watch a screen, click **live** next to a person's name. The speaker button above it sets how
loud the stream is.

## Your camera

Choose **Turn on camera** and pick a device. Your own picture is mirrored only for you.
Closing the grid leaves your camera on. Use **Turn off camera** to stop sending, then
pick again to switch devices. A lost connection turns it off. Video goes out at up to
720p and 30 frames a second.

- Linux needs a V4L2 camera with YUYV, NV12 or MJPEG, and the FFmpeg libraries below.
- Windows N needs the Media Feature Pack.

## Your screen

In a call, choose **Share screen** on the call bar or in its menu. Pick one screen or
window in your system's dialog. Use
**Stop sharing** to end it. While you share, a small picture above the call bar shows
what the others see. It pauses while another window has the focus. If the call
reconnects, choose again to resume sharing.

Pick the size, from 240p to 2160p, and 15, 30 or 60 frames a second before you share or
while you do. The server may set a lower limit. More of either costs more processor
time and bandwidth.

| System | Needs | Sound of your other apps |
| --- | --- | --- |
| Linux | The ScreenCast portal and PipeWire | With WirePlumber, `pw-dump` and `pw-record` |
| Windows | Windows 10 version 1903 or later | Windows 11 or Server 2022 |
| macOS | macOS 12.3 or later | macOS 13 or later |

**Include sound from other apps** sends everything your other apps play, not only the
window you picked, and never the call itself. You can turn it off without stopping the
picture. If nyxr can't be sure that the call stays out of it, it sends no sound.

## Libraries on Linux

nyxr loads these at run time, and only when they are needed:

- Calls: `libopus` and the PulseAudio client library, with PipeWire or PulseAudio.
  `pactl` lists microphones and speakers.
- Watching: FFmpeg's `libavcodec`, version 61, 62 or 63, with H.264 or VP8.
- Videos in chat: the same FFmpeg version, including `libavformat`, `libavutil` and `libswresample`.
- Sharing a screen: xdg-desktop-portal with a backend for your desktop, libsystemd,
  a PipeWire library with `pw_loop_iterate` and a source that offers shared memory.
- Sending video: `libavcodec` with libvpx, and `libswscale`.
