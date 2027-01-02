# Changelog

## Unreleased

- Crop profile pictures, icons and banners before saving them.

- Translate a message or a draft with Google without leaving nyxr. Turn it on for a
  channel or DM to translate messages as they come on screen.
- A first version for Android, to try: sign in, read, write, react and look around, laid out
  for a phone. Swipe between channels, chat and members.
  - Join voice calls, even without microphone access. Switch between the earpiece, speaker
    and headsets during the call. Calls continue with the screen off. Answer or decline
    from a notification, and mute or hang up there too.
  - Use the front or back camera in a call. It turns off when you leave the app.
  - Share an app or your screen, without sound. Stop sharing from the notification.
  - Watch streams and cameras. Turn the phone sideways to fill the screen or pinch to zoom.
  - Open a message or reply from its notification. To save battery, turn off "Stay connected
    in the background" under Notifications.
  - Attach photos, videos and files, take a photo, or paste a picture. Share from another
    app to a conversation and check the message before sending it.
  - Pinch or double tap a picture to zoom, swipe across for the next one or down to close.
    Save files under nyxr in Pictures or Downloads, or share them with another app.
  - Record and listen to voice messages in the chat. Videos open in the phone's player.
  - Swipe a message to the right to reply, or swipe from the left edge to see channels.
    Hold a message and choose "Select text" to copy part of it. Drag across a draft
    to select, cut or copy words.
  - Larger buttons, settings that wrap and a Mod view that fits on a phone. Turning the
    phone sideways keeps the send button and makes room for the lists beside the chat.
  - Find a conversation or choose where to share from a list that fills the screen.
  - The phone's text size, light and dark bars, and an icon for themed home screens.
- On Linux, a browser that a link in nyxr starts no longer counts as part of nyxr in system
  monitors, which made it look as if nyxr used gigabytes of memory.
- The tray icon is on from the start. If you have used nyxr before, turn it on in Settings,
  Desktop.
- Mute and deafen stay as you left them after you close nyxr.
- Emoji look the same as in Fluxer on Linux, Windows, macOS and Android. They are part of
  the program now (Twemoji, 1.6 MB), so the emoji font of your system no longer matters.
- Emoji in bold text, such as headings, are no longer black and white with some fonts, and
  hands such as ✌🏻 no longer come apart from their skin tone.
- The emoji picker no longer offers emoji that are too new for Fluxer and were boxes.
- Choose and preview a layout and theme before signing in for the first time.
- The tray icon shows when you are in a call, muted or deafened. Use its menu to set
  mute and deafen before joining a call, even with the window hidden.
- The GIF picker tries other previews when one fails, including GIFs that come as video.
- A GIF in a message can start moving after its first download fails. Other pictures
  keep loading while a slow GIF downloads.
- Right-click a GIF for more options, or rename and tag a favourite without leaving the picker.

## 0.10.1

- Going back to an account shows the chat and lists you left at once, without "Connecting".
  The last three accounts you left are kept this way until you quit.
- More room above categories in the channel list.
- "Roles" in the menu on a person also shows for people whose highest role is not below yours.
  You can give and take every role below your own highest one, as in Fluxer.
- A profile no longer stays on "Checking status…" now and then for someone who is offline.

## 0.10.0

**Several accounts at once**

- Every account you are signed in to stays connected, on fluxer.com and on other servers. Each
  notifies you by its own settings, and says which account it is for. Click a notification
  to change to that account and open the message.
- Ctrl+Shift+A, or **Switch account** in the menu on your name, shows your accounts with their
  pictures and what waits for each. Enter goes to the next one.
- With more than one account, they are also tabs at the top of the window, with what waits for
  each. "Show accounts as tabs at the top" under Interface in the settings turns them off.
- To connect only the account in use, turn off "Stay connected to my other accounts" under
  Notifications in the settings.

**Speed and fixes**

- An enlarged stream stays where you put it. In some window sizes it crept towards a
  corner by itself.
- GIFs that are large WebM or MP4 files, up to 24 MB, play in the chat instead of standing
  still like a video.
- Older messages show their date beside the time, in every layout.
- Watching streams uses much less processor time, alone and side by side,
  and the pop-out window redraws only the stream that moved.
- Moving GIFs and busy servers use less processor time: large GIFs scale down in one pass,
  and messages arriving in other channels no longer repaint the whole window.
- Scrolling, hovering and typing in long chats take less processor time.

**Mentions, emoji and search**

- Typing @ lists people with their picture, nickname and full username. The people who wrote
  last in the channel come first.
