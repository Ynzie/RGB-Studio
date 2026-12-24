# Wallpapers page: one-click subscribe, all filters, editing a wallpaper

## Why
The user wants to find, collect and adjust wallpapers without leaving RGB Studio: a click should subscribe by itself instead of opening Steam, the page should have the filters and sort orders Wallpaper Engine has, and the wallpaper that plays should be editable. Approved by the user on 2026-12-24, on the condition that all filters and the editing are in.

## What there will be

### One click
- A click on a card in Browse subscribes through the Steam that runs on this PC, with the account signed in there. No sign-in in RGB Studio.
- The card shows "Subscribing", then the download in percent, then "Play". Nothing starts by itself, so several can be queued.
- "Unsubscribe" on cards that are subscribed to, in both views. It asks once more in the card before it does it. What plays is stopped first.
- If it can't be done this way (Steam isn't running, Wallpaper Engine isn't on this PC or not owned, Steam refuses), the card says why and the click opens the item in Steam, as in 1.4.0.

### Filters and sort orders
A sidebar in both views, that can be folded away; its button says how many filters differ from the default; "Reset". Remembered for each view.

Browse:
- Show only: Approved, Audio responsive, 3D, Customizable, Puppet Warp, HDR, Media Integration, User Shortcut, Video Texture, and Not installed yet (done here, not by Steam).
- Type: Scene, Video, Web. Category: Wallpaper, Preset. Applications and assets are never listed.
- Age rating: Everyone, Questionable, Mature. Only Everyone at first. It takes the place of "Show adult content", whose saved state is taken over.
- Resolution, in groups: Widescreen (Standard Definition, 1280 x 720, 1366 x 768, 1920 x 1080, 2560 x 1440, 3840 x 2160), Ultrawide (Standard Definition, 2560 x 1080, 3440 x 1440), Dual monitor (Standard Definition, 3840 x 1080, 5120 x 1440, 7680 x 2160), Triple monitor (Standard Definition, 4096 x 768, 5760 x 1080, 7680 x 1440, 11520 x 2160), Portrait (Standard Definition, 720 x 1280, 1080 x 1920, 1440 x 2560, 2160 x 3840), Other resolution, Dynamic resolution. Each group has All and None.
- Genre: Abstract, Animal, Anime, Cartoon, CGI, Cyberpunk, Fantasy, Game, Girls, Guys, Landscape, Medieval, Memes, MMD, Music, Nature, Pixel art, Relaxing, Retro, Sci-Fi, Sports, Technology, Television, Vehicle, Unspecified. Each is neutral, wanted or hidden. Several wanted ones: an item has any of them, and hidden ones say nothing more.
- Sort: Most popular (Today, This week, This month, 3 months, 6 months, This year), Top rated, Newest, Recently updated, Most subscribed, Best match. Best match is only there while something is searched for, and is then what a search starts with.
- The exact spelling of each tag is what Steam's page has; the live check compares them.

My wallpapers: Show only (Customizable), type, age rating and genre, from the items' own files. Sort: Name, Recently added, Recently updated, Largest. What isn't known of an item isn't held against it, except under a wanted genre.

### Editing a wallpaper
"Edit" at what plays, and on the cards of My wallpapers. A panel beside the grid with:
- **This wallpaper's own settings**, as its author made them: switches, sliders, colors, lists, text, headings, in the author's order; a setting that depends on another is only there when it applies.
- **Picture**, for every kind: brightness, contrast, saturation, hue, gamma, fit (Fill, Fit, Stretch, Center), mirrored. Speed for videos. A kind that can't do one of them doesn't show it.
- "Reset to default", for each group.
Changes are saved for each wallpaper and shown on the desktop a moment after the last one. The player has to start anew for that; the old picture stays until the new one is there, if that can be done.
Settings that need a file (a picture or folder of one's own) are named as not changeable here.

### Look
Search and sort in one row; sidebar left, cards in the middle, edit panel right; volume, mute, frame rate and the two switches in one slim bar at the bottom. At 760 wide the sidebar and the panel lie over the cards.

## What there won't be
Signing in to Steam, votes, comments, collections, favorites on Steam, uploading, playlists, one's own files as a setting's picture.

## Approaches
**Subscribing:** (1, chosen) a small helper asks the running Steam through `steam_api64.dll` of the user's own Wallpaper Engine, as app 431960. (2) A sign-in to Steam inside RGB Studio: a password in a program with admin rights; ruled out. (3) SteamCMD: needs the password too; ruled out.
**Lists:** stay with Steam's public page, which takes all these filters as tags and works without Steam running.
**Editing:** the player reads the settings of each wallpaper from its own `settings.json`; RGB Studio writes one for its players. Changing the wallpaper's own files was ruled out: Steam would take that back.

## Limits
- The account must own Wallpaper Engine. While the helper runs, Steam may show the user as playing it; so it runs only for as long as something is subscribed, downloaded or removed.
- This is no way Steam offers to other programs. It can stop working; then the click opens Steam.
- No check here can use a real Steam account. The first real try is the user's.

## Rules
- The helper runs as the desktop's user, never as admin, and takes only item numbers (digits) and fixed words. It loads the DLL only from the Wallpaper Engine that was found in a Steam library. RGB Studio itself, which has admin rights, never loads it.
- Nothing is subscribed to or removed without a click on that very item.
- A wallpaper's own settings are written by strangers: names, texts and lists are text only and capped; values are checked by kind and range before they are saved or handed on.
- The user's own settings of frame-rust, if they have it, are neither read nor changed.
- Everything of 1.4.0 keeps working, also when Steam doesn't run.
