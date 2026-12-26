# Changelog

## Unreleased

**Getting around**

- Ctrl+K now finds commands, settings pages and unfinished drafts besides channels and
  people, and puts the places you visit most first.
- Move with the keyboard: Alt+Up and Alt+Down for channels, with Shift for unread ones
  and with Ctrl for servers. Shift+PageUp goes to the first unread message.
- Ctrl+/ lists every shortcut and can be searched.
- Tabs for channels. Middle-click or Ctrl+click a channel to open one. They are still
  there after a restart.
- Back and forward return to the message you were reading.
- Jump to any date from the menu of a channel or message.
- Filter and sort search results with the mouse.
- Unread channels and servers outside the visible part of a list are pointed out.

**Messages and media**

- Tables, alerts, nested lists and all of Fluxer's timestamps are shown as they should
  be. Eleven more groups of programming languages have colours.
- Long messages and code are folded, with "Show more". Code has a copy button.
- Undo and redo while writing. Lists continue on the next line, and text that is too
  long can be sent as a file.
- Rename and reorder files before you send them.
- A paste or a chosen file never ends up in another channel when you move on while it
  loads.
- Copying a selection keeps covered spoilers covered.
- Start a message with `@silent` to send it without a notification.
- Recent emoji, and a skin tone that follows your account.
- Look through the pictures of a channel with the arrow keys, and copy one with Ctrl+C.
- A video can float above the chat while you go elsewhere. Drag it, resize it, or play
  it at 0.75 to 2 times the speed.
- Small text files can be read in the chat. Forums can show their posts as a gallery.
- Files over 100 MB also work in the first message of a forum post.
- Gifts show what they are and until when they can be used.

**Calls**

- Choose how sharp and smooth your shared screen is, up to 2160p and 60 frames a second
  where the server allows it. You can change it while you share.
- Share a Mac's sound along with its screen, from macOS 13 on.
- See who is watching your screen.
- Mute a person or a stream only for yourself, turn the whole call up or down, and bring
  quiet voices up.
- Change your microphone or speakers during a call.
- Everyone in a call has a tile, with or without a camera.
- The call bar shows how long the call has lasted and its delay.
- Ring somebody again who didn't answer.
- Push to talk no longer repeats the end of what you said, and lets go when you pick
  another key while you hold the old one.
- An incoming call rings as loud as you set your sounds.

**Servers**

- Pick your own roles where a server offers them. Managers can set up what is offered.
- View a server as one of its roles, and copy permissions between channels.
- Change a server's pictures and invite card, pause its invites, and choose who can read
  older messages.
- Sort and filter the member list, and combine filters in the audit log.
- Follow announcement channels. Hide muted channels. Mark a whole category as read.
- Name emoji and stickers before you upload them.
- Changing permissions, stickers or privacy keeps what somebody else, or you on another
  device, changed a moment earlier.
- The permission to see a channel's members can now be changed.
- Search public servers by language and tags.

**People**

- Write to someone right from their profile.
- Pin and close direct messages. Friend nicknames are used everywhere.
- See who is in a call, on camera or sharing a screen.
- Group links that last a day, a list of a group's invites, and leaving quietly.

**Your account**

- Sign out your other devices, and see and remove the apps that have access.
- Choose your badges, linked accounts, time zone, and who may see them.
- Choose for each server who can send you direct messages.

**Look and feel**

- Eight new themes: Porcelain, Orchard, Gelato, Print, Phosphor, Kiln, Soundings and
  Cabaret. Try one from Ctrl+T, then keep it or undo.
- Follow the light or dark setting of your system, with a theme for each.
- A new Chat page in Settings: compact messages, space between them, 12 or 24 hours,
  seconds, role colours and more.
- Reduced motion follows your system, or can be set by hand.
- Smoother scrolling and typing, and GIFs no longer hold up the rest of the window.
- Risky choices come last in every menu.

**Your desktop**

- A notification opens its exact message. On Linux and macOS you can also reply from it
  or mark the message as read, where the desktop supports it.
- Do not disturb on your system is respected.
- An optional tray icon, starting at login, and a count on the app icon.
- The window comes back where it was, and starting nyxr twice shows the one that runs.
- Fluxer links can open in nyxr. It goes straight to places you are in, and asks about
  anything else.
- Streamer mode also hides drafts, nicknames, activity and more kinds of invite links.
- On Windows: drop files from Explorer, a real Save As dialog, and a title bar in the
  colours of the theme.
- On macOS: the usual menus, and updates that install themselves.
- An update keeps the version before it, in case you need to go back.
- Notifications work again on older systems such as Ubuntu 22.04.
- Text from input methods, for Chinese or Japanese for example, is shown while you
  compose it on Windows and macOS.

The new parts for Windows and macOS have not been tried on real desktops yet. Please
open an issue if something is wrong.

## 0.5.1

**New**

