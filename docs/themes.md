# Themes

![All the themes](themes.webp)

| Theme | Looks like |
| --- | --- |
| `wired` | A text-mode screen with VGA names. The one you start with |
| `dusk` | Warm violet, soft corners |
| `plain` | Neutral dark grey and a calm blue |
| `page` | Light, in book type, for long reading |
| `pitch` | True black for OLED screens |
| `beacon` | High contrast, larger type |
| `carbon` | A typed form in blue ink on yellow paper |
| `tram` | Bottle green enamel, cream letters, yellow signs |
| `porcelain` | Light. Cobalt brushwork and a vermilion seal on white glaze |
| `orchard` | Light. Green fruit crates with blackberry labels |
| `gelato` | Light. Peach and cherry, rounded |
| `print` | Large black type on white, high contrast |
| `phosphor` | A green terminal with amber warnings |
| `kiln` | Fired clay, soot and amber, with little blue light |
| `soundings` | A deep sea chart with cyan marks and orange buoys |
| `cabaret` | Velvet, gold leaf and theatre type |

Pick one with Ctrl+T. You see it at once, and then keep it or undo. **Follow system**
uses one theme while your desktop is light and another while it is dark.

"Make" there builds a theme from a background, a text
colour and an accent, and starts with the fonts of the theme you use. The other
colours are worked out so that everything stays readable. "Copy" puts a theme on
the clipboard as text, and "Paste" or Ctrl+V on that page adds one from a friend.

Themes are files, `~/.config/nyxr/themes/NAME.toml`. You can also write one by
hand. It only needs what it changes. Saved edits show up when you focus the
window again.

    base = "wired"

    [colors]
    bg = "#101418"
    accent = "#7fd1b9"

    [fonts]
    ui = "Inter, Noto Sans"
    size = 15.0

    [shape]
    radius = 6
    author_prefix = ""
    author_suffix = ""

A font can be a list; the first one you have is used. `contrast` under `[shape]`
is how readable the colours of roles are made, from 1 to 7. `message_gap`
is the space between two speakers, from 4 to 32. Every setting is listed in
[themes/page.toml](../themes/page.toml).
