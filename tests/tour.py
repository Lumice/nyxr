#!/usr/bin/env python3
"""Walks the real client through a fake Fluxer without opening a window.

Usage: tour.py [--bin target/debug/nyxr] [--only NAME] [--skip NAME] [--out DIR] [--jobs N] [--shard K/N] [--list]
Every file in tests/tours runs at the same time, each with its own server and
settings. A tour fails if the client crashes, a partial repaint differs from a
full one, a request is wrong or missing, or the session reaches the media host.
`--only screens --out docs` makes the pictures in the README.
"""
import argparse, concurrent.futures, json, os, pathlib, re, socket, subprocess, sys, tempfile, time, urllib.request

HERE = pathlib.Path(__file__).resolve().parent
# Requests each tour has to make: a pattern for "METHOD path body".
EXPECT = {
    "gifts": [r"GET /gifts/free ", r"GET /gifts/used ", r"GET /gifts/old ", r"GET /gifts/missing ",
              r"opened https://gifts.example/free"],
    "copying": [r'copied "def add\(a, b\):\\n    return a \+ b"', r'copied "Remember this\\ndef add',
                r'copied "\*\*Remember\*\* \[this\]\(https://example.org\)\\n```py'],
    "previews": [r'PATCH /channels/\d+/messages/\d+ \{"flags": 4\}', r'PATCH /channels/\d+/messages/\d+ \{"flags": 0\}'],
    "older": [r'GET /channels/\d+/messages/pins .*"before": "2026-01-02T00:00:00.000Z"'],
    "commands": [r'POST /channels/\d+/messages .*"content": "_opens the gate_"', r'POST /channels/\d+/messages .*"content": "\|\|the answer\|\|"',
                 r'POST /channels/\d+/messages .*"content": "the gate is open".*"tts": true', r'PATCH /guilds/\d+/members/@me .*"nick": "Night watch"',
                 r'POST /channels/\d+/messages .*"content": "bring the key"', r'log where private: Juniper', r'log composer invalid: "/msg @not-a-person a private note"'],
    "bookmarks": [r'POST /users/@me/saved-messages .*"channel_id": "\d+", "message_id": "\d+"', r'GET /users/@me/favorites .*"cursor": "next\+page"',
                  r'log where bookmarked: general', r'DELETE /users/@me/saved-messages/\d+ ', r'DELETE /users/@me/favorites/\d+ '],
    "connections": [r'GET /users/@me/connections .*"remaining": 2', r'PATCH /users/@me/connections/domain/test.example \{"visibility_flags": 0\}',
                    r'PATCH /users/@me/connections/domain/test.example \{"visibility_flags": 6\}', r'DELETE /users/@me/connections/bsky/did:sample ',
                    r'GET /users/@me/connections .*"remaining": 1', r'opened http://127\.0\.0\.1:\d+$'],
    "profile-badges": [r'POST /users/@me/profile-badges/preview \{\}', r'PATCH /users/@me \{"hidden_profile_badges": \["custom:99"\]\}',
                       r'PATCH /users/@me \{"hidden_profile_badges": \["custom:99", "custom:81"\]\}'],
    "time-zone": [r'PATCH /users/@me \{"timezone": "America/New_York", "timezone_privacy_flags": 2\}', r'PATCH /users/@me \{"timezone_privacy_flags": 0\}',
                  r'PATCH /users/@me \{"timezone": "Europe/Paris"\}', r'PATCH /users/@me \{"timezone": null\}'],
    "privacy": [r'PATCH /users/@me/settings \{"group_dm_add_permission_flags": 16\}', r'PATCH /users/@me/settings \{"bot_restricted_guilds": \["\d+"\]\}',
                r'PATCH /users/@me/settings \{"restricted_guilds": \["\d+"\]\}', r'PATCH /users/@me/settings \{"bot_restricted_guilds": \[\]\}',
                r'PATCH /users/@me/settings \{"restricted_guilds": \[\]\}'],
    "authorized-apps": [r'GET /oauth2/@me/authorizations .*"remaining": 2', r'POST /oauth2/@me/authorizations/revoke \{"application_ids": \["42"\]\}',
                        r'GET /oauth2/@me/authorizations .*"remaining": 1', r'POST /oauth2/@me/authorizations/revoke \{"application_ids": \["43"\]\}',
                        r'GET /oauth2/@me/authorizations .*"remaining": 0'],
    "age": [r'PATCH /channels/\d+ .*"nsfw_override": true', r'log where accepted: general', r'PATCH /channels/\d+ .*"nsfw_override": null'],
    "status": [r'PATCH /users/@me/settings .*"status": "dnd", "status_resets_at": "20.*"status_resets_to": "online"',
               r'PATCH /users/@me/settings .*"emoji_id": "5004".*"expires_at": "20.*"text": "watching"',
               r'PATCH /users/@me/settings .*"custom_status": null', r'PATCH /users/@me/settings .*"status": "idle", "status_resets_at": null, "status_resets_to": null'],
    "recording": [r'log audio preview: [01] / [1-9]', r'log audio discarded: idle', r'GET /files/voice-message.ogg',
                  r'log audio own: [01] / [1-9]', r'log audio finished: idle'],
    "external": [r"opened .*/files/test.mp4"],
    "external": [r"opened .*/files/test.mp4"],
    "movie": [r"log floating video moved: 12 12 336", r"log floating video wider: 12 12 424",
              r"log floating video away: 12 12 424", r"GET /files/test.mp4 .*bytes=0-", r"GET /files/test.mp4 .*bytes=16384-"],
    "audio-resume": [r'log audio before: 4[5-9] / 90', r'log audio resumed: (4[5-9]|5[0-2]) / 90', r'log audio away: idle'],
    "audio": [r'GET /files/voice.wav', r'GET /files/test.wav', r'log audio halfway: [345] / 6',
              r'log audio resumed: [345] / 6', r'log audio switched: [01] / 6', r'log audio gone: idle', r'opened .*/files/other.flac'],
    "keyboard": [r'log target login: Some\(\(Login', r'log target code: Some\(\(CopyText', r'copied "WXYZ-1234"',
                 r'log target start: Some\(\(View\(Favs', r'log target direct: Some\(\(View\(Dms', r'log where direct: .+',
                 r'log target older: .*MsgMenu', r'log target menu: Some\(\(Reply', r'log target forward: Some\(\(Forward',
                 r'log target back: .*MsgMenu', r'log composer reply: "a reply" reply true',
                 r'log target emoji: Some\(\(Emoji', r'log target filtered: .*nod', r'log composer picked: "a reply:nod: "',
                 r'log target status: Some\(\(Settings\(Status', r'log target typing: None', r'log composer typing: .*draft"',
                 r'log target mouse: None'],
    "first": [r'log sign-in: Sign-in declined.*new code', r'log sign-in: Code expired.*new code',
              r'log where empty: Mira', r'POST /search/messages .*"content": "absent"', r'RESULT /search/messages 0'],
    "handy": [r'log over lower: the second of two', r'log over upper half: the second of two', r'log over left it: (?!the second)', r'DELETE /channels/\d+/messages/\d+ ',
              r'log faces at first: \d+ emoji \["unicode:thumbsup", "unicode:heart", "custom:\d+:\d+"\] stickers \[\]', r'log faces one more: .*"unicode:grinning"\]',
              r'log faces as before: .*"custom:\d+:\d+"\] ', r'log faces sticker: .*stickers \[\d+\]', r'log faces round: 50 ', r'log faces square: 0 '],
    "profile-activity": [r'log where opened: Lounge'],
    "profile-message": [r'log toast failed: Not sent to Teddy', r'log toast retried: $', r'log where stayed: general', r'log composer original: "channel draft"',
                        r'log where opened: Teddy', r'POST /users/@me/channels .*"recipient_id": "1005"',
                        r'log where another: general', r'log where new: Sasha', r'POST /channels/\d+/messages .*"content": "first note\\nsecond line"'],
    "dm-nickname": [r'PATCH /users/@me/relationships/1002 .*"nickname": "Moss"', r'log where changed: Moss', r'log where cleared: Theo'],
    "dm-mute": [r'PATCH /users/@me/guilds/@me/settings .*"selected_time_window": 900000', r'PATCH /users/@me/guilds/@me/settings .*"mute_config": null, "muted": true',
                r'PATCH /users/@me/guilds/@me/settings .*"mute_config": null, "muted": false'],
    "chat-pins": [r'PUT /users/@me/channels/\d+/pin ', r'DELETE /users/@me/channels/\d+/pin ',
                  r'DELETE /channels/\d+ ', r'log where closed: unknown channel', r'log where reopened: Teddy',
                  r'log composer draft: "See you soon"'],
    "direct": [r'log playing still: 0', r'log playing one of them: 1', r'log playing left alone: 0', r'log where opened: Juniper',
               r'log where server: (?!Juniper)', r'log where direct: Juniper', r'log playing profile: [1-9]'],
    "reporting": [r'log target cancel: Some\(\(Close', r'GET /reports/flows/message .*"surface": "in_app".*"locale": "en-US"',
                  r'POST /reports/flows/message/submissions \{"channel_id": "\d+", "locale": "en-US", "message_id": "\d+", "revision_hash": "version7", "steps": \[\{"option_id": "private", "screen_id": "why"\}, \{"screen_id": "info"\}, \{"item_ids": \["address"\], "screen_id": "details"\}\]\}',
                  r'POST /reports/flows/user/submissions .*"guild_id": "\d+".*"option_id": "spam".*"user_id": "1003"',
                  r'POST /reports/flows/guild/submissions .*"guild_id": "\d+".*"option_id": "spam"',
                  r'PUT /users/@me/relationships/1003 .*"type": 2'],
    "updates": [r'GET /releases/latest ', r'GET /releases/download/v1.10.0/nyxr-v1.10.0-x86_64-(linux|windows|macos).bin.gz.sha256 ',
                r'GET /releases/download/v1.10.0/nyxr-v1.10.0-x86_64-(linux|windows|macos).bin.gz ', r'log session restart: there, pictures there, ends',
                r'log composer restored: "A draft before restarting"'],
    "inviting": [r'log where invited: Robin', r'POST /channels/\d+/invites .*"max_age": 1800, "max_uses": 5, "temporary": true',
                 r'POST /users/@me/channels .*"recipient_id": "1500"', r'POST /channels/\d+/messages .*"content": "https://fluxer\.example/relay0"'],
    "admin": [r'POST /guilds/\d+/emojis .*"name": "sky"', r'PATCH /guilds/\d+/emojis/\d+ .*"name": "sky_blue"',
              r'PATCH /guilds/\d+/roles/8000 \{"permissions": "18014398777917447"\}',
              r'DELETE /guilds/\d+/members/1004/roles/8000 ', r'PUT /guilds/\d+/members/1004/roles/8001 ', r'POST /guilds/\d+/roles .*"Night watch"', r'PATCH /guilds/\d+/roles/80\d+ .*"mentionable": true',
              r'PATCH /guilds/\d+/roles/80\d+ .*"color": 16746496', r'POST /guilds/\d+/channels .*"field-notes", "type": 0', r'DELETE /channels/\d+ ',
              r'copied "https://fluxer\.example/relay0"', r'DELETE /invites/relay0', r'PATCH /guilds/\d+/members/1003 .*"communication_disabled_until": "20',
              r'PUT /guilds/\d+/bans/1004', r'DELETE /guilds/\d+/bans/1004', r'PUT /channels/\d+/pins/\d+'],
    "dragging": [r'PATCH /guilds/\d+/channels .*"preceding_sibling_id": null', r'PATCH /guilds/\d+/channels .*"parent_id": "\d+"', r'PATCH /guilds/\d+/roles ', r'PATCH /users/@me/settings .*"guild_folders": .*"id": 1,',
                 r'PATCH /users/@me/settings .*"name": "Night"', r'log lists wide: \[300, 180\]', r'log lists again: \[232, 180\]'],
    "reactors": [r'PUT /channels/\d+/messages/\d+/reactions/nod:5004/@me',
                 r'REACTORS /channels/\d+/messages/\d+/reactions/nod:5004 .*"me": true, "count": 1',
                 r'DELETE /channels/\d+/messages/\d+/reactions/nod:5004/@me'],
    "format": [r'log composer bold: "\*\*letters\*\*"', r'log composer underline: "__letters__"',
               r'(PUT|DELETE) /channels/\d+/messages/\d+/reactions/[^: ]+/@me', r'PUT /channels/\d+/messages/\d+/reactions/blobcat:5001/@me',
               r'log composer reacted: ""', r'POST /channels/\d+/messages .*"sticker_ids": \["7002"\]', r'log composer sent: ""'],
    "muted": [r'PATCH /users/@me/guilds/\d+/settings .*"hide_muted_channels": true',
              r'POST /read-states/ack .*"channel_id": "\d+"', r'PATCH /users/@me/guilds/\d+/settings .*"hide_muted_channels": false',
              r'COUNTS /gateway \{"guild_ids": \["\d+"\]'],
    "marking": [r'log marked word: Some\("quick"\)', r'log marked line: Some\("the quick brown fox"\)', r'log marked reach: Some\("the q', r'log marked pulled: Some\("the quick brown fox"\)', r'log marked typed over: None'],
    "judging": [r'GET /guilds/\d+/audit-logs .*"action_type": "22".*"user_id": "100[1-3]"',
                r'POST /guilds/\d+/members-search .*"role_ids": \["8000"\].*"sort_by": "joinedAt", "sort_order": "asc"',
                r'PATCH /guilds/\d+/members/1003 .*"communication_disabled_until": "20[^"]*", "!why": "Spam, again"', r'PATCH /guilds/\d+/members/1003 .*"communication_disabled_until": null',
                r'PUT /guilds/\d+/bans/1003 .*"ban_duration_seconds": 604800, "delete_message_seconds": 86400, "reason": "Spam, again", "!why": "Spam, again"', r'DELETE /guilds/\d+/bans/1003 ',
                r'POST /channels/\d+/messages/bulk-delete .*"message_ids": \["\d+", "\d+"', r'POST /guilds/\d+/members-search .*"query": "sash"', r'POST /guilds/\d+/members-search .*"user_created_at_gte": \d+',
                r'PUT /guilds/\d+/bans/\d{15,} .*"reason": "Spam"', r'PUT /guilds/\d+/bans/123456789012345678 ', r'PATCH /channels/\d+ .*"rate_limit_per_user": 30',
                r'PUT /channels/\d+/permissions/\d+ .*"deny": "274877908992', r'PUT /channels/\d+/permissions/\d+ .*"deny": "0"'],
    "me": [r'copied "1003"', r'PATCH /users/@me .*"accent_color": 16746496, "bio": "First line\\nand \*a second\* one with <:nod:5004>", "global_name": "Nyx", "pronouns": "they/them"',
           r'PATCH /users/@me .*"avatar": "data:image/png', r'PATCH /users/@me .*"banner": null', r'PATCH /users/@me/settings .*"status": "dnd"', r'WS 3 .*"status": "dnd"',
           r'PATCH /users/@me/settings .*"text": "on the roof"', r'PATCH /users/@me/settings .*"expires_at": "20', r'WS 3 .*"on the roof"',
           r'PATCH /users/@me/settings .*"friend_source_flags": 0', r'PATCH /users/@me/settings .*"restricted_guilds": \["\d+"\]', r'POST .*allowed here'],
    "reading": [r'GET /channels/\d+/messages/\d+/reactions/[^/ ]+ ', r'copied "That light! :nod: Which trail is this\?"'],
    "selecting": [r'copied "Okonkwo: .*You: some code', r'copied "code"', r'copied "some code and plain words"', r'log scrolled: \d+ messages, scroll [1-9]\d\d'],
    "leaving": [r'POST /auth/logout ', r'log session before: there, pictures there, goes on', r'log session unheard: gone, pictures gone, goes on',
                r'log session after: gone, pictures gone, ends'],
    "search-tools": [r'POST /search/messages .*"sort_by": "timestamp".*"sort_order": "asc"', r'POST /search/messages .*"sort_by": "timestamp".*"sort_order": "desc"',
                     r'POST /search/messages .*"sort_by": "relevance".*"sort_order": "desc"', r'POST /search/messages .*"author_id": \["1000"\].*"channel_ids": \["\d+"\]', r'log where opened: general'],
    "tabs": [r'log where second: off-topic', r'log where first: general', r'log where reverse: off-topic', r'log where reordered: welcome',
             r'log where restored: welcome', r'log where neighbour: general', r'log where remaining: off-topic', r'log composer draft: "still writing"'],
    "edges": [r'log where still: welcome', r'log where rail: welcome'],
    "shortcuts": [r'log composer closed: "back in chat"'],
    "travel": [r'log restored: \d+ messages, scroll [1-9]\d+', r'log where forwarded: off-topic', r'GET /channels/\d+/messages .*"around"'],
    "palette": [r'log where previous: general', r'log where direct: Mira'],
    "moving": [r'log where next: off-topic', r'log where previous: general', r'log composer back: "half a thought"',
               r'log where unread: relay', r'log where server: (welcome|Mira)', r'log where returned: relay'],
    "returning": [r'log where new: welcome', r'log where chosen: logs', r'log where away: Mira', r'log where back: logs',
                  r'log strangers asked again: 0', r'log strangers back: 0'],
    "strangers": [r'log lit first: (?!.*(logs|off-topic)).*antennas.*news', r'log lit later: (?!.*logs).*news.*off-topic', r'log typing now: Ines, Rafael, Mira, Theo', r'WS 8 .*"user_ids": \["\d+"\]'],
    "carrying": [r'PATCH /guilds/\d+/members/1003 \{"channel_id": "\d+"\}', r'log moving nowhere: false'],
    "voice": [r'WS 4 .*"channel_id": "\d+".*"self_deaf": false', r'WS 4 .*"connection_id": "x.*"self_deaf": true|WS 4 .*"self_deaf": true.*"connection_id": "x',
              r'log volumes held: now \{1001: [3-5]\d\}, saved \{\}', r'log volumes loud: now \{1001: 200\}, saved \{1001: 200\}',
              r'log volumes normal: now \{\}, saved \{\}', r'log volumes silent: now \{1001: 0\}, saved \{1001: 0\}',
              r'WS 4 .*"channel_id": null', r'RTC /rtc .*access_token', r'POST /channels/\d+/call/ring ', r'POST /channels/\d+/call/stop-ringing '],
    "ringing": [r'POST /channels/\d+/call/ring .*"recipients": \["1001"\]',
                r'POST /channels/\d+/call/ring .*"recipients": \["1005", "1006"\]',
                r'POST /channels/\d+/call/stop-ringing .*"recipients": \["1005"\]',
                r'POST /channels/\d+/call/ring .*"recipients": \["1005"\]',
                r'POST /channels/\d+/call/stop-ringing .*"recipients": \["1006", "1005"\]',
                r'log cues outgoing: .*Ring'],
    "call-grid": [r'log feeds voices: \[\]', r'log tiles mixed: 5', r'log feeds mixed: \[0, 0, 0, 0\]'],
    "cameras": [r'log feeds grid: \[0, 0, 0, 0\]', r'log feeds hidden: \[\]', r'log feeds resumed: \[0, 0, 0, 0\]',
                r'log feeds focus: \[1\]', r'log feeds next: \[0, 0\]', r'log tiles direct: 1', r'log watching left: nothing',
                r'log tiles grid: 4', r'log tiles together: 6', r'WS 4 .*"self_stream": true.*"self_video": true',
                r'WS 4 .*"self_stream": true.*"self_video": false', r'WS 4 .*"channel_id": null', r'log watching closed: nothing'],
    "sharing": [r'WS 4 .*"self_mute": true.*"self_stream": true', r'WS 4 .*"self_mute": true.*"self_stream": false',
                r'WS 4 .*"self_stream": true.*"viewer_stream_keys": \["\d+:\d+:c1003"\]', r'WS 4 .*"channel_id": null'],
    "watching": [r'log watching too soon: nothing', r'WS 4 .*"viewer_stream_keys": \["\d+:\d+:c1003"\]', r'log watching opened: Waiting 0x0', r'log watching made smaller: Playing 1920x1080', r'log watching stopped: nothing',
                 r'WS 4 .*"channel_id": "\d+".*"viewer_stream_keys": \[\]', r'log volumes theirs: now \{\d+: [3-5]\d\}', r'log volumes louder: now \{(\d+): 200\}, saved \{\1: 200\}', r'log watching they went: nothing', r'log watching left: nothing', r'WS 4 .*"channel_id": null'],
    "motion": [r'log moving on the way: true', r'log moving arrived: false, scroll 1(79\.9|80)', r'log moving going: true', r'log moving gone: false', r'log moving far away: true, scroll [1-9]\d\d', r'log moving let go: false, scroll [1-9]\d\d', r'log moving escaped: false', r'log moving bottom: false, scroll 0,', r'log moving sent: true.*rise [1-9]', r'log moving risen: false.*rise 0$',
               r'log moving menu: false', r'log moving off: false', r'log moving at once: false, scroll 120,'],
    "saving": [r'POST /users/@me/favorites .*"embed_index": 0', r'POST /users/@me/favorites .*"attachment_id": "\d+"', r'DELETE /users/@me/favorites/\d+ ',
               r'log playing saved: [2-9]', r'log playing stopped: 0', r'log playing again: [2-9]'],
    "sounds": [r'log cues connecting: \[Mute, Unmute\]', r'log cues joined: \[Join\]', r'log cues two came: \[Came\]', r'log cues two went: \[Went\]',
               r'log cues buttons: \[Mute, Unmute, Deafen, Undeafen, Deafen, Undeafen\]', r'log cues moderator: \[Mute, Unmute\]', r'log cues several messages: \[Message\]',
               r'log cues while looking: \[\]', r'log cues thrown out: \[Lost\]', r'log cues there and back: \[Join, Leave\]', r'log cues sample: \[Unmute\]',
               r'log voice-settings sounds: .* calls false messages true volume (?!100)', r'log cues switched off: \[\]', r'log cues only messages: \[Message\]',
               r'log cues without notifications: \[\]'],
    "stage": [r'WS 14 .*"stage_audience": \{"\d+": \[\[0, 99\]\]', r'WS 14 .*"stage_audience": \{"\d+": \[\]',
              r'log cues listening: \[Join\]', r'PATCH /guilds/\d+/voice-states/@me .*"request_to_speak_timestamp": "20', r'PATCH /guilds/\d+/voice-states/@me .*"request_to_speak_timestamp": null',
              r'log cues invited: \[Came\]', r'log cues declined: \[\]', r'log cues speaking: \[Came, Unmute\]', r'log cues stepped down: \[Mute\]',
              r'PATCH /guilds/\d+/voice-states/@me .*"suppress": false', r'PATCH /guilds/\d+/voice-states/@me .*"suppress": true', r'POST /guilds/\d+/channels .*"Night talk", "type": 13',
              r'POST /stage-instances .*"topic": "Owls"', r'log cues started: \[Unmute\]', r'PATCH /guilds/\d+/voice-states/1002 .*"suppress": false',
              r'PATCH /guilds/\d+/voice-states/1003 .*"suppress": true', r'DELETE /stage-instances/\d+ ', r'log cues ended: \[Mute\]'],
    "talk": [r'log voice-settings refused: gain 100 push true key ControlRight', r'log voice-settings trying: gain 100 push true key F9 .* trying Some\(0\.[67]',
             r'log voice-settings quieter: gain (?!100)[1-9]\d .* trying Some\(0\.[3-6]', r'log voice-settings closed: .* trying None',
             r'log talk-key ControlRight 1: held false', r'log talk-key F9 1: held true', r'log talk-key Unfocused 0: held false', r'log talk-key F9 0: held false'],
    "unread": [r'POST /channels/\d+/messages/\d+/ack .*"manual": true', r'POST /channels/\d+/messages/\d+/ack .*"mention_count": 0}'],
    "jump": [r'log where channel: relay', r'log where message: general', r'log where thread: Spare parts', r'log where panel: Cable or weather\?',
              r'log where direct: Teddy', r'log where server: (welcome|general)', r'log toast hidden: That conversation isn.t there, or you can.t see it', r'log toast elsewhere: You don.t have access', r'log where hidden: general',
              r'log where official: relay', r'log where app: general', r'log where words: relay', r'opened https://fluxer\.com\.example\.org/channels/',
              r'copied "http://127\.0\.0\.1:\d+/channels/\d+/\d+"', r'copied "http://127\.0\.0\.1:\d+/channels/@me/\d+"', r'copied "http://127\.0\.0\.1:\d+/channels/\d+/\d+/\d+"'],
    "searching": [r'POST /search/messages .*"author_id": \["1001"\].*"channel_ids": \["\d+"\].*"content": "the"', r'POST /search/messages .*"has": \["image"\]',
                  r'POST /search/messages .*"has": \["image"\].*"max_id": "\d{18,}"', r'WS 8 .*"query": "zzqq"'],
    "finding": [r'log down: 2\d\d messages, scroll 0, ', r'POST /search/messages .*"author_id": \["1001"\].*"content": "the"', r'"page": 2',
                r'WS 14 .*"member_list_channels": \{"\d+": \[\[0, 99\], \[100, 199\]\]', r'WS 14 .*"member_list_channels": \{"\d+": \[\]\}'],
    "composing": [r'log where draft: general', r'log composer draft: "unfinished"',
                  r'PATCH /users/@me/settings .*"synced_preferences"', r'POST /channels/\d+/messages .*"content": "\\ud83d\\udc4b\\ud83c\\udffd"',
                  r'log toast too-long: Shorten the message to 2000 characters',
                  r'log composer converted: "" reply false edit false files 1', r'POST /channels/\d+/messages .*"message\.txt"',
                  r'POST /channels/\d+/messages .*"content": "quietly", "flags": 4096',
                  r'log composer guarded: "@silent /msg @nobody keep private"',
                  r'log toast invalid-name: Use a file name',
                  r'POST /channels/\d+/messages .*"filename": "second.txt", "flags": 8, "id": 0.*"filename": "note.txt".*"_files": \[\["second.txt", 6\], \["note.txt", 3\]\]',
                  r'log composer lines: "9\. First\\n10\. Next\\n> Quoted\\n> again"',
                  r'log marked restored: Some\("short draft"\)', r'log composer redone: "\*\*short draft\*\*"',
                  r'log composer unfinished: "@mir"', r'log composer picked: "@Mira "', r'log composer cleared: ""'],
    "writing": [r'POST /channels/\d+/messages .*hello \*\*there\*\* .*<@1001>', r'PATCH /channels/\d+/messages/\d+ .*to be edited now',
                r'(PUT|DELETE) /channels/\d+/messages/\d+/reactions/', r'POST .*note\.txt', r'POST .*klipy\.com/gifs/', r'POST .*back again'],
    "text-files": [r"GET /files/sample.rs", r"GET /files/sample.txt", r"GET /files/sample.redirect.txt"],
    "forum-upload": [r'POST /channels/\d+/attachments/abort .*job1', r'POST /channels/\d+/attachments/complete .*job2',
                     r'POST /channels/\d+/threads .*"message": .*"upload_filename": "key0".*"upload_filename": "key1"',
                     r'log composer retry: "Maps" .*files 2', r'log where posted: Atlas'],
    "uploads": [r'log composer waiting: .*files 2', r'POST /channels/\d+/attachments/abort .*job1',
                r'PUT /store/2/0/11 .*1048576', r'POST /channels/\d+/attachments/complete .*job2',
                r'POST /channels/\d+/messages .*"upload_filename": "key0".*"upload_filename": "key1"'],
    "files": [r'log toast pasted: Picture copied', r'log toast copied: Picture copied', r'log copied picture: 640 x 360', r'POST /channels/\d+/messages .*look at these.*"holiday photo\.png".*"tall\.png"', r'log toast folder: a folder is a folder',
              r'POST /channels/\d+/messages .*"description": "The relay box, freshly painted", "filename": "tall\.png", "flags": 8', r'log toast saved: Saved to saved.tall\.png', r'log toast large: too large\.bin is 3\.0 MB\. Files here can be up to 2\.0 MB\.'],
    "drafts": [r'log composer elsewhere: "" reply false edit false files 0', r'log composer back: "hi @Mira how are you" reply true edit false files 1',
               r'log composer restarted: "hi @Mira how are you" reply true edit false files 0', r'POST /channels/\d+/messages .*"content": "hi <@1001> how are you".*"message_reference"',
               r'log composer sent: "" reply false edit false files 0', r'log composer editing: ".*" reply false edit true', r'log composer cancelled: "half a new message" reply false edit false',
               r'log composer after-edit: "half a new message" reply false edit false', r'log composer reworked: ".* !fail" reply false edit true', r'log composer kept: "half a new message" reply false edit false',
               r'log composer refused: "" reply false edit false files 0', r'log composer resent: "typing on"', r'log composer all-back: "!fail" reply true edit false files 1', r'log composer after-session: "" reply false edit false files 0', r'log composer taken-back: "!fail\\nnew words"',
               r'log composer reconnected: "!lose again" reply false edit true', r'PATCH /channels/\d+/messages/\d+ .*"!lose again"', r'log composer reconnected-reply: "with everything" reply true edit false files 1'],
    "forward": [r'POST /channels/\d+/messages .*"message_reference": \{"channel_id": "\d+", "guild_id": "\d+", "message_id": "\d+", "type": 1\}',
                r'POST /users/@me/channels .*"recipient_id"', r'log toast sent: (Forwarded to|Not forwarded)', r'log where there: off-topic', r'log where source: general'],
    "system": [r'copied "\d+"', r'log after-pin: \d+ messages, scroll [1-9]', r'log where thread: Cable or weather\?'],
    "replying": [r'POST /channels/\d+/messages .*"replied_user": false.*"content": "quiet".*"message_reference"',
                 r'POST /channels/\d+/messages .*"replied_user": true.*"content": "with a mention".*"message_reference"'],
    "mentions": [r'POST /channels/\d+/messages .*"content": "@everyone <@&8000> <#\d+>"', r'log composer editing: "@everyone @Operators #relay" reply false edit true'],
    "slowmode": [r'log composer held: "two"', r'log composer later: ""', r'POST /channels/\d+/messages .*"content": "two"'],
    "friends": [r'POST /users/@me/relationships .*"discriminator": "0005", "username": "sasha"|POST /users/@me/relationships .*"username": "sasha", "discriminator": "0005"', r'DELETE /users/@me/relationships/1005 ', r'PATCH /users/@me/relationships/1001 .*"nickname": "Mimi"',
                r'PUT /users/@me/relationships/1003 .*"type": 1', r'PUT /users/@me/relationships/1004 .*"type": 2', r'DELETE /users/@me/relationships/1004 ', r'POST /users/@me/relationships/1006 '],
    "order": [r'PATCH /guilds/\d+/channels .*"lock_permissions": false', r'PATCH /guilds/\d+/roles .*"id": "8001", "position": 2|PATCH /guilds/\d+/roles .*"position": 2, "id": "8001"', r'PUT /channels/\d+/permissions/\d+ .*"allow": "0", "deny": "2048", "type": 0',
              r'PUT /channels/\d+/permissions/\d+ .*"allow": "2048", "deny": "0"', r'DELETE /channels/\d+/permissions/\d+ '],
    "forums": [r'GET /channels/\d+/threads/search .*"name": "ridge"', r'POST /channels/\d+/threads .*"Hut roof".*note\.txt', r'PATCH /channels/\d+ .*"applied_tags": \["9000", "9001"\]',
               r'POST /channels/\d+/tags .*"solar"', r'PUT /channels/\d+/tags/9000 .*"moderated": true', r'POST /guilds/\d+/channels .*"trades", "type": 15'],
    "threads": [r'PATCH /channels/\d+ .*"auto_archive_duration": 1440', r'PATCH /channels/\d+ .*"rate_limit_per_user": 15',
                r'WS 14 .*"thread_member_lists": \["\d+"\]', r'WS 14 .*"thread_member_lists": \[\]', r'POST /channels/\d+/messages/\d+/threads .*"Weather log"', r'PATCH /channels/\d+ .*"name": "Weather log 2"',
                r'PATCH /channels/\d+/thread-members/@me/settings .*"flags": 2', r'DELETE /channels/\d+/thread-members/@me ', r'PUT /channels/\d+/thread-members/@me ', r'DELETE /channels/\d+ ',
                r'PATCH /channels/\d+ .*"archived": true', r'PATCH /channels/\d+ .*"archived": false', r'PATCH /channels/\d+ .*"locked": true', r'POST /channels/\d+/threads .*"type": 12'],
    "theme-picker": [r'log theme trial: .*uses wired, shows porcelain', r'copied "# nyxr theme: porcelain',
                     r'log theme undone: .*uses wired, shows wired', r'log theme kept: .*uses kiln, shows kiln',
                     r'log theme escaped: .*uses kiln, shows kiln', r'log theme light: .*shows page',
                     r'log theme for-light: .*shows porcelain', r'log theme still-light: .*shows porcelain',
                     r'log theme dark: .*shows phosphor', r'log theme interrupted: .*uses phosphor, shows gelato',
                     r'log theme restored: .*shows porcelain', r'log theme restarted: .*shows phosphor',
                     r'log theme fixed: .*shows phosphor'],
    "themes": [r'log theme my theme: ".*radius = 0.*, uses my theme', r'log theme moss: ".*accent = ..#8fa35f.*, uses moss', r'log theme gone: "none", uses wired',
               r'log theme open: "none", uses tries one', r'log theme left: "none", uses wired', r'log theme lichen: ".*accent = ..#cf8a35.*, uses lichen', r'log theme fern: ".*# by hand.*, uses tries one',
               r'log theme fern: "\[colors\].*, uses fern', r'log theme wired 2: ".*, uses wired 2', r'log theme shared: "none"', r'copied "# nyxr theme: fern\\n\[colors\]'],
    "webhooks": [r'POST /channels/\d+/followers .*"webhook_channel_id": "\d+"',
                 r'POST /channels/\d+/webhooks .*"Weather"', r'PATCH /webhooks/\d+ .*"name": "Trail notes"',
                 r'PATCH /webhooks/\d+ .*"avatar": "data:image/png', r'PATCH /webhooks/\d+ .*"avatar": null', r'PATCH /webhooks/\d+ .*"channel_id": "\d+"',
                 r'DELETE /webhooks/\d+ ', r'copied "http://127.0.0.1:\d+/api/webhooks/\d+/\*\*\*"'],
    "notes": [r'PUT /users/@me/notes/1001 .*"Met at the relay meet-up\.\\nLikes soldering\.\\nThird line"', r'PUT /users/@me/notes/1001 .*"Likes soldering and tea"', r'PUT /users/@me/notes/1001 \{"note": null\}', r'PUT /users/@me/notes/1003 .*"Owes me a coffee"'],
    "keys": [r'log composer .*: "gen"', r'log where by new keys: off-topic', r'log where by old keys: general'],
    "here": [r'PATCH /guilds/\d+/members/@me .*"nick": "Nyx on watch"', r'PATCH /guilds/\d+/members/@me .*"bio": "Keeps the night log.', r'PATCH /guilds/\d+/members/@me .*"avatar": "data:image/png',
             r'PATCH /guilds/\d+/members/@me .*"banner": "data:image/png', r'PATCH /guilds/\d+/members/@me \{"banner": null\}'],
    "server-alerts": [r'PATCH /users/@me/guilds/\d+/settings .*"selected_time_window": 10800000',
                      r'PATCH /users/@me/guilds/\d+/settings \{"suppress_everyone": true\}', r'PATCH /users/@me/guilds/\d+/settings \{"suppress_roles": true\}',
                      r'PATCH /users/@me/guilds/\d+/settings \{"mobile_push": false\}', r'PATCH /users/@me/guilds/\d+/settings \{"suppress_everyone": false\}'],
    "notify": [r'PATCH /users/@me/guilds/\d+/settings .*"channel_overrides": .*"selected_time_window": 3600000',
               r'PATCH /users/@me/guilds/\d+/settings .*"message_notifications": 2', r'PATCH /users/@me/guilds/\d+/settings \{"mute_config": \{"end_time": "20[^"]*", "selected_time_window": 900000\}, "muted": true\}',
               r'PATCH /users/@me/guilds/\d+/settings \{"mute_config": null, "muted": false\}', r'PATCH /users/@me/guilds/@me/settings .*"mute_config": null, "muted": true'],
    "role-sections": [r'PUT /guilds/\d+/self-assignable-roles .*"content": "Team news".*"id": "3000".*"max_roles": 1.*"required_role_ids": \["8000"\].*"description": "Events on the air"',
                      r'PUT /guilds/\d+/self-assignable-roles .*"content": "On duty"', r'PATCH /guilds/\d+ .*"features": \["VANITY_URL", "CHANNEL_THREADS", "SELF_ASSIGNABLE_ROLES", "BANNER", "INVITE_SPLASH"\]'],
    "choose-roles": [r'PUT /guilds/\d+/members/@me/roles/8011 ', r'DELETE /guilds/\d+/members/@me/roles/8011 '],
    "advanced-server": [r'PATCH /guilds/\d+ .*"features": .*"INVITES_DISABLED", "MEMBER_DMS_DISABLED"',
                        r'PATCH /guilds/\d+ .*"content_warning_level": 1', r'PATCH /guilds/\d+ .*"content_warning_text": "Flashing lights"',
                        r'PATCH /guilds/\d+ .*"message_history_cutoff": "20', r'PATCH /guilds/\d+ .*"message_history_cutoff": null',
                        r'PATCH /guilds/\d+ .*"TEXT_CHANNEL_FLEXIBLE_NAMES".*"HIDE_OWNER_CROWN".*"CLONE_EMOJI_ENABLED".*"CLONE_STICKER_ENABLED"'],
    "server-art": [r'PATCH /guilds/\d+ .*"icon": "data:image/png', r'PATCH /guilds/\d+ .*"banner": "data:image/png',
                   r'PATCH /guilds/\d+ .*"splash": "data:image/png', r'PATCH /guilds/\d+ .*"embed_splash": "data:image/png',
                   r'PATCH /guilds/\d+ .*"splash_card_alignment": 2', r'PATCH /guilds/\d+ .*"banner": null'],
    "server": [r'PATCH /users/@me/settings .*"bot_restricted_guilds": \["\d+"\]', r'log where rules: welcome',
               r'PATCH /guilds/\d+ \{"system_channel_id": "\d+"\}', r'PATCH /guilds/\d+ \{"system_channel_flags": 1\}', r'PATCH /guilds/\d+ \{"default_message_notifications": 1\}',
               r'PATCH /guilds/\d+ \{"verification_level": 3\}', r'PATCH /guilds/\d+ \{"explicit_content_filter": 2\}', r'PATCH /guilds/\d+/vanity-url \{"code": "night-relay"\}',
               r'PATCH /guilds/\d+/vanity-url \{"code": null\}', r'POST /guilds/\d+/stickers .*"name": "pickedup", "tags": \[\]',
               r'PATCH /guilds/\d+/stickers/\d+ .*"name": "Big wave"', r'PATCH /guilds/\d+/stickers/\d+ .*"tags": \["sea", "swell"\]',
               r'PATCH /guilds/\d+/stickers/\d+ .*"description": "Said at dawn"', r'DELETE /guilds/\d+/stickers/\d+ '],
    "links": [r'opened https://evil\.example/x', r'opened https://plain\.example/', r'PATCH /users/@me/settings .*"trusted_domains": \["evil\.example"\]',
              r'opened https://evil\.example/again', r'opened http://127\.0\.0\.1:\d+/files/film\.mp4', r'opened https://tube\.example/watch'],
    "polls": [r'PUT /channels/\d+/polls/\d+/answers/@me \{"answer_ids": \[12\]\}', r'answers/@me \{"answer_ids": \[21, 22\]\}', r'answers/@me \{"answer_ids": \[\]\}',
              r'log tally voted: .*evening[^;]* \[2, 2, 0\] of 4 mine \[12\]; .*bring[^;]* \[2, 3, 0\] of 5 mine \[21, 22\]; .*key[^;]* hidden of 4 mine \[31\]; .*night[^;]* \[2, 1\] of 3 mine \[61\]; .*last seat[^;]* \[1, 0\] of 1 mine \[\]',
              r'log tally others: .*evening[^;]* \[4, 2, 0\] of 6 mine \[12\]; .*bring[^;]* \[4, 3, 0\] of 7 mine \[21, 22\]; .*key[^;]* hidden of 6 mine \[31\]; .*night[^;]* \[4, 1\] of 5 mine \[61\]',
              r'log tally removed: .*evening[^;]* \[4, 1, 0\] of 5 mine \[\]; .*bring[^;]* hidden of 5 mine \[\]',
              r'log tally reconnected: .*evening[^;]* \[4, 1, 1\] of 6 mine \[13\]; .*bring[^;]* hidden of 5 mine \[\]; .*key[^;]* hidden of 6 mine \[31\]; .*night[^;]* \[4, 1\] of 5 mine \[61\]',
              r'POST /channels/\d+/polls/\d+/expire ', r'log tally ended: .*meet[^;]* \[3, 0\] of 3 mine \[\] closed',
              r'log tally soon: .*moment[^;]* hidden of 1 mine \[\]', r'log tally soon over: .*moment[^;]* \[1, 0\] of 1 mine \[\]'],
    "polls-new": [r'POST /channels/\d+/messages .*"poll": .*"allow_multiselect": true, "anonymous_voting": true, .*"duration": 72, .*"question": \{"text": "Which way up\?"\}, "results_visibility": 2',
              r'log tally made: .*Which way up\? hidden of 0 mine \[\]'],
    "panels": [r'POST /users/@me/channels .*1004', r'POST /channels/\d+/messages .*hello Okonkwo',
               r'PATCH /users/@me/guilds/\d+/settings '],
    "inbox": [r'GET /users/@me/mentions .*"everyone": "false"', r'DELETE /users/@me/mentions/\d+ ', r'POST /channels/\d+/messages/\d+/ack .*"mention_count": 0',
              r'POST /users/@me/mentions/read .*"message_ids": \["\d+"', r'POST /read-states/ack ', r'log where mention: general', r'log where live: logs'],
    "places": [r'GET /discovery/guilds .*"sort_by": "online_count".*"language": "en-US".*"tag": "art & games"',
               r'GET /invites/moss ', r'POST /invites/moss ', r'log where member: general', r'log where joined: general', r'log where made: general',
               r'POST /guilds .*"name": "Night owls".*"icon": "data:image/png|POST /guilds .*"icon": "data:image/png.*"name": "Night owls"',
               r'GET /discovery/categories ', r'GET /discovery/guilds .*"query": "ridge".*"category": "0"',
               r'GET /discovery/guilds .*"category": "4"', r'POST /discovery/guilds/\d+/join ', r'log where listed: general'],
    "folders": [r'PATCH /users/@me/settings .*"color": 5614216, "flags": 0, "guild_ids": .*"icon": "star", "id": 7, "name": "Work"'],
    "member-message": [r'POST /users/@me/channels .*"recipient_id": "1005"', r'log where conversation: Sasha',
                       r'log composer ready: "See you later"'],
    "group-erase": [r'log where cancelled: Trip planning', r'GROUP_CONFIRM /channels/(\d+) \{"delete_messages": "true", "silent": "true"\}',
                    r'GROUP_LEAVE /channels/\d+ \{"delete_messages": "true", "silent": "true"\}', r'log where left: unknown channel'],
    "group-leave": [r'log where cancelled: Trip planning', r'GROUP_LEAVE /channels/\d+ \{"silent": "true"\}', r'log where left: unknown channel'],
    "group-invites": [r'POST /channels/\d+/invites \{"max_age": 86400\}', r'copied "https://fluxer\.example/daypass"',
                      r'GET /channels/\d+/invites ', r'DELETE /invites/daypass '],
    "group-owner": [r'PATCH /channels/\d+ \{"owner_id": "1005", "type": 3\}'],
    "groups": [r'POST /users/@me/channels .*"recipients": \["1001", "1002"\]', r'log where made: Mira, Teddy|log where made: Teddy, Mira', r'PATCH /channels/\d+ .*"name": "Signal crew"',
               r'log where renamed: Signal crew', r'PATCH /channels/\d+ .*"icon": "data:image/png', r'PUT /channels/\d+/recipients/1001 ', r'DELETE /channels/\d+/recipients/1001 ',
               r'DELETE /channels/\d+ '],
}


