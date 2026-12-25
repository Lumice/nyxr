# Changelog

## Unreleased

- Watch the screen that someone shares in a call: press "live" next to their name.
  It is shown above the chat or in the whole window. Linux only for now.
- Pictures show whether someone is online, away or busy, each with a shape of its
  own. Themes can set the colours `online` and `idle`.
- A profile shows what is already known at once, and the rest comes in smoothly.
- Search offers its filters, people, channels and values while you type. New
  filters: mentions, before, after, on, pinned, link, filename, ext and order.
  "-" before one leaves out, and quotes find an exact phrase.
- Six more themes: `plain`, `page` (light), `pitch` (true black), `beacon` (high
  contrast), `carbon` and `tram`. The list shows a sample of each.
- Make a theme from three colours in the settings, with a colour picker and the
  whole window as preview. Edit, rename, delete, copy and paste your own themes.
- Colours of roles are made readable on the theme you use, and a font that isn't
  installed is replaced by one of the same kind.
- An inbox (Ctrl+I): recent mentions with filters for @everyone, roles and this
  server only, and unread channels. Mark them read or remove them.
- Join a server or group chat by invite link or code, with a preview. Invite
  links in messages show as cards.
- Create a server with a name and picture, and search and join public servers.
- Group chats: create, add and remove people, rename, change the picture, leave.
- Server folders and the order of servers follow your account. Servers and
  folders can be moved up and down.
- Webhooks: list, add, rename, give a picture, move, copy the address and
  delete them, from the server settings or a channel's menu.
- Private notes about people, shown on their profile and kept by Fluxer.
- Keyboard shortcuts can be changed in Settings and in config.toml.
- A profile for each server: nickname and picture, and where the account may
  have them, banner, pronouns, colour and about text.
- Mute a server, category, channel or direct chat for a while or for good, and
  choose all messages, only mentions or nothing for channels and categories.
- Categories have a right-click menu.
- The Account page lists where you are signed in.
- Streamer mode.
- Server settings: who may write, the media filter, default notifications, the
  channel where new members are announced, the server's own invite link, and
  stickers.
- Polls: answers with emoji, bars and shares, the time left, and votes that
  show at once. Hidden results and anonymous votes stay hidden. See who voted,
  in pages, where Fluxer allows it. Make a poll from the + beside the message
  box; a half-written one is kept until you post or discard it. End your own
  early. Search, pins, replies and notifications name the poll.
- The "Create polls" permission of a role can now be changed.
- Forward messages to other channels and people, and see where forwarded ones
  came from.
- Unsent text, the reply it belongs to and waiting files stay with their
  channel. Text and replies are also there after a restart.
- A message or edit that could not be saved stays, with retry, edit and remove.
- Links to channels and messages inside Fluxer open in nyxr. "Copy link" for
  channels, threads, posts and messages.
- Attach by paste or drag and drop, several files at once, with previews.
  Descriptions, spoiler covers, upload progress, the instance's size limit
  checked before upload, and saving received files.
- Colours in code blocks.
- Every kind of system message Fluxer has is written out as a sentence.
- Completion for roles, channels, `@everyone` and `@here`, following your
  permissions. Other servers' emoji only where you may use them.
- Voice channels and calls: join, mute, deafen, ring a friend, see who talks, a
  volume for each person, and a choice of microphone and speakers. As their roles
  allow, moderators can mute people, move them or take them out.
- nyxr runs on Windows 10 and 11.
- Noise removal for your microphone. It runs on your computer.
- Buttons have icons. Rest the pointer on one for its name and key. Settings, Look
  brings the words back.
- Scrolling with a wheel glides, new messages push the others up, and menus and
  windows fade in. Nothing runs while all is still, and it can be turned off.
- A star on posted GIFs, pictures and videos saves them, and shows which are
  saved already.
- A switch for autoplay in the GIF and favourites windows. It counts everywhere.
- A slider for how loud each person is.
- Fixed: selecting in one paragraph also marked the others of the message.
- Echo removal: without headphones, the others no longer hear themselves.
- Push to talk, with a key of your choice while the window has focus. Channels that
  ask for it get it by themselves.
- Calls get through networks that block UDP, over TCP or a relay with TLS.
- How loud others hear you can be set, and the microphone tried without playing it.
- Stage channels: listen, raise a hand, accept or decline an invitation to speak.
  Whoever runs a stage can start and end it, invite people and move them back.
- Short sounds for muting, deafening, joining, leaving, people who come and go, a
  call that breaks off, and new messages. Calls and messages each have a switch,
  and there is a volume for both. Others never hear them.
- Threads: start them from a message or on their own, follow, mute, rename,
  archive, lock and delete them, and find archived ones.
- Forums: posts with tags and pictures, sorting, search, and writing new posts.
- Friends: add, accept, nickname and remove, with who is online. Messages of
  blocked people are folded away and never notify.