- A mention or an emoji in the message box looks as it will in the chat, also when you type a
  username or `<@ID>` by hand. Click one for the profile. Backspace turns it into the text
  that was there before.
- "from:", "mentions:" and "in:" take IDs, and so does Ctrl+K. The people offered have their
  picture and full username. "in:" begins with this channel and the ones you opened last.
- What a search finds has pages, with buttons above and below the messages, so nobody has to
  scroll back up. The mod view has the same for what someone wrote, now called "Message
  History", with how many messages there are.
- Search results, pins and the mod view show the line about what a message answers. Click it
  to go there.
- Ctrl+K shows the picture and the full username of people, and the picture of groups.
- Resting the pointer on a link shows its address.
- People a bot mentions no longer show as an unknown user while nyxr doesn't know them yet.

**Closer to Fluxer**

- Text files in messages have a card with a preview that scrolls by itself. Its buttons open
  the whole file, copy it or change the language it is coloured as. Files that expire say when.
- Thin scroll bars for servers, channels, members, messages, search results and threads. Drag
  one to go further at once.
- Crossed out text has one thin line through words, mentions and emoji. Plain words between
  two crossed out ones are no longer crossed out as well.
- The buttons in the message box lead straight from one menu to the next.
- Favourite films saved from a link show a preview.
- Videos and other files have a download button.
- A reaction of yours that a bot takes away at once no longer stays on show.
- A strip above the channel says when a server has paused its invites, when it asks its
  moderators for two-factor authentication, when your email address isn't confirmed or your
  account is limited, and what those who run Fluxer announce. You can close each one.
- Right-click what you are writing for undo, redo, cut, copy, paste and select all.
- Ctrl+Z and Ctrl+Shift+Z work in every field, such as search, not only in the message box.
- Hold Shift while you click to delete a message, revoke an invite and the like without a
  question. Channels, roles, servers and people always need an answer.
- The notice about new messages goes from side to side, so that no message shows beside it.
  It has a button to mark them as read.
- Scroll bars are darker until you use them.

**Profiles**

- The card opens beside the name you click, and covers neither the voice channels nor the
  members.
- The card and the page have a new design. The parts stand in boxes, the page has two
  columns where there is room, and badges, roles and things in common no longer look like
  one long text.
- The profile of someone who shares their screen shows a preview of it, and in the same call
  you can watch it from there.
- Servers and friends in common have their pictures on the card. Click them for the list.
- Click a username to copy it. "Copy ID" and "Copy username" are now under More.

**Server settings**

- The settings of a server look and work like Fluxer's: pages with icons on the left, and
  switches, sliders and pictures on the right. Nothing is sent until you press "Save
  changes". What you changed stays while you look at other pages, and the window doesn't
  close before you save or reset.
- Overview has the name, all pictures with a preview, where joins are announced, default
  notifications and the voice channel for people who went quiet. Moderation has who may write,
  the media filter, 18+, content warnings and two-factor authentication for moderators.
- Roles show how many people have them. A role has pages for its look, with colours, a picture
  or an emoji and an example, for its permissions, each explained and with a search, and for
  its members, where you can add people. You can duplicate a role.
- Every channel and category has settings of its own: name, topic, slow mode, threads, age
  restriction and content warning, and for voice the sound quality, room, region and devices.
- Permissions of a channel list everyone who has some of their own. Deny, leave open or allow
  each one, make a channel private with one switch, or use what its category says.
- "Create channel" and "Create category" are in the menu of a server. Choose the kind, and who
  gets into a private one. A channel can also be a link to a website. You can duplicate a channel.
- Pause invites, see the invites of one channel, transfer a server to someone else or delete
  it. The last two ask who you are first.

**Voice**

- Clicking another voice channel of the same server while in one goes there. It only ended
  the call before. If you can't get in, you stay where you were.
- Cameras above 720p work on Linux and go out smaller, such as the virtual camera of OBS. If
  that one is off, nyxr says so.
- Click the camera beside a name in your call to watch the cameras.
- The voice overview has a box for each person and one for each stream. Pick the streams you
  want to watch, up to 10 at once.
- Streams have a preview before you watch them, in the overview, in profiles and while the
  pointer rests on "live".
- The box of a person has a colour from their picture, chosen so that the picture and the
  other boxes stand out from it.
- Click an enlarged box in the overview to go back to all of them. A double click fills the
  window.
- Others can see a preview of your screen before they watch it, if you turn that on in
  Settings, Voice. It's off at first, because the preview isn't encrypted.
