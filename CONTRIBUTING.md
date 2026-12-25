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
  in both `wired` and `dusk`.
- **Privacy.** The session is sent to the API and gateway only, never to the
  media host. The tour checks this.

Changed something in `src/voice/`? `tests/voice.py LIVEKIT_SERVER` holds real
calls against LiveKit on your computer, without your microphone or speakers. It
needs the `livekit-server` program and the Python packages `livekit` and `numpy`.

On a Mac, `tests/mac_app.sh nyxr.app DIR` opens an installed app against the fake
server and puts pictures of it in `DIR`. It types into the window, so leave the
keyboard alone.

## Where things are

| File | Does |
| --- | --- |
| `src/app.rs` | State, input, and what each click does |
| `src/view.rs` | Layout and drawing |
| `src/admin.rs` | Server settings and moderation |
| `src/order.rs`, `src/log.rs` | Moving channels and roles, channel permissions, the audit log |
| `src/threads.rs` | Threads and forums |
| `src/friends.rs` | Friends, requests and blocks |
| `src/me.rs` | Your own settings and profile |
| `src/text.rs` | Message formatting, text shaping and fonts |
| `src/ask.rs` | Asking for names and roles without going over the limit |
| `src/tips.rs` | Who reacted |
| `src/calls.rs` | Joining, ringing, and who is in which call |
| `src/voice/` | The call itself: connection, encryption, microphone and speakers |
| `src/denoise.rs` | Noise removal. `tools/voice_model.py` makes its weights |
| `src/echo.rs` | Takes the speakers out of the microphone |
| `src/net.rs` | REST calls and the gateway |
| `src/images.rs` | Picture cache and animation |
| `src/model.rs` | What Fluxer sends |
| `src/theme.rs`, `src/prefs.rs` | Themes, synced favourites |
| `src/mac.rs` | Clipboard, notifications, file dialog and microphone access on a Mac |
| `src/window.rs`, `src/script.rs` | The real window, and the one for tests |
