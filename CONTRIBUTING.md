# Contributing

Bug reports and small fixes are welcome. For a new feature, open an issue first
so we can agree on how it should look and what it may cost in memory.

Before you send a change:

    cargo fmt
    cargo clippy --all-targets -- -D warnings
    cargo test
    cargo build && python3 tests/tour.py

The tour needs Python with Pillow. It runs the real client against
`tests/mock_server.py`, a fake Fluxer, and never opens a window. Please don't
test with a script on a real account.

## What matters here

- **Memory and idle CPU.** Nothing may wake up when nothing changes. Say in the
  pull request if a change adds a dependency or makes the client use more.
- **Themes.** Take colours, fonts and corners from the theme. Check the change
  in `wired`, `dusk` and `page`, which is light.
- **Privacy.** The session is sent to the API and gateway only, never to the
  media host. The tour checks this.

Code that asks where it runs belongs in `src/os/`, once for each system and under the
same name. From Linux you can check the other half, with the `x86_64-pc-windows-gnu`
target of Rust, a MinGW compiler and CMake:

    cargo clippy --all-targets --target x86_64-pc-windows-gnu -- -D warnings

On Windows, `cargo test -- --ignored time` checks your real speakers and microphone:
it plays a second of silence and listens for a second.

On a Mac, `tests/mac_app.sh nyxr.app DIR` opens an installed app against the fake
server and puts pictures of it in `DIR`. It types into the window, so leave the
keyboard alone. `.github/workflows/mac.yml` does that for a release and for
changes that touch the Mac, and tests the sound with a loopback device. Before a
release, run it by hand: `gh workflow run mac.yml`.

Changed something in `src/voice/`? `tests/voice.py LIVEKIT_SERVER` holds real
calls against LiveKit on your computer, without your microphone or speakers. It
needs the `livekit-server` program and the Python packages `livekit` and `numpy`.
Add `-o sending` to check just screen sharing. The test binary generates a
moving picture and a second client decodes it. The sharing tour checks the
buttons and gateway messages. Neither opens the desktop picker.

Android uses the NDK's AAudio streams at 48 kHz. The phone knows the route and
its delay, so we ask for voice communication processing and leave nyxr's echo
removal off. The effect available depends on the device. Its noise processing
also makes the extra software filter optional. We leave that off by default
on phones. In unoptimised builds it can fall behind real time.
Opus builds from the same source as on Windows. `tools/android.sh` selects
the NDK for CMake.
Try joining without microphone access, then unmute and allow it. With a second
client check that muting releases the microphone, and unplug a headset mid-call.
The emulator and the fake gateway alone cannot check how a call sounds.

Android uses the same VP8 decoder as Windows, which provides the three planes
directly. MediaCodec decodes H.264 to an image reader. Check the two picture
sizes in `tests/frames.txt` as some devices keep the first crop when the size
changes. Turn a phone sideways during a stream, pinch to zoom, then hide the
app and check that it stops requesting pictures. Camera2 supplies one YUV
picture at a time to the VP8 encoder. On a phone check portrait and landscape,
the mirrored front preview and the unmirrored back camera. Leaving the app
closes the camera while the call continues.

Android asks for a fresh MediaProjection grant for every share. It captures
the picture only, up to 720p and 30 fps. Cancel the picker and check that no
projection remains. Then share, turn the phone, stop from the notification
and check that the call continues. Test again with background messages off.

On Linux, use `-o cameras` for the encrypted camera tests. Generated frames
go both ways, including four small simulcast layers, a screen alongside a
camera, and stopping only the camera. The test paints into a 640 by 360
buffer. Its CPU readings depend on the build profile. The `cameras` tour
uses test cards and a fake picker even on machines with real devices.
It checks the requested layers when the window is hidden and shown again.
The unit tests convert padded YUYV and NV12 and a generated JPEG, and
check the preview against the picture that goes out.

Linux uses V4L2 because sysfs lists devices without opening them and the
driver can deliver compressed MJPEG directly. The ScreenCast portal gives
only a selected screen or window. Reuse the system FFmpeg libraries and
the single VP8 encoder per source. Only the visible tiles need decoders.
To check a device by hand, try a call with a second client, hold up some
writing and check that only your own view reverses it. Share a window,
turn the camera off and check its light and the other client's view.
Unplug the device during a call and check that sound and sharing continue.

Windows sends VP8 too, so both versions can watch each other. The two
Windows-only VP8 crates share code and need no build tools. Media Foundation
decodes H.264 on demand. Windows Graphics Capture uses Direct3D only while
sharing. Keep the picker on the window thread and leave the capture border on.

The Windows test job runs the generated picture tests with `cargo test`.
These cover the two pixel conversions, VP8 with and without encryption and,
where installed, the system H.264 decoder with LiveKit frames. They never
capture the desktop. To check the picker on Windows 10 (1903+) or 11, use a
test call and a window with no private information. Cancel the picker first,
then share the window, resize it and close it. Check the picture on a second
client and check that the border goes away. Repeat with a monitor and Stop
sharing. Disconnect mid-share and check that reconnecting asks you to choose
again before anyone can see your screen.

