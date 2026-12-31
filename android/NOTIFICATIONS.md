# Messages while the window is closed

With "Stay connected in the background" on, nyxr keeps the signed-in gateways open
and shows a quiet foreground notification. The setting is on by default. Without a
push provider the socket is the only way to hear about messages and calls promptly.
Android can still suspend network access in Doze, or stop the process. Opening nyxr
starts it again.

On Android 14 and later this uses [specialUse](https://developer.android.com/develop/background-work/services/fgs/service-types#special-use).
The person can see and stop the ongoing connection. It has no scheduled end and no
more specific type fits. Remote messaging is for transferring messages between devices
when switching devices. Data sync is for finite transfers and has a
[six-hour limit](https://developer.android.com/develop/background-work/services/fgs/timeout)
in 24 hours for apps targeting Android 15 and later. The manifest declares why the
service runs. Google Play would review that use if submitted.

The session thread owns the app. Each NativeActivity forwards input and lends it a
window until Android takes that window back. While hidden it waits for gateway events,
replies and call deadlines. A default network change wakes all the gateways. Turning
the setting off closes them while hidden, leaving the session available on return.

## Checking against the fake server

After signing in, press Home. POST a JSON object with `content` and an optional
`dm` (0, 1 or 2) to `/incoming` on the mock. The result gives the channel and
message IDs and the number of open gateways. Check the reply in `/log`, including
the referenced message. A POST of `{}` to `/api/v1/channels/CHANNEL/messages/MESSAGE/ack`
with the mock's `Authorization: mock-token` header simulates reading elsewhere.
An older read mark should leave a newer notification alone. Repeat after swiping
nyxr out of Recents. With the setting off, check that the connection count drops
to zero and recovers when the window opens.

For an idle reading, swipe the app away and sample the user and system ticks
(fields 14 and 15 of `/proc/PID/stat`) twice, one minute apart. Use `run-as` with
a debug build. Divide the difference by `getconf CLK_TCK`. Check the process ID
did not change and the mock logged a gateway heartbeat in that minute.
