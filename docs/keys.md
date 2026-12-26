# Keys

These are the keys as shipped. Change them in Settings, under Keys. Copying,
pasting, Up, Shift+Enter and Esc stay as they are.

| Key | Action |
| --- | --- |
| Ctrl+K | Find a channel, person, command, setting or draft |
| Ctrl+/ | List all shortcuts |
| Alt+Up, Alt+Down | Previous and next channel. With Shift only unread ones, with Ctrl servers |
| Shift+PageUp | First unread message |
| Alt+Enter | Mark the selected message as unread |
| Ctrl+Tab, Ctrl+Shift+Tab | Next and previous tab |
| Ctrl+Shift+I | Inbox: mentions and unread channels |
| Ctrl+F | Search messages. Filters such as `from:@me`, `has:` and `during:` are offered as you type |
| Ctrl+Shift+U | Show or hide the member list |
| Ctrl+Shift+M | Mute or unmute yourself in a call |
| Ctrl+Shift+D | Deafen: hear nobody and be muted |
| Right Ctrl, held | Speak, with push to talk on. Pick another key in Settings, Voice |
| Ctrl+C | Copy the selected text |
| Ctrl+S | Saved media |
| Ctrl+G | GIFs |
| Ctrl+E | Emoji |
| Ctrl+, | Settings and your profile |
| Ctrl+T | Themes and sizes |
| Ctrl+Plus, Ctrl+Minus, Ctrl+0 | Zoom, also Ctrl+scroll |
| Alt+Left, Alt+Right | Back and forward, also the side mouse buttons |
| Up | Edit your last message |
| Ctrl+Enter | Post the poll you are writing. Tab and Enter move between its fields |
| Shift+Enter | New line. In a list or quote it continues it |
| Ctrl+Z, Ctrl+Shift+Z | Undo and redo what you write. Ctrl+Y also redoes |
| Ctrl+B, Ctrl+I, Ctrl+U | Bold, italic or underlined, for what you selected or type next |
| Ctrl+Shift+S, Ctrl+Shift+E, Ctrl+Shift+P | Struck through, code, or a spoiler |
| Tab, Shift+Tab | Move between everything you can click. From the text box, Shift+Tab goes to the messages |
| Arrows, Enter | Move in lists and menus, and choose. Shift+Enter does what a right-click would |
| Ctrl+Tab | Leave the fields of a form for its buttons |
| Ctrl+Enter | Send a forwarded message to the places you ticked |
| Esc | Close, or cancel a reply or edit |
| Ctrl+Q | Quit |

In an open picture or video:

| Key | Action |
| --- | --- |
| Left, Right | Previous and next picture |
| Ctrl+C | Copy the picture |
| Space or K | Play or pause |
| M | Sound on or off |
| F | Fill the window |

Camera controls are on the call bar and in its menu. Esc leaves full-window video.
Streamer mode has no key until you give it one.

Changed keys are kept in `~/.config/nyxr/config.toml`, where they can also be
written by hand. An empty value takes a key away:

    [keys]
    find = "ctrl+p"
    streamer = "ctrl+shift+s"
    saved = ""

Middle-click or Ctrl+click a channel to open it in a tab. Middle-click a tab to close it.

Click a name or avatar for the profile. Double-click a word or drag to select
text. Right-click messages, people, channels, categories, servers, GIFs and
waiting files for more.
