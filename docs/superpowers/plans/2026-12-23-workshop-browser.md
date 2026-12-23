# Workshop Browser Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Scroll and search Steam's Workshop for Wallpaper Engine in the Wallpapers tab, and get an item with one click there and one in Steam.

**Architecture:** `crates/core/src/wallpapers/workshop.rs` makes the addresses and reads Steam's answers, without a network. `app/src/workshop.rs` fetches with the existing `reqwest`, keeps answers, opens Steam as the desktop's user and tells when an item has arrived. The page gets a second view with its own cards.

**Tech Stack:** as in 2026-12-23-wallpapers-tab.md. No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-23-workshop-browser-design.md`

## Global Constraints

- Everything in "Rules" and "What there won't be" of the spec.
- No code is copied from frame-rust or anyone else (GPL).
- Hosts: `steamcommunity.com` and `api.steampowered.com` are asked by the app only; the page loads pictures only, from `images.steamusercontent.com` and `steamuserimages-a.akamaihd.net`. Redirects stay on the host that was asked. The page's content policy (`app/tauri.conf.json`) gets the two picture hosts in `img-src` and nothing else.
- Caps: an answer 8 MiB, 20 s; a title 200 characters; 30 items a page; page number 1 to 1000; search text 200 characters.
- One request at a time, at least 1 s between two; answers kept for 10 minutes, at most 50.
- Steam is opened with `desktop_user::start`, by an address made from digits only: `steam://url/CommunityFilePage/<id>`, `steam://url/SteamWorkshopPage/431960`.
- My wallpapers, playing and lighting work as before when Steam can't be reached.
- Existing style of code, comments, log lines and page. English only. The repository is public.

## Review Focus

1. Steam's page looks different than expected, or is an error page or a sign-in page: a readable sentence and "Open the Workshop in Steam", no empty list without a word.
2. Fast typing and scrolling: an old answer never shows under a new search; no item twice when the list moves on between two pages.
3. No internet, or Steam says "too many requests" (429): said so, "Try again" works, no hammering.
4. Steam isn't running, isn't installed, or the user closes it without subscribing: "Waiting for Steam" ends by itself, and the card can be clicked again.
5. An item that was subscribed to earlier and is still downloading, or half there: not "Play" before all of it is there.

---

### Task 1: The list, from Steam to the bridge

The riskiest part first: Steps 1 and 2 show what Steam really sends.

**Files:**
- Create: `crates/core/src/wallpapers/workshop.rs`, `app/src/workshop.rs`
- Modify: `crates/core/src/wallpapers/mod.rs`, `app/src/{lib,net,commands,studio,wallpapers}.rs`, `app/capabilities/main.json`, `app/tauri.conf.json`, `ui/bridge.js`, `.github/workflows/windows.yml`
- Test: in the two new files, `tests/ui/bridge.test.js`, `app/tests/page_rights.rs`

**Interfaces, core:**
- `enum Sort { Trend, TopRated, Newest, MostSubscribed }`; `struct Query { search: String, sort: Sort, kind: Option<Kind>, adult: bool, page: u32 }`
- `enum Ask { List(Url), Item(Url, String) }`, `Query::ask(&self) -> Ask`: `Item` (address and form body of `ISteamRemoteStorage/GetPublishedFileDetails/v1/`) if the search is a number of 6 to 20 digits or a link to an item, else `List`.
  List: `https://steamcommunity.com/workshop/browse/?appid=431960&section=readytouseitems&browsesort=<s>&actualsort=<s>&p=<n>&numperpage=30`, `<s>` = `trend` (with `&days=7`), `toprated`, `mostrecent`, `totaluniquesubscribers`; `&searchtext=`; `&requiredtags[]=` for the kind and, without adult, `Everyone`; `&excludedtags[]=Application`.
- `struct Found { id: String, title: String, picture: Option<String>, kind: Option<Kind>, subscribers: u64, size: u64 }`, `struct Page { items: Vec<Found>, pages: u32, count: u64 }`
- `read_list(html: &str) -> Result<Page, Unreadable>`, `read_item(json: &str) -> Result<Page, Unreadable>`. The list is a JSON object with `eresult`, `total_pages`, `total_count`, `results[]` (`publishedfileid`, `title`, `preview_url`, `file_size` as text or number, `subscriptions`, `tags[]` with `tag`/`display_name`), inside a JavaScript string of the page, so escaped once or more. Take the string apart with `serde_json`, not by counting braces, if the page allows it. Items of other apps, of the kind Application, or without a proper number are left out.