- The computer doesn't go to sleep during a call. While you share your screen, have your
  camera on or watch video, the screen stays on and doesn't lock either.
- A folded category shows who is in its voice channels. Rest the pointer on a picture for the
  name and the channel.
- Settings, Notifications can play the sounds of the official app instead of nyxr's own.
- People keep their pictures while the overview is in a window of its own.
- The overview can show only streams, or only cameras and streams, and put recent talkers first.
- A graph behind each picture shows how loud someone talks. It can be turned off in Settings,
  under Voice.
- Streams run much more smoothly. nyxr drew at most about 40 pictures a second and showed each
  one the moment it came. Now it shows all 60, evenly, and waits just as long as the
  connection needs: hardly at all on a good one, up to a quarter of a second on a bad one.
- Pictures that get lost on the way are asked for sooner, so that a stream no longer stops.
- On Linux nyxr shows AV1, H.265 and VP9 too, also encrypted. Before, everyone in the call got
  H.264 or VP8 because of nyxr, which is less sharp. A computer that is too slow for one of
  them goes back to those by itself, until the next call.
- Several streams side by side are drawn up to three times as fast.
- The colours of streams in BT.709 are right.
- The size of a stream and how many pictures a second are shown stand next to its volume, such
  as "1080p 60 FPS". Both follow the stream as it gets better or worse. While nothing moves
  on the screen there is only the size.
- Someone who lost their connection and came back to a voice channel no longer stays listed
  there after they leave.

**Reporting a problem**

- Settings, About has "Report a problem". It saves a picture of the window and what nyxr
  was doing in a folder, and asks what happened, what you expected and how to make it
  happen again. The ten newest reports are kept.
- "Report on GitHub" copies the report as text and opens nyxr's bug page to paste it into.
  Servers, channels and people have letters in it instead of their IDs, and the picture is
  left out, as it shows your messages. nyxr sends nothing by itself.
- A switch there puts a "Something's wrong" button beside the settings button. While it is
  on, reports also have the requests, errors and who joined or left voice in the last five
  minutes, without your session or what anyone wrote. Reporting a problem can have a key in Settings, Keys.

## 0.9.0

- Watch several shared screens side by side, up to four at a time. Press **Choose
  streams** above a stream and tick who you want to see. Each has its own volume, and it
  works in the pop-out window too.

## 0.8.2

- Watching a stream over a bad connection stops far less. nyxr gave up on what got lost
  after about a third of a second, even if the server was still sending it again, and then
  skipped pictures until a whole new one came.

## 0.8.1

- nyxr starts from the menu of desktops that don't look for programs in `~/.local/bin`,
  such as KDE on CachyOS, and its icon shows there. If yours is affected, install nyxr
  again: an update from inside nyxr doesn't change the entry in the menu.

## 0.8.0

**Pop-out streams and moving GIFs**

- Watch a shared screen or the camera grid in its own window. Move it to a second monitor
  and press F or F11 for full screen while you keep chatting. Closing it brings the
  picture back above the chat.
- GIFs that are WebM or MP4 files play in the chat without sound, like other GIFs. Click
  one to open it large. If it has sound, right-click it and pick "Play with sound". On a
  Mac only MP4 files play.
- Large animated WebP pictures and GIFs keep moving when you open them.
- Animated WebP pictures and films among your favourite GIFs move too.

**Closer to Fluxer**

- The inbox is a panel at the top right with tabs for unread channels, bookmarks and mentions.
  It shows whole messages, with the server and the channel above each. Unread channels show
  their first new messages, and can be folded, marked as read or have their notifications
  changed there. The inbox button is also in the bar above the chat. The panel opens beside the
  button that was pressed, with the tab that was open last, and the settings can hide either
  button.
- Right-click menus have icons, and are in the order Fluxer has them. The menu of a message
  begins with your most used reactions, and has new entries to translate it, publish it in an
  announcement channel and remove its reactions. "Open in Google Translate" opens that
  website, which gets the text only when you press it. The settings can hide it.
- A reaction has a menu of its own, and "View reactions" shows who used which.
- Clicking an emoji or a sticker shows its name and which server it is from.
- "Delete my messages" for channels, threads, forums, conversations and servers. It says what
  it will delete, and Fluxer asks for your password or a code first.
- Pointing at a server shows its name, how many people are there and online, and who is in
  voice or live.
- Messages that mention you stand out in a colour of their own.
- Role icons beside names, also in search results, pins and the inbox. The settings can hide
  them.
- The first reactions offered are those your account used most and lately, weighed as Fluxer
  does it. Those you give in nyxr count as well, on this computer.