# Requests no tour may make.
NEVER = [r"GET /gifts/(hidden|private) ", r"POST /gifts/", r"nothing of this may be sent", r'"accent_color": 0,', r' /invites/(hidden|code) ', r"opened http://127\.0\.0\.1:\d+/(channels|users)/", r"opened (https://web\.fluxer\.app|fluxer:)"]


def sample_files(where):
    """What the files tour drops on the window."""
    wide = (HERE.parent / "docs/wired.png").read_bytes()
    (where / "holiday photo.png").write_bytes(wide)
    (where / "tall.png").write_bytes((HERE.parent / "docs/profile.png").read_bytes())
    (where / "notes.txt").write_text("things to pack\n")
    (where / "a long name for a file that goes on and on and on.txt").write_text("x")
    (where / "a folder").mkdir(exist_ok=True)
    # Over the 2 MB the mock server allows.
    (where / "too large.bin").write_bytes(bytes(3 << 20))


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def tour_weight(tour):
    """Estimated wall time in ms, from the script's waits plus server start."""
    ms = 200
    for line in tour.read_text(encoding="utf-8").splitlines():
        cmd, _, arg = line.partition(" ")
        if cmd in ("", "#"):
            continue
        if cmd == "wait":
            parts = arg.split()
            ms += int(parts[0]) if parts and parts[0].isdigit() else 60
        elif cmd == "until-playing":
            ms += 1000
        else:
            ms += 60
    return ms