- Channels and roles can be moved, and each channel can allow or deny what a
  role may do there.
- The audit log.
- Slow mode shows how long to wait, and holds your message until then.
- Member list with roles, who is online and what they are doing.
- Message search with `from:`, `in:` and `has:`. A result opens the
  conversation at that message, and history now loads in both directions.
- Pinned messages; pin and unpin.
- Text can be selected across messages and copied.
  Two clicks select a word, three all of the text.
- Server settings: roles and permissions, channels, invites, bans and emoji.
- Kick, ban, time out, change nicknames and roles, delete messages of others.
- A settings window: edit your profile with a live preview, status and status
  text, themes and sizes, notifications, privacy, account.
- Full profiles with tabs for the servers and friends you have in common.
  Pictures and banners open large.
- Right-click a name, picture or mention for the menu of that person. User and
  message IDs can be copied from every message.
- GIFs, stickers and emoji can be kept still, which saves memory.
- Pasting works in every text field.
- Rest the pointer on a reaction to see who reacted.
- Channels with something new light up in muted servers too, and stay in sight
  when their category is folded. Only muting the channel itself dims it.
- The sidebar shows who is typing in other channels, and the names
  under the composer have the colour of their role.
- Role colours stay when you leave a server, and are asked for again when
  Fluxer drops the question.
- A server opens at the channel you were last in, also after a restart.
- Profiles always show the current roles, and everyone who types has a name.
- Pictures zoom: wheel, click, drag, `+`, `-`, `0` and the arrow keys.
- A bar says how many messages are new above and leads to the first one.
  Messages that arrive while you are away get a "new" line too.
- Messages can be marked as unread.
- A link whose text is not its address says where it leads before it opens. You
  can choose to always open a site. The list is shared with your Fluxer account.
- Linked videos play through Fluxer, so the other site doesn't see your address.
  Where that can't be done, nyxr asks first.
- Fixed: a small file could take hundreds of MB as a picture, or freeze the
  window. Animations that are too large stand still, and only as many run at the
  same time as fit in memory.
- Fixed: a picture without a size, and an odd answer from the server, could end
  the program.
- Fixed: names with hidden characters could take two lines or read backwards.
- Signing out also ends the session at Fluxer and deletes the saved pictures.
- Releases include the licence texts of the libraries inside nyxr.
- Fixed: echo removal stopped working during a call when the microphone and the
  speakers are separate devices.
- Fixed: someone could be heard 300 ms late for the rest of a call after their
  microphone had paused.
- Fixed: a microphone or speaker that hangs can now be replaced during the call.
- Fixed: a text with many different Chinese characters could freeze the window
  for seconds, and clicking around for long while offline could too.
- Fixed: saved pictures could take any amount of disk space until the next start.
  Their folder is now closed to other users.
- Fixed: `install.sh` put a relative `PREFIX` in the wrong place.
- Fixed: channels you had never opened did not show as unread, and a timed mute
  went on after its end.
- Fixed: channels you can't write in looked as if you could. nyxr now follows
  the permissions of each channel, and timeouts.
- Fixed: role and nickname changes did not show until a restart.
- Fixed: after a short loss of connection, a large server could stay silent
  until you opened it again.
- Fixed: one request that Fluxer held up, such as a reaction, also held up your
  messages and the history of other channels.
- Fixed: friends who came online or left kept their old status.
- Fixed: servers notify as they are set up. Before, only mentions did, unless
  you had chosen something yourself.
- Fixed: highlights under the pointer stayed behind or didn't show.
- Fixed: a channel left scrolled up kept every new message in memory.
- Fixed: messages could be missing after scrolling up and back down, or at the
  end of a large server's channel that was just opened.
- Fixed: history and forum posts that failed to load are asked for again.
- Fixed: a server that Fluxer sends late now finds its place and opens.
- Fixed: people you blocked made channels unread and counted as mentions.
- Fixed: a reaction that Fluxer refuses goes away again.
- Fixed: pins of one channel stayed open in the next. Pins and search results
  now follow edits and deletions.
- Fixed: "today" stayed "today" after midnight.
- Fixed: opening a thread could pull you back after you had gone elsewhere.
- Fixed: long menus didn't fit a small window.
- Fixed: saved pictures could take more than 64 MB while nyxr kept running.
- Less work for each mouse move, and for each person who types.

## 0.1.0

First release.

- Servers, direct messages, replies, edits, reactions, files, pictures, GIFs,
  stickers, emoji, spoilers, link previews and notifications.
- Favourite channels and saved media, shared with your Fluxer account.
- Profiles with a button to send a message. Bots and webhooks are tagged.
- Themes, with `wired` and `dusk` built in.
- Separate sizes for the whole window, text, emoji and reactions.
- Back and forward with the side mouse buttons.