**Interfaces, app and bridge:**
- Commands `workshop_browse(query)` -> `{ items, page, pages, count }` or `{ error, unreadable }`; `workshop_open(id | null)` -> `{ ok }` or `{ error }`; both in `capabilities/main.json` as the others.
- `items[]`: `{ id, title, picture, kind, subscribers, size, path }`; `path` is the wallpaper's path in the library if it is there and can be played, else null.
- Event `workshop-arrived` `{ id, path }`: after `workshop_open(id)` the app looks for the item every 3 s for 15 minutes (its folder in every Steam library's `steamapps/workshop/content/431960/<id>`, and that Steam has finished it: `appworkshop_431960.acf` lists it, nothing of it is left in `downloads`), then reads the library anew. Without success `{ id, path: null }`. At most 20 are waited for.
- `window.rgb.wallpapers.browse(query)`, `.openInSteam(id)`, `.onArrived(cb)`.

- [ ] **Step 1: See what Steam sends.** An `#[ignore]`d test `steam_still_answers` in `app/src/workshop.rs` that fetches the first page, a search for `rain`, page 2, and one item by number, and prints: status, size, host after redirects, which markers of the list are there, the first item's fields, 300 characters around the marker. Run it once in a job of its own on the Windows runner (this sandbox can't reach Steam). Expected: the list as described above. If it is different, write down how, and read that.
- [ ] **Step 2: Failing tests** for `Query::ask` (every sort, kind, adult, words with space, `&`, `ü`, a number, both forms of link, too long, page 0 and 5000) and for `read_list`/`read_item` with samples made by hand after what Step 1 showed (no copy of Steam's page): escaped once and twice, a title with quotes, `\u` and `</script>`, missing fields, an Application, another app's item, a picture from another host (dropped), an empty list, an error page, a sign-in page, 9 MB of nonsense.
- [ ] **Step 3: Write** `workshop.rs` in core until they pass.
- [ ] **Step 4: Failing tests** for the app's part against a made-up server and folders: one request at a time with 1 s between, kept answers, 429 and no network as sentences, a redirect to another host refused, the cap, arrival only when complete, waiting that ends, `workshop_open` with anything but digits refused.
- [ ] **Step 5: Write** the app's part, the commands and the bridge.
- [ ] **Step 6:** the job of Step 1 becomes a step of the workflow's `tests` job that runs `steam_still_answers`; if Steam doesn't answer at all it warns, if it answers and can't be read it fails.
- [ ] **Step 7: Commit** `Read Steam's Workshop for wallpapers`

### Task 2: The Browse view

**Files:**
- Modify: `ui/index.html`, `tests/ui/{page.spec.js,fake-app.js}`

**Interfaces:**
- Consumes: Task 1's `browse`, `openInSteam`, `onArrived`; the page's `wpPick`, monitors and status.
- Setting `workshopAdult` (bool), kept as the page's other own settings.

- [ ] **Step 1: Failing page tests**: nothing is asked before Browse is opened; cards in Steam's order; scrolling near the end asks for the next page once, and stops after the last; no item twice; typing asks once, 400 ms after the last letter; an old answer under a new search isn't shown; sort, kind and adult ask anew from page 1 and scroll to the top; a click opens Steam and says "Waiting for Steam"; `onArrived` makes it "Play", with `path: null` it can be clicked again; a card with `path` plays for the chosen monitor and shows playing/failed like My wallpapers; errors with "Try again" and "Open the Workshop in Steam"; titles are text, never markup; keyboard: tab through cards, Enter; the view, search and scroll position stay when changing to My wallpapers and back.
- [ ] **Step 2: Build it** in the look of the tab: the two views as the page's segmented buttons (`.seg`), cards as `.wp-card`, pictures 3:2, `loading="lazy"`, with a plain place until they are there and if they fail. Subscribers short (`12.3k`), size in MB or GB. Cards far outside the view give their pictures back, so that an hour of scrolling doesn't fill the memory; at most 1000 cards, then "Search to narrow it down".
- [ ] **Step 3: Pictures** at 1280x800 and 760 wide, in two accent colors: list, waiting, playing, error, loading. Look at them.
- [ ] **Step 4: Commit** `Browse the Workshop in the Wallpapers tab`

### Task 3: Prove it on Windows

**Files:**
- Modify: `tools/smoke-wallpaper.ps1`, `README.md`, `Cargo.toml` (version `1.4.0`)

- [ ] **Step 1:** in the check of the wallpapers: open Browse in the real page, at least 20 cards from the real Steam, their pictures really drawn, a search, the next page by scrolling. If Steam doesn't answer the runner, say so in the summary. A click on a card with a made-up handler for `steam:` in the user's part of the registry: it is started with the right address and not as admin. Then the script puts the item's folder and `acf` entry there: the card says "Play", and it plays.
- [ ] **Step 2: README:** the Browse view, where the list comes from, that Subscribe is pressed in Steam, what happens when Steam changes its page.
- [ ] **Step 3: Run** the whole workflow. Expected: every job green; lighting (`pace`) as before.
- [ ] **Step 4: Commit** `Check the Workshop browser on Windows`