- Videos play right in the chat, with sound, seeking, volume and a large view. Videos
  above 1080p, and formats your system can't read, still open in another app. On
  Windows and macOS this has not been tried on a real desktop yet.
- A small preview of your screen while you share it. It pauses while nyxr isn't the
  window you are using.
- A button for the volume of the stream you watch. It is also in the menu of whoever
  shares.
- How many people are online and offline is shown under a server's name.
- A shorter README. The manual is now in `docs`.

**Calls**

- When a session ends, nyxr leaves the call and lets go of the microphone.
- Screen sharing is only offered once the call is connected, and where you may share.
- Nobody looks like they're talking while a call reconnects.
- The volume of a stream works when its sound comes in as a microphone.

**Fixes**

- One rare symbol, in the name of a channel for example, no longer keeps hundreds of
  font files in memory.
- Signing in to another account starts clean: nothing from the last one stays open, and
  nothing it asked for is sent or shown.
- Editing a message that someone deletes brings back what you were writing before.
- Deleting the open channel closes its topic and pins.
- Stickers and emoji that you can't use in a channel are no longer offered there.
- Ctrl+Shift+E takes the marks off a selected block of code instead of adding more.

## 0.5.0

**Calls and sharing**

- Send your camera on Windows 10 and 11, up to 720p and 30 frames a second. Only
  your own preview is mirrored. On Windows N, install the Media Feature Pack.
- Share the sound of your other apps along with a screen, on Linux and Windows 11.
  The call itself is left out, and you can turn the sound off without stopping the
  picture. On Windows this has not been tried on a real computer yet.
- On macOS, watch cameras and shared screens, send your camera, and share a screen or
  window from macOS 12.3 on. This was built without a Mac at hand: please open an
  issue if something is wrong.
- Click the number of listeners on a stage you are in to see who they are.

**Messages**

- Record a voice message, listen to it, and then send it or throw it away. Recording
  stops when you leave the window.
- Play voice messages, WAV and Ogg Opus files in the chat. Click the bars to move to
  another place.
- Make text bold, italic, underlined, struck through, code or a spoiler with the
  keyboard. **The inbox moved from Ctrl+I to Ctrl+Shift+I, and the member list from
  Ctrl+U to Ctrl+Shift+U.** All of these can be changed under Keys.
- Paste a link over selected words to turn them into a link.
- Three quick reactions on the message under the pointer: your favourites, then the
  ones you use most. Turn them off in Settings.
- Send `+:wave:` to react to the last message, or to the one you are replying to.
- Type `/sticker` and a word to find a sticker without opening the picker.
- All of Fluxer's own commands, such as `/me`, `/nick`, `/msg`, `/gif` and `/ban`,
  with suggestions while you type.
- Bookmark messages from their menu. They follow your account, and the inbox lists
  them, with a copy of what they said.
- Add a comment when you forward a message, except where slow mode prevents it.
- Send files over 100 MB, with progress and a way to cancel, where the instance
  allows it.
- Choose whether a reply mentions its author. Shift-click Reply to leave the
  mention out. People's own wishes about this are followed.
- Hide or show the link previews of a message, where you may.

**Finding things**

- Search with `from:@me`, `mentions:@me`, ranges of dates such as
  `during:2026-12-01..2026-12-24`, kinds of authors and previews, and
  `sort:relevance`.
- Search your friends, requests and blocked people, and see who is online.
- Read older pinned messages. Pick a recent search again, or clear them. They stay
  on this computer, and signing out removes them.
- Click a channel's topic to read all of it, with links and emoji.
- Filter public servers by category.

**Servers and people**

- Set how long you appear as away or busy, and put an emoji in your status.
- Choose how long an invite lasts, how often it works and whether it makes people
  members for good. Send it straight to a friend.
- Choose which channels show unread badges, apart from which ones notify you.
- For each server, choose whether role mentions and `@everyone` reach you, and
  whether your phone gets notifications. Change how long a mute lasts.
- Groups show who owns them, and the owner can hand one to another member.
- Channels for adults ask before they open, and stay shut where your account may
  not see them.
- Private notes keep their line breaks.

**Around the app**

- Use the keyboard everywhere: Tab, the arrows and Enter reach buttons, menus,
  messages and pickers. Questions start on the safe answer.
- Nyxr opens without a connection and connects when there is one.
- History that failed to load can be asked for again in place.
- Typing takes about a quarter of the processor time it did.
- Shared screens and cameras take less work to draw at half size, and pictures that
  move stop while the window is hidden.
- Small windows keep the buttons, menus and settings within reach, and long menus
  scroll.
- Muted channels are easier to read, and still dimmer than the others. In a muted
  server or category, only the channels you muted yourself are dimmed.
- Clearer words for signing in, for codes that expired or were declined, and for
  empty conversations and searches.

**Fixed**

- Fixed: after a lost connection, messages could appear twice, out of order or not
  at all, and a sent message could seem to be still on its way.
