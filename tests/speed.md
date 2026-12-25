# Typing in a busy server

With the default theme at 1920 × 1080, a keystroke used to redraw the whole window.
The client can repaint just the editor while the number of lines stays the same and
the suggestions are closed. It still redraws everything when text wraps, a menu
changes or the draft is taller than the nine visible lines.

The median CPU time per keystroke fell by 77%. The test found no sustained
slowdown in animation after scrolling. It showed no clear improvement in
startup, idle memory, scrolling or other repaint costs.

## Measuring it

Run `cargo build --release --locked` and then `python3 tests/speed.py` on Linux.
Pass a binary path as the first argument to test another build. Each run uses
the headless script runner, a fresh configuration and a local mock server with
500 channels and a list of 5,000 members fetched in pages.

The table gives medians and ranges from three pairs of runs on a shared Linux
machine. Both release binaries ran from the same tmpfs, one at a time. The
order was baseline first, changed build first, then baseline first. The
baseline (7746f63) and the changed build (c7f855e) include the same probes.
Wall time includes waiting for other programs.

| Measurement | Before | After |
| --- | ---: | ---: |
| First login frame, ms | 43.84 (25.01–113.88) | 30.84 (28.19–128.10) |
| Idle CPU, ms in one second | 0.1 (0.0–0.1) | 0.1 (0.0–0.1) |
| Signed in, no channel, MiB | 16.82 (16.69–20.76) | 21.07 (20.86–21.52) |
| Large server, first channel, MiB | 18.66 (18.61–22.92) | 23.26 (23.15–23.61) |
| After 20 text channels, MiB | 20.35 (19.57–24.04) | 24.71 (24.53–24.80) |
| GIFs and stickers, MiB | 22.25 (21.82–26.57) | 26.92 (26.67–27.02) |
| After scrolling 9,600 px through pictures, MiB | 25.96 (25.26–29.93) | 30.03 (29.82–30.12) |
| Typing, ms CPU per input | 0.734 (0.530–1.004) | 0.171 (0.132–0.176) |
| Hovering, ms CPU per input | 0.267 (0.179–0.280) | 0.280 (0.264–0.289) |
| Scrolling back in history, ms CPU per input | 0.700 (0.605–1.082) | 0.812 (0.665–1.117) |
| Scrolling near the newest message, ms CPU per input | 0.979 (0.614–1.014) | 0.912 (0.824–1.028) |
| 1080p, ms per full frame | 0.896 (0.544–2.557) | 0.811 (0.784–1.277) |
| 1080p, ms CPU per full frame | 0.855 (0.543–1.087) | 0.811 (0.783–0.953) |
| 4K, ms per full frame | 5.156 (1.791–7.060) | 2.326 (2.184–5.393) |
| 4K, ms CPU per full frame | 3.436 (1.791–3.498) | 2.321 (2.182–3.526) |
| 1080p with moving pictures, ms per full frame | 2.441 (0.878–3.153) | 2.755 (1.091–4.108) |
| 1080p with moving pictures, ms CPU per full frame | 1.377 (0.876–1.380) | 1.422 (1.091–1.488) |
| 500 incoming messages, ms CPU | 503.1 (333.6–534.8) | 405.3 (343.2–501.3) |
| Before scrolling, advances per picture per second | 16.58 (16.42–16.67) | 16.50 (16.08–16.58) |
| Before scrolling, ms CPU in two seconds | 189.7 (154.5–199.1) | 189.6 (185.3–195.7) |
| After scrolling, advances per picture per second | 16.57 (16.36–16.57) | 16.71 (16.64–16.71) |
| After scrolling, ms CPU in two seconds | 244.2 (230.5–248.3) | 245.0 (201.8–245.8) |

First paint starts on entry to the script runner, before discovery and font
setup. Memory includes the headless pixel buffer and sums private clean and dirty
pages after trimming. Each input and full frame figure averages 100 steps per run.
The burst includes sending the trigger and selecting message 500 when it appears.
The runner paints between gateway events, whereas a desktop may batch them.

The idle memory difference was present before typing. In three earlier
runs the same baseline binary used 20.94–21.50 MiB at idle. The reason for
the variation is unresolved. The change adds no persistent state.

The GIFs and animated WebP stickers request a frame every 60 ms. The playback
probe counts changes to each visible animation's next deadline, including loop
restarts. It does not measure what a compositor presents on a monitor.