- Esc marks the open channel as read and takes away the line above the new messages, once no
  menu or panel is open and no reply or edit has begun.
- Replies to pictures and other messages without text say what is in them. Forwarded messages
  look as they do in Fluxer and say where they are from.
- Who started a thread is marked, and the first message of a post has buttons to react, follow
  and copy its link. Closed and locked threads say so, in the list and in the chat.
- Announcement channels have a "Follow" button. Mute and deafen are beside your name, also
  outside calls.
- Spacing around headings, lists, quotes and code is closer to Fluxer's. The topic in the bar
  above the chat shows its formatting.
- Profiles show pronouns and can copy the username.
- Muted categories are grey, link channels have an icon of their own, direct messages are above
  the favourites, and the label for bots is beside the name.
- A reaction's number moves when it changes.

**Smaller changes**

- A profile that is open no longer appears again whenever something in it is refreshed.
- The settings can turn off "Show more" for long messages.
- Emoji are in colour in the message box and other text fields, also if a font with black and
  white ones is installed.
- What a server notifies of is in one menu, "Notifications".
- The moderator panel can be made wider by dragging its edge.
- Going to another server closes the search, the moderator panel and any open menu.
- Clicking an action in the moderator panel shows its details, with buttons to who did it and
  whom it was about.

**Several accounts**

- Right-click your name at the bottom left and choose "Switch account" to change to another
  account or add one, also on another server. nyxr stays open and doesn't ask you to sign in
  again.
- Every account has its own session, drafts, recent searches, tabs and open channels. Only
  the one in use is connected, so the others send no notifications.
- When a session ends, only that account has to sign in again. Signing out goes on with
  another account, or with the sign-in screen, instead of closing nyxr.
- nyxr asks first if switching would end a call or lose something that isn't sent yet.
- "Switch server" goes on with the account you have there. To add a second one on the same
  server, use "Add account".
- The login you have now is kept.

**Profiles**

- A profile always says whether someone is online, away, busy or offline, in words below the
  name as well as on the picture, and follows it while it's open. This now also works for
  people who aren't your friends and aren't in the open part of the member list.
- Being offline has a mark of its own there, a grey ring. "Status unknown" means that Fluxer
  doesn't tell, for example about someone you share no server with.

**Less waiting**

- Going back to another server, or to a channel after a lost connection, shows its messages
  at once, where you were reading. What changed meanwhile follows a moment later. The last
  20 conversations are kept, in memory only.
- Searching for the same again shows what was found last time until the new answer is there.
- Forums, profiles, names of linked threads and previews of text files are kept for a while,
  too, instead of being loaded each time.
- Pictures you see often stay on the disk. Before, the oldest were deleted first, even if
  they were in use. The folder may take 256 MB instead of 64, and large files at most half
  of that. Voice messages and other sound up to 8 MB are kept there as well.

**Video**

- Videos whose sound is stored far from the pictures no longer play in slow motion. nyxr
  keeps both places of the file loaded, instead of asking the server again at each step
  from one to the other.
- Video and sound no longer stutter when some pictures take long to decode. A few are decoded
  ahead now, and each is shown when it is due, not when the speakers take the next sound.
- A message that is only the link of a video shows just the video, as it already was with
  pictures and GIFs, also with several of them. As in Fluxer, the link stays if the preview
  has a title or other words, and in forwarded messages.

**Threads**

- The member list of a thread groups people by their roles, as in other channels.

**Calls and moderation**

- Someone who is in a voice channel with several devices has one row there, with how many
  there are behind the name. Click the number to list them. The device you use yourself
  stays on a row of its own.
- Someone who is both muted and deafened is shown with both signs.
- Unlocking a channel you locked brings back who could write there before, and keeps what
  else was changed in the meantime.

## 0.7.2

- Settings are easier to read: more room, groups with headings, and larger text for what
  you can choose. Buttons look like buttons, the chosen option is filled in the theme's
  accent colour, and switches look different from lists where you pick one. A button that
  opens a menu has an arrow.
- Settings are sorted into "You" and "App". Sizes, icons and movement have a page of their
  own, Interface, so the list of themes no longer hides them.
- Search all settings with "Find a setting".
- Sliders in the settings work with the keyboard: Tab to one, then Left and Right.
- Clearer words, such as "Copy theme", "Push to talk" and "Switch theme with the system".
- Server settings and other lists have the same rows. In a narrow window, buttons move
  below the text or into a menu instead of covering it. In a narrow or low window, one
  menu beside the title replaces the rows of pages.