- Fixed: the member list said "Loading" forever where you may not see the members.
- Fixed: names written from right to left could cover the text beside them.
- Fixed: a call kept an old microphone or picture after a move to another channel or
  a change of permissions.
- Fixed: cameras and shared screens got stuck after quick switches or a missing
  answer from the voice server.
- Fixed: some Linux cameras had good pictures refused.
- Fixed: notification settings showed the wrong level for servers left at their
  default.

## 0.4.0

- Runs on macOS, on Apple silicon and Intel: an app with its own notifications, file
  dialogs, shortcuts with Command, and calls through CoreAudio. Screens and cameras
  don't work there yet, and hardly anyone has tried it: please open an issue if
  something is wrong.
- Fixed: the local time on an open profile stood still.
- Watch up to four cameras at once in calls and voice channels. Click a
  picture for a larger view, or float the grid over the chat.
- On Linux, choose a camera and send video while sharing a screen. Only
  your own preview is mirrored. This has only been tested with generated video, not
  with a real webcam yet: please open an issue if yours doesn't work.
- Settings, server settings and moderation windows line up like the rest.

## 0.3.0

**Moderation and servers**

- Time out, kick or ban from one window, with a reason, a length and what else is
  known about the person. A timeout or ban can be undone right away.
- Server settings are sorted into groups. Roles, permissions and channels take
  fewer clicks.
- Report a message, person or server to Fluxer.

**Drag things around**

- Channels, categories and roles, if your roles allow it.
- Servers, to put them in order. Drop one on another to make a folder.
- The edges of the channel list and the list of people. A double click sets the
  width back.
- A screen you watch: float it, move and resize it, zoom with the wheel.

**Chat**

- Whoever writes to you directly shows up below the messages button until you
  have read it. That button now opens your last conversation.
- Animated profile pictures move while you point at the person, and on profiles.
- Replies show more clearly who and what they answer.
- A double click in a text field takes the word, a third the line, and shift
  extends the selection.
- A message that mentions you, one of your roles or everyone is highlighted as a
  whole. Roles were missing before.
- GIFs keep their speed. Those scrolled out of view used to slow down the others.
- Removing a favourite GIF asks first.
- Muted channels are dimmer.
- Favourite emoji and stickers, shared with your Fluxer account: right-click one in
  the picker.
- Hold shift over a message for a button that deletes it at once.
- The buttons over a message stay while the pointer is on them. Before, the message
  above took over halfway.
- Profile pictures can be round or square, whatever the theme says.
- `:heart:` and other emoji names from messages turn into emoji.
- Text, pictures and buttons line up better all over the window.
- Messages fade in the same way when you go back to a server.

**Calls**

- Share a screen or window, without its sound, on Linux and Windows.
- Watching a shared screen also works on Windows. Both need Windows 10 version 1903
  or later there. They are new and nobody has tried them on a real Windows computer
  yet, so please open an issue if something is wrong.

**Linux**

- Copy and paste work on Wayland without `wl-clipboard`.

## 0.2.0

- Watch the screen that someone shares in a call: press "live" next to their name.
  It is shown above the chat or in the whole window. Linux only for now.
- Press the middle mouse button and move the pointer to scroll. A click, a key or
  the wheel ends it, and so does letting go after moving.
- Noise removal has a strength, so that some of the room can stay.
- Drag people to another voice channel, or yourself to join it.
- Pinned messages open below their button and no longer replace the list of
  people. A second click closes them.
- Official builds can update themselves. Open What's new to read the changes
  and restart when you're ready.

## 0.1.0

The first release, for Linux and Windows. It is young: expect rough edges, and
please report them. Windows has been tried much less than Linux.

**Chat**

- Servers, direct messages, group chats, threads, forums and polls.
- Replies, edits, reactions, forwarding, files, pictures, GIFs, stickers and
  emoji. Paste or drop files on the window, with previews and descriptions.
- Unsent text stays with its channel. A message that could not be sent waits for
  you to try again.
- Search with filters that complete while you type, pinned messages, an inbox
  for mentions, and marks for everything unread.
- Favourite channels and saved media, shared with your Fluxer account.

**Calls**

- Voice channels, calls and stages, with noise and echo removal on your computer.
- Push to talk, a volume for each person, and a choice of microphone and speakers.
- Calls also get through networks that block UDP, if the voice server offers that.

**People and servers**

- Friends, full profiles, private notes, and who is online, away or busy.
- Join, find and create servers, and manage them as far as your roles allow:
  roles, channels, invites, bans, emoji, stickers, webhooks and the audit log.
- Mute anything for a while or for good, and choose what notifies you.

**Looks**

- Eight themes, or your own from three colours, with separate sizes for text,
  emoji and reactions.
- Short, cheap movements that follow the refresh rate of your screen. They can be
  turned off.

Not in it yet: video and screen sharing. The README has the full list.