Added a library? `python3 tools/licences.py x86_64-unknown-linux-gnu` collects the
licence texts for a release, and says if one is missing.

## Where things are

| File | Does |
| --- | --- |
| `src/app.rs` | State, input, and what each click does |
| `src/app_tests.rs` | Tests of what the app does with events, without a server |
| `src/view.rs` | Layout and drawing |
| `src/accounts.rs` | The accounts signed in here, their files, and changing between them |
| `src/instance.rs` | The address of the Fluxer server, choosing another, and the settings of each account |
| `src/admin.rs` | Server settings and moderation |
| `src/admin/desk.rs`, `kit.rs` | What waits to be saved there, and what the pages are made of |
| `src/admin/overview.rs`, `roles.rs`, `channel.rs`, `make.rs`, `perms.rs` | The pages of a server, its roles and channels, new channels, and what each permission is called |
| `src/report.rs` | Reporting messages, people and servers to Fluxer |
| `src/order.rs`, `src/log.rs` | Moving channels and roles, the audit log |
| `src/threads.rs` | Threads and forums |
| `src/polls.rs` | Polls: counting, drawing, who voted and the form |
| `src/friends.rs` | Friends, requests and blocks |
| `src/inbox.rs` | Recent mentions and unread channels |
| `src/join.rs` | Invites, new servers and the public list |
| `src/group.rs` | Group direct messages |
| `src/folders.rs` | Server folders and the order of servers |
| `src/haul.rs` | Dragging servers, channels, roles and the edges of lists |
| `src/judge.rs` | The window to time out, kick or ban someone |
| `src/modview.rs` | The mod view: what happens in a server, and one person's card |
| `src/me.rs` | Your own settings and profile |
| `src/here.rs` | Your profile in one server |
| `src/keys.rs` | Keyboard shortcuts |
| `src/notify.rs` | Muting and notification levels |
| `src/notes.rs`, `src/devices.rs` | Private notes, signed-in devices |
| `src/streamer.rs` | What streamer mode hides |
| `src/server.rs`, `src/webhooks.rs` | Server settings and stickers, webhooks |
| `src/text.rs` | Message formatting, text shaping and fonts |
| `src/syntax.rs` | Colours in code blocks |
| `src/system.rs` | Lines that Fluxer writes itself: joins, pins, calls |
| `src/compose.rs`, `src/mention.rs` | Drafts, sending and retrying, completion |
| `src/attach.rs`, `src/dnd.rs` | Files waiting to be sent, dropping them on Wayland |
| `src/forward.rs`, `src/save.rs` | Forwarding messages, saving files |
| `src/polls.rs` | Polls |
| `src/notices.rs` | The strips above a channel |
| `src/undo.rs`, `src/textmenu.rs` | Undo in every field, the menu of what is being written |
| `src/find.rs` | Search filters, and what is offered while typing them |
| `src/links.rs`, `src/jump.rs` | Links that lead out, links that open here |
| `src/ask.rs` | Asking for names and roles without going over the limit |
| `src/translate.rs` | Translating messages on screen, and how much is asked of the translator |
| `src/sendtr.rs` | Translating what is being written |
| `src/translate/words.rs` | What stays here when a message or draft is translated |
| `src/translate/plain.rs` | Telling plain English without asking anyone |
| `src/tips.rs` | Who reacted |
| `src/icons.rs` | Icons and their names |
| `src/motion.rs` | Scrolling and popups that glide |
| `src/watch.rs` | Screen and camera tiles, size, zoom and floating |
| `src/watch/overview.rs`, `shots.rs`, `upload.rs`, `graph.rs`, `tones.rs` | The voice overview, previews of streams and of our own, the sound graph, the colours of the boxes |
| `src/view/profile.rs` | The profile card and page |
| `src/os/awake.rs` | Keeping the computer and the screen on |
| `src/os/camera.rs` | Linux camera names, format choice and capture |
| `src/calls.rs` | Joining, ringing, and who is in which call |
| `src/stage.rs` | Stage channels |
| `src/talk.rs` | Push to talk, the own loudness, trying the microphone |
| `src/sounds.rs` | When the program makes a sound of its own |
| `src/voice/` | The call itself: connection, encryption, microphone and speakers |
| `src/denoise.rs` | Noise removal. `tools/voice_model.py` makes its weights |
| `src/echo.rs` | Takes the speakers out of the microphone |
| `src/net.rs` | REST calls and the gateway |
| `src/images.rs` | Picture cache and animation |
| `src/model.rs` | What Fluxer sends |
| `src/theme.rs`, `src/prefs.rs` | Themes, synced favourites |
| `src/tint.rs`, `src/maker.rs` | Contrast and colour sums, making and sharing themes |
| `src/os/` | Everything that depends on the system: `linux.rs` and `pulse.rs`, `mac.rs` and `coreaudio.rs`, `unix.rs` for both, and the rest for Windows |
| `src/window.rs`, `src/script.rs` | The real window, and the one for tests |