- Right-click a link in a message to copy or open that link. The link to the message
  itself is now called "Copy message link".
- Private channels have the lock in their sign, announcements a megaphone, and tabs the
  same signs as the channel list.
- The Fluxer layout is closer to Fluxer again: banners, the buttons at the top, headings
  of the member list, people in voice channels, reactions, and channels you can't write
  in. Long messages are shown whole unless they are very long.

## 0.7.1

- Clicking a theme saves it at once. Undo in Settings, Look brings back what you had when
  you opened the settings.
- New installs choose between nyxr's look and Fluxer's before signing in.
- The Fluxer layout is closer to Fluxer's own app: direct messages come first, with the
  quick switcher, Friends and Personal notes above them. Servers show their banner,
  private channels a lock, names their role's icon, and messages their day.
- In nyxr's own layout, unread channels stand out more, private channels have a lock, and
  open folders look like folders. Large reply previews no longer cover names, and long
  channel names leave room for the topic.

## 0.7.0

**New**

- A second layout, close to Fluxer's own app: wider lists, round servers, a search field
  above the chat, and your controls below both lists. Choose it in Settings, Look. Two
  matching themes, Familiar dark and Familiar light, come with it. nyxr's own layout
  stays the default.
- Choose the fonts for the interface, for names and for code in Settings, Chat. The list
  can be searched and shows each font in its own letters. Your choice stays when you
  change themes.
- Sign in to a self-hosted Fluxer server and switch between servers without signing in
  again. Each server keeps its own settings, drafts and recent searches. If you had set
  another server by hand before, sign in to it once more.

If you go back to an older version, you have to sign in again.

## 0.6.0

**Moderation, search and writing**, mostly by JoshuuDev

- A mod view for servers where you can moderate (Ctrl+Shift+L, or the shield above the
  chat). It shows who joins and leaves, bans, and what other moderators do as it
  happens. Click anyone for their account's age, past actions, your note and all they
  wrote, shown like search results, and time out, kick, ban or delete from there or from
  the keyboard. Show only what one person does, or leave someone out, such as a busy
  bot. Esc closes it. Nothing is asked for while it is closed. Opening it the first time
  reconnects once. In servers with more than 250 members Fluxer doesn't say who joins,
  so while it is open there, that is looked up every 30 seconds. It says so when that
  doesn't work.
- Past actions can be read back as far as Fluxer keeps the log, 45 days.
- Ctrl+Enter does what the window to time out, kick or ban says.
- Search results and pinned messages show all that is in them: pictures, videos, sound,
  files, link previews and reactions. Links, names, channels and reactions in them can be
  clicked as in the chat, and a click anywhere else still goes to the message. Results
  stand below the name of their channel, which is only said again when it changes.
  Right-click one to react to it, copy it or delete it without leaving the list. Long
  ones open up on a click.
- Voice channels have a speaker before their name in the channel list.
- Slow mode is also shown below the message box when your roles let you ignore it. It
  says that you're immune.
- On Linux, videos up to 4K play in the chat instead of opening in another app.
- Videos load up to 8 MB ahead, with larger requests while they play on. 4K needs that.
- The exact time under the pointer now also says the day of the week and how long ago
  that was or how far ahead it is. It works for link previews, closed polls and lines
  such as "joined the server" too.
- Text that is taller than the message box scrolls with the wheel, or by dragging past
  its edge while selecting.
- The number below the message box counts down what still fits, from 500 characters
  before the limit on. It turns from grey through amber to red, and is negative for what
  is too much.
- Select text in the message box for buttons that make it bold, italic, underlined,
  struck through, code or a spoiler. A second press takes that away again.
- Fields of one line, such as the search for GIFs, emoji, messages and channels, have a
  real cursor. Click or use the arrows to place it, drag or double-click to select, and
  Ctrl+A, Ctrl+C and Ctrl+X work there.
- "Stop everyone from writing" in the menu of a channel is now called "Lock channel".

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

**Fixes**

- A shared screen or camera that you leave and open again no longer stays at “Waiting for the picture”. The same fault could keep its sound away.
- Emoji are no longer blank on Linux systems whose Noto Color Emoji only comes in the
  newer COLRv1 format, such as Fedora. Another emoji font, such as Twemoji, is used.
- The members in the server settings no longer stay away until you search for someone.
  Fluxer refuses an empty search.
- Pictures, videos, sound and files whose name has letters such as é or Ж no longer
  fail to load, play or save. Pictures said "Preview unavailable".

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
