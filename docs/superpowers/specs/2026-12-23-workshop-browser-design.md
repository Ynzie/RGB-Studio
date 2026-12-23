# Browsing the Workshop in the Wallpapers tab

## Why
The tab lists only what is subscribed to already. Finding something new means leaving for Steam. The user wants to scroll through the Workshop in RGB Studio.

## What there will be
- The Wallpapers page has two views: **My wallpapers** (as it is) and **Browse Workshop**.
- Browse shows cards with picture, title, kind, subscribers and size. More are loaded while scrolling.
- Search (words, a Workshop number, or a link to an item), sorting (Popular this week, Top rated, Newest, Most subscribed), kind (All, Scene, Video, Web).
- Only items rated for everyone, unless "Show adult content" is on (off at first, remembered).
- A click on a card opens the item in Steam, where the user presses Subscribe. The card says "Waiting for Steam" and, once Steam has downloaded it, "Play". It is in My wallpapers then too.
- A card that is there already says so, and a click plays it, as in My wallpapers.
- Items of the kind Application are never listed.

## What there won't be
Subscribing or unsubscribing by RGB Studio itself, signing in to Steam, comments and ratings, collections, downloads past Steam.

## Limits
- Steam has no list for programs without a key. RGB Studio reads the public page `https://steamcommunity.com/workshop/browse/` (app 431960), which has the list as JSON in it. If Steam changes that page, Browse says so and offers to open the Workshop in Steam. My wallpapers doesn't depend on it.
- Without a sign-in Steam leaves out some adult items, also with the switch on.

## Approaches
1. **Own cards from Steam's public pages (chosen by the user).** Scrolls in the app, no key, no account. Can break when Steam changes its page.
2. A button that opens the Workshop in Steam. Can't break, but all the looking happens in Steam. It stays as the way out when 1 fails.
3. Steam's own web page inside the app. Subscribing would need a sign-in there, in a program with admin rights. Ruled out.

## Rules
- What comes from Steam is written by strangers: sizes are capped, texts are escaped, only known hosts and https are used, an item's number is digits only.
- Steam is opened with the rights of the desktop's user, never with ours.
- Nothing is asked from Steam until Browse is opened. One request at a time, answers are kept for ten minutes.