def parse_shard(spec):
    m = re.fullmatch(r"([1-9]\d*)/([1-9]\d*)", spec)
    if not m:
        raise ValueError("expected K/N with 1 <= K <= N")
    index, total = int(m.group(1)), int(m.group(2))
    if index > total:
        raise ValueError("shard index exceeds total")
    return index, total


def select_shard(tours, index, total):
    """Partitions tours across `total` balanced shards (1-based `index`).

    Deterministic longest-processing-time-first bin packing guarantees every
    tour runs in exactly one shard, including tours added later.
    """
    ordered = sorted(tours, key=lambda t: (-tour_weight(t), t.stem))
    buckets = [[] for _ in range(total)]
    loads = [0] * total
    for t in ordered:
        i = min(range(total), key=lambda k: (loads[k], k))
        buckets[i].append(t)
        loads[i] += tour_weight(t)
    return buckets[index - 1]


def movie_libraries():
    # A Linux runner can have only the older system FFmpeg.
    import ctypes
    for v in (63, 62, 61):
        try:
            for lib, version in (("avformat", v), ("avcodec", v), ("avutil", v - 2), ("swresample", v - 56)):
                ctypes.CDLL(f"lib{lib}.so.{version}")
            return True
        except OSError:
            pass
    return False


def run(tour, binary, out, verbose=False, server_args=()):
    t0 = time.monotonic()
    port, bad = free_port(), []
    base = f"http://127.0.0.1:{port}"
    with tempfile.TemporaryDirectory() as d:
        if tour.stem == "movie" and sys.platform == "linux" and not movie_libraries():
            steps = tour.read_text().split("press Film(")[0]
            tour = pathlib.Path(d, "external.txt")
            tour.write_text(steps + "press Film(\nwait 1500\ncheck fallback\n")
        # The folder is gone by the time the checks are counted.
        wanted = len(re.findall("^check ", tour.read_text(encoding="utf-8"), re.M))
        conf = pathlib.Path(d, "nyxr")
        conf.mkdir()
        (conf / "config.toml").write_text(f'instance = "{base}"\n')
        env = {**os.environ, "XDG_CONFIG_HOME": d, "XDG_CACHE_HOME": d + "/cache",
               "APPDATA": d, "LOCALAPPDATA": str(pathlib.Path(d, "cache"))}
        # In the afternoon, so that no line between two days gets in the way.
        env.setdefault("TZ", f"UTC{time.gmtime().tm_hour - 15:+d}")
        if tour.stem in ("drafts", "files"):
            sample_files(pathlib.Path(out or d))
        args = {"returning": ["--lose"], "first": ["--first"], "network": ["--faults"]}.get(tour.stem, [])
        if tour.stem == "devices":
            args = ["--devices"]
        if tour.stem in ("uploads", "forum-upload"):
            args = ["--uploads"]
            where = pathlib.Path(out or d)
            (where / "small.bin").write_bytes(b"note")
            with (where / "large.bin").open("wb") as file:
                file.truncate(101 << 20)
                for i in range(11):
                    file.seek(i * (10 << 20))
                    file.write(bytes([i + 1]))
        server = subprocess.Popen([sys.executable, HERE / "mock_server.py", "--port", str(port), *server_args, *args], stdout=subprocess.PIPE, text=True)
        try:
            server.stdout.readline()
            time.sleep(.2)
            p = subprocess.run([binary, "--script", tour], env=env, cwd=out or d, capture_output=True, text=True, timeout=90)
            log = json.load(urllib.request.urlopen(base + "/log"))
        except subprocess.TimeoutExpired:
            return tour.stem, ["took longer than 90 seconds"], time.monotonic() - t0
        finally:
            server.kill()
            server.wait()
            if server.stdout:
                server.stdout.close()
        if tour.stem == "devices":
            import mock_devices
            bad += mock_devices.check(log, p.stdout + p.stderr, conf)
        if tour.stem == "updates":
            if "auto_update = false" not in (conf / "config.toml").read_text():
                bad.append("automatic updates were not turned off")
            if log.count(["GET", "/releases/latest", {}]) != 2:
                bad.append("expected one automatic and one manual check")
        if tour.stem == "network":
            import mock_network
            bad += mock_network.check(log, p.stdout)
        elif tour.stem != "leaving" and not (conf / "session").exists():
            bad.append("the session was not saved")
    if p.returncode:
        bad.append(f"exit {p.returncode}: {p.stderr.strip()[-600:]}")
    bad += [x for x in p.stderr.splitlines() if "skipped an event" in x]
    bad += re.findall("^log (stale at .*)", p.stdout, re.M)
    if "s3cr3t" in p.stdout + p.stderr:
        bad.append("a webhook token was printed")
    checks = re.findall(r"check (.*): (\d+) stale pixels", p.stdout)
    if len(checks) != wanted:
        bad.append(f"only {len(checks)} checks ran")
    bad += [f"{name}: {n} stale pixels" for name, n in checks if n != "0"]
    bad += [x for x in log if isinstance(x, str)]
    sent = [f"{x[0]} {x[1]} {json.dumps(x[2])}" for x in log if isinstance(x, list)]
    sent += re.findall("^(?:copied |opened |log ).*", p.stdout, re.M)
    bad += [f"no request like {e}" for e in EXPECT.get(tour.stem, []) if not any(re.search(e, s) for s in sent)]
    bad += [f"must not be sent: {s}" for s in sent if any(re.search(n, s) for n in NEVER)]
    if tour.stem == "authorized-apps":
        if sum(s.startswith("POST /oauth2/@me/authorizations/revoke ") for s in sent) != 2:
            bad.append("a cancelled revocation was submitted")
        if sum(s.startswith("GET /oauth2/@me/authorizations ") for s in sent) != 3:
            bad.append("unexpected app lookup, including while streaming")
    if tour.stem == "webhooks" and sum(bool(re.match(r"POST /channels/\d+/followers ", s)) for s in sent) != 1:
        bad.append("expected one confirmed follow and no request on cancel")
    if tour.stem == "groups" and any(s.startswith("DELETE /users/@me/relationships/") for s in sent):
        bad.append("removing a group member must not remove a friend")
    if tour.stem == "role-sections" and sum("/self-assignable-roles " in s for s in sent) != 3:
        bad.append("expected one edit, one new section and one deletion")
    if tour.stem == "advanced-server" and any('"nsfw":' in s for s in sent if s.startswith('PATCH /guilds/')):
        bad.append("a cancelled age restriction was submitted")
    if tour.stem == "order" and sum(bool(re.match(r"DELETE /channels/\d+/permissions/", s)) for s in sent) != 1:
        bad.append("expected one confirmed reset and no request on cancel")
    if tour.stem == "commands" and any('"content": "/msg' in s or "/bans/" in s for s in sent):
        bad.append("a private command went to chat or a cancelled ban was submitted")
    if tour.stem == "older" and sum(s.startswith("POST /search/messages ") and '"content": "weather"' in s for s in sent) != 2:
        bad.append("the recent search did not run again")
    if tour.stem == "recording" and sum("voice-message.ogg" in s and s.startswith("POST ") for s in sent) != 1:
        bad.append("expected exactly one voice message")
    if tour.stem == "profile-message":
        posts = [(path, body["content"]) for method, path, body in log if method == "POST" and path.endswith("/messages")]
        if ([text for _, text in posts] != ["!fail", "meet at noon", "follow up", "first note\nsecond line"]
                or not posts[0][0] == posts[1][0] == posts[2][0] != posts[3][0]):
            bad.append("a profile message was lost, repeated or sent to the wrong chat")
    if tour.stem == "forward":
        posts = [(x[1], x[2]) for x in log if isinstance(x, list) and x[0] == "POST" and x[1].endswith("/messages")]
        forwards = [(path, body) for path, body in posts if "message_reference" in body]
        if len(set(path for path, _ in forwards)) != 2:
            bad.append("expected two forward destinations")
        for path, body in forwards:
            pair = [b for dest, b in posts if dest == path]
            if (len(pair) != 2 or pair[0] != body or pair[1].get("content") != "Look at this"
                    or pair[1]["nonce"] == body["nonce"] or any(b.get("flags") != 4096 for b in pair)):
                bad.append(f"expected a silent forward followed by its comment in {path}")
    if tour.stem in ("group-erase", "group-leave"):
        left = [x[1] for x in log if x[0] == "GROUP_LEAVE"]
        confirmed = [x[1] for x in log if x[0] == "GROUP_CONFIRM"]
        if len(left) != 1 or confirmed != (left if tour.stem == "group-erase" else []):
            bad.append("unexpected group leave or deletion request")
    if tour.stem == "reporting":
        for target in ("message", "user", "guild"):
            if sum(s.startswith(f"POST /reports/flows/{target}/submissions ") for s in sent) != 1:
                bad.append(f"expected exactly one {target} report")
    if verbose:
        print(p.stdout, p.stderr, *sent, sep='\n')
    return tour.stem, bad, time.monotonic() - t0


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", default=HERE.parent / "target/debug/nyxr")
    ap.add_argument("--only")
    ap.add_argument("--skip", help="a tour to leave out")
    ap.add_argument("--verbose", action="store_true", help="show what the client said and asked for")
    ap.add_argument("--out", type=pathlib.Path)
    ap.add_argument("--jobs", type=int, default=12, help="how many tours run at the same time")
    ap.add_argument("--shard", help="run one balanced shard of the tours, e.g. 1/3")
    ap.add_argument("--list", action="store_true", help="print the selected tours without running them")
    opt = ap.parse_args(argv)
    if opt.jobs < 1:
        ap.error("--jobs must be at least 1")
    if opt.only and opt.shard:
        ap.error("--only and --shard cannot be used together")
    all_tours = sorted(t for t in (HERE / "tours").glob("*.txt") if t.stem != opt.skip)
    if opt.only is not None:
        tours = [t for t in all_tours if t.stem == opt.only]
        if not tours:
            sys.exit("no such tour")
    elif opt.shard:
        try:
            index, total = parse_shard(opt.shard)
        except ValueError as e:
            ap.error(f"--shard: {e}")
        tours = select_shard(all_tours, index, total)
    else:
        tours = sorted(all_tours, key=lambda t: (-tour_weight(t), t.stem))
    if opt.list:
        for t in tours:
            print(t.stem)
        return 0
    binary = pathlib.Path(opt.bin).resolve()
    out = opt.out and opt.out.resolve()
    with concurrent.futures.ThreadPoolExecutor(opt.jobs) as pool:
        results = list(pool.map(lambda t: run(t, binary, out, opt.verbose), tours))
    for name, bad, elapsed in sorted(results):
        print(f"{'FAIL' if bad else 'ok  '} {name} ({elapsed:.1f}s)")
        for b in bad:
            print("     " + b)
    return 1 if any(bad for _, bad, _ in results) else 0


if __name__ == "__main__":
    sys.exit(main())
