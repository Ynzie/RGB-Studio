// window.rgb: how the page talks to the app. Every function is one of the app's
// commands (app/src/commands.rs), every on... function one of its events.
(function () {
  const { invoke, convertFileSrc } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;

  // A call fails as a whole when an argument is missing. null counts as "none".
  function sent(args) {
    const all = {};
    for (const [name, value] of Object.entries(args || {})) all[name] = value === undefined ? null : value;
    return all;
  }
  const ask = (cmd, args) => invoke(cmd, sent(args));

  // For calls whose reply says `ok`: if the call itself fails, that is a failure
  // like any other.
  const failed = (e) => ({ ok: false, error: (e && e.message) || String(e) });
  const tell = (cmd, args) => ask(cmd, args).catch(failed);

  // ---- One after the other ----
  // Two calls can overtake each other on their way to the app. Where the order
  // matters, the next one is sent when the one before has its answer.
  //
  // A slider is faster than that. So a new call takes the place of a waiting one
  // with the same `key`: it sets the same things, and nobody has seen the old
  // values yet. It still goes to the end of the line. `past` says which waiting
  // calls in between don't care whether the old one was carried out.
  function line(send) {
    const waiting = [];
    let busy = false;

    async function run() {
      busy = true;
      while (waiting.length) {
        const { cmd, args, done } = waiting.shift();
        const answer = send(cmd, args);
        await answer.catch(() => {});
        done.forEach((resolve) => resolve(answer));
      }
      busy = false;
    }

    function replaced(key, past) {
      for (let i = waiting.length - 1; i >= 0; i--) {
        if (waiting[i].key === key) return waiting.splice(i, 1)[0].done;
        if (!past(waiting[i].cmd)) break;
      }
      return [];
    }

    return (cmd, args, key = null, past = () => true) => new Promise((resolve) => {
      const done = key === null ? [] : replaced(key, past);
      // A copy, as the page may change its lists while this waits.
      waiting.push({ cmd, args: JSON.parse(JSON.stringify(sent(args))), key, done: [...done, resolve] });
      if (!busy) run();
    });
  }

  // What a change sets, without the values. null can mean "leave it as it is",
  // so it isn't the same as a value.
  const names = (o) => Object.entries(o || {}).filter(([, v]) => v !== undefined)
    .map(([name, v]) => (v === null ? name + '=null' : name)).sort();
  const sets = (partial) => JSON.stringify([names(partial), names(partial && partial.params)]);

  // Everything that changes the look, and the profiles made of it.
  const look = line(tell);
  const SET = 'device_set_state', ALL = 'device_apply_all';
  // "Apply to all" also remembers the first device's look, so a change of one
  // device before it must not be left out.
  const setDeviceState = (deviceId, partial) => look(SET, { deviceId, partial },
    `${SET} ${deviceId} ${sets(partial)}`, (cmd) => cmd === SET);
  const applyAll = (partial) => look(ALL, { partial },
    `${ALL} ${sets(partial)}`, (cmd) => cmd === SET || cmd === ALL);

  const titleBar = line(ask), keepPage = line(ask), brightness = line(tell), orientation = line(tell);
  const overlaySettings = line(tell), overlaySwitch = line(tell);
  // Looking at a picked wallpaper can take a while. The volume doesn't wait.
  const wallpaper = line(tell), wallpaperSettings = line(tell), wallpaperLook = line(tell);

  // ---- Events ----
  const listening = [];
  const on = (event) => (cb) => {
    listening.push(listen(event, (e) => cb(e.payload)).catch((e) => console.error('no ' + event + ' events:', e)));
  };

  window.rgb = {
    // Everything an opening page shows. Not before its listeners are there, or
    // a change right after the answer would go unseen.
    attach: () => Promise.all(listening).then(() => ask('app_attach')),
    // OpenRGB is always the one on this PC, so the address isn't passed on.
    connect: (_host, _port) => tell('openrgb_connect'),
    refresh: () => tell('openrgb_refresh'),
    onDevicesUpdated: on('devices-updated'),
    onConnLost: on('conn-lost'),
    onConnRestored: on('conn-restored'),
    onRingSynced: on('ring-synced'),
    onRingSyncFailed: on('ring-sync-failed'),
    listEffects: () => ask('effects_list'),
    setDeviceState,
    resizeZone: (deviceId, zoneId, size) => tell('device_resize_zone', { deviceId, zoneId, size }),
    autoSetZones: (mode) => tell('zones_auto_set', { mode }),
    setZoneFormat: (deviceId, zoneId, format, physical) => tell('zone_set_format', { deviceId, zoneId, format, physical }),
    applyAll,

    sensors: () => ask('sensors_get'),
    hw: () => ask('hw_get'),
    onHwChanged: on('hw-changed'),
    openPawnio: () => ask('app_open_pawnio'),
    periph: {
      scan: () => tell('periph_scan'),
      saveMouse: (id, cfg) => tell('periph_save_mouse', { id, cfg }),
      restoreMouse: (id) => tell('periph_restore_mouse', { id }),
      liveDpi: (id, dpi) => tell('periph_live_dpi', { id, dpi }),
      battery: (id) => tell('periph_mouse_battery', { id }),
      integrations: () => ask('periph_integrations'),
      kbScan: () => tell('periph_kb_scan'),
      kbSave: (want) => tell('periph_kb_save', { want }),
      kbRestore: () => tell('periph_kb_restore'),
      pickApp: () => tell('periph_pick_app'),
      runAction: (act) => tell('periph_run_action', { act }),
    },
    appInfo: () => ask('app_info'),
    update: {
      status: () => ask('update_status'),
      check: () => ask('update_check'),
      install: () => ask('update_install'),
      onStatus: on('update-status'),
    },
    win: {
      minimize: () => ask('window_minimize'),
      toggleMaximize: () => ask('window_toggle_maximize'),
      hide: () => ask('window_hide'),
      // Whether the page has changes that would be lost with it.
      keepPage: (keep) => keepPage('window_keep_page', { keep: !!keep }, 'keep'),
    },
    setTitleBar: (bg) => titleBar('app_titlebar', { bg }, 'bg'),
    openLogs: () => ask('app_open_logs'),
    getSettings: () => ask('settings_get'),
    setSettings: (partial) => look('settings_set', { partial }),
    giphyDownload: (url, id) => tell('giphy_download', { url, id }),
    // The page can't open a file by its path; this is the address the app
    // serves the ones it has allowed at.
    fileUrl: (path) => convertFileSrc(path),

    loadProfiles: () => ask('profiles_load'),
    saveProfile: (name) => look('profiles_save', { name }),
    applyProfile: (name) => look('profiles_apply', { name }),

    lcd: {
      init: () => tell('lcd_init'),
      status: () => tell('lcd_status'),
      liquid: () => tell('lcd_liquid'),
      brightness: (pct) => brightness('lcd_brightness', { pct }, 'pct'),
      orientation: (deg) => orientation('lcd_orientation', { deg }, 'deg'),
      pickImage: () => tell('lcd_pick_image'),
      sendGif: (path) => tell('lcd_gif', { path }),
      sendImage: (path) => tell('lcd_image', { path }),
      pushFrame: (dataUrl) => tell('lcd_push_frame', { dataUrl }),
      ring: (mode, colors, speed) => tell('lcd_ring', { mode, colors, speed }),
      info: () => tell('lcd_info'),
      overlayGet: () => tell('lcd_overlay_get'),
      overlaySet: ({ layout, showMedia, intervalMs } = {}) =>
        overlaySettings('lcd_overlay_set', { layout, showMedia, intervalMs }, names({ layout, showMedia, intervalMs }).join()),
      overlayRun: (on) => overlaySwitch('lcd_overlay_run', { on: !!on }),
      onOverlay: on('lcd-overlay'),
      onRestore: on('lcd-restore'),
    },

    wallpapers: {
      // The answers of both have all filters too: { only, types, categories,
      // ratings, resolutions: [{ name, tags: [{ tag, label }] }], genres }, also if
      // the wallpapers can't be read. `needs` of an item, here and in browse(): the id
      // of the one that it is based on, if that isn't here. It is out of a stranger's
      // file, so the user should see that one, as browse() finds it, before subscribing.
      get: () => tell('wallpapers_get'),
      scan: () => tell('wallpapers_scan'),
      set: (partial) => wallpaperSettings('wallpapers_set', { partial }, names(partial).join()),
      // No monitor: all of them. No path: nothing is shown there any more.
      pick: (monitorId, path) => wallpaper('wallpapers_pick', { monitorId, path }),
      add: () => tell('wallpapers_add'),
      remove: (path) => wallpaper('wallpapers_remove', { path }),
      // What can be changed of one wallpaper: { own: [{ key, label, kind, shown, and
      // but for a heading: value, default }], fileSettings, picture, can }. `can` has
      // the names of what `picture` has. All three answer with all of it.
      look: (path) => wallpaperLook('wallpapers_look', { path }),
      // The change: { own: { key: value }, picture: { name: value } }.
      setLook: (path, change) => wallpaperLook('wallpapers_set_look', { path, change },
        JSON.stringify([path, names(change && change.own), names(change && change.picture)])),
      // Back to the start: 'own' or 'picture'.
      resetLook: (path, what) => wallpaperLook('wallpapers_reset_look', { path, what }),
      onStatus: on('wallpapers-status'),
      onMonitors: on('wallpapers-monitors'),
      // A page of Steam's Workshop. The query: { search, sort, days, page, and lists
      // of tags as get() has them: only, types, categories, ratings, resolutions,
      // genres: { wanted, hidden } }. sort: trend (of 1, 7, 30, 90, 180 or 365 days),
      // topRated, newest, updated, mostSubscribed or, for a search, match. What is
      // left out is as at first; in an empty list nothing is chosen, so nothing is
      // found. Several wanted genres: any of them, and the hidden ones don't matter.
      // A page without items isn't the end as long as there are more pages.
      browse: (query) => tell('workshop_browse', { query }),
      // No id: the whole Workshop.
      openInSteam: (id) => tell('workshop_open', { id }),
      // An item that was opened in Steam isn't waited for any more. `listed`: it is
      // there, and without a path it can't be played. `why`: for the user, if there
      // is anything to say.
      onArrived: on('workshop-arrived'),
      // One click in Steam's place. `ok` only says that it is being done, and
      // onProgress tells the rest, also of a second call for the same item, which
      // does nothing. If it fails, openInSteam is the other way.
      subscribe: (id) => tell('workshop_subscribe', { id }),
      // Takes it off the monitors first. The page has asked before. Also gives up a
      // download.
      unsubscribe: (id) => tell('workshop_unsubscribe', { id }),
      // { id, wish: 'subscribe' or 'unsubscribe', state, done, of, why }. The states:
      // asking; downloading, with the bytes in done and of (0 while Steam doesn't say
      // how much it is); done, then onArrived tells when it can be played; gone, once
      // it is unsubscribed from, and with a `why` once more when its files are deleted;
      // failed. `why` is for the user, and there for each failure. An item in browse()
      // has the same as `progress` while it goes on.
      onProgress: on('workshop-progress'),
    },
  };
})();
