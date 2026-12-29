# Custom themes

A theme is a small JSON file. Open the folder from Settings with **Open themes folder**, add a file ending in `.json`, and it appears in the theme list under its file name.

```json
{
  "base": "dark",
  "colors": {
    "window": "#101418",
    "accent": "#4cc38a",
    "bubble_out": "#1f4d3a"
  }
}
```

- `base` is `dark` (the default) or `light`. Colours you leave out come from it.
- Colours are written `#RRGGBB` or `#RRGGBBAA`.
- An unknown name or a badly written colour makes the file invalid, and Settings says so.

## Colour names

| Area | Names |
| --- | --- |
| Window | `window`, `panel`, `surface`, `surface_hover`, `surface_active`, `outline`, `overlay`, `shadow` |
| Text | `text`, `secondary`, `dim`, `link` |
| Accents | `accent`, `accent_hover`, `on_accent`, `focus`, `danger`, `warning` |
| Chat | `chat`, `bubble_in`, `bubble_out`, `read` |

`whats-rs reload-themes` makes a running app read the folder again.
