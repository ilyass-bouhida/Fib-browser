// Nea: loaded before the code of a store extension (extension_shim.rs).
//
// The engine (WebView2) gives every tab a window of its own, of type
// "popup", and keeps no tab groups. An extension made for Chrome then finds
// no normal window, cannot group a tab, and gets nothing back from
// tabs.create and windows.create. Here the extension sees one normal window
// with every tab in it, tab groups are kept for it (in storage.session, so
// they outlive a service worker restart), the new tab is given back, and
// tabs.captureVisibleTab (which never ends in the engine) takes the picture
// through the debugger.
(() => {
  const c = globalThis.chrome;
  if (!c || !c.tabs || !c.windows || globalThis.__neaShim) return;
  globalThis.__neaShim = true;

  const WINDOW = 1;
  const NONE = -1;
  const KEY = '__neaTabGroups';
  const COLORS = ['grey', 'blue', 'red', 'yellow', 'green', 'pink', 'purple', 'cyan', 'orange'];
  const NEW_TAB = /^(chrome|edge):\/\/newtab\/?$/i;
  // A secret of this run of Nea (extension_shim.rs): pages cannot read it.
  const TOKEN = '__NEA_TOKEN__';
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const within = (promise, ms) => Promise.race([promise, sleep(ms).then(() => undefined)]);

  const bind = (ns, names) => Object.fromEntries(names.filter((n) => typeof ns?.[n] === 'function').map((n) => [n, ns[n].bind(ns)]));
  const tabs = bind(c.tabs, ['query', 'get', 'create', 'update', 'captureVisibleTab']);
  const windows = bind(c.windows, ['getLastFocused']);
  const panel = bind(c.sidePanel, ['open', 'setOptions']);
  const debug = bind(c.debugger, ['sendCommand']);

  // ---------- Nea ----------

  // A page of the tab tells Nea (chrome.webview.postMessage). A page that
  // sleeps answers nothing: its script waits, and the time limit ends it.
  const run = (tabId, func, args = [], ms = 400) =>
    within(
      c.scripting
        ?.executeScript({ target: { tabId }, func, args })
        .then((r) => r?.[0]?.result)
        .catch(() => undefined),
      ms,
    );
  // Signed with this run's key (HMAC): the page sees the message, but
  // cannot make one or change it. chrome.webview is only in the page's
  // own world.
  let key = null;
  async function sign(body) {
    key ??= await crypto.subtle.importKey('raw', new TextEncoder().encode(TOKEN), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
    const mac = new Uint8Array(await crypto.subtle.sign('HMAC', key, new TextEncoder().encode(body)));
    return [...mac].map((b) => b.toString(16).padStart(2, '0')).join('');
  }
  async function tell(tabId, message) {
    // An extension without the "scripting" permission (Screen Recorder)
    // cannot reach a page: Nea is simply not told.
    if (!c.scripting) return undefined;
    const body = JSON.stringify({ ...message, at: Date.now() });
    const signed = { nea: await sign(body), body };
    return within(
      c.scripting
        .executeScript({
          target: { tabId },
          world: 'MAIN',
          func: (m) => {
            if (!window.chrome?.webview) return false;
            window.chrome.webview.postMessage(m);
            return true;
          },
          args: [signed],
        })
        .then((r) => r?.[0]?.result)
        .catch(() => undefined),
      400,
    );
  }
  // Nea learns which of its tabs each engine tab is.
  const introduce = (tabId) => tell(tabId, { tab: tabId });

  // Whether the page of a tab is on screen. Nea parks a sleeping view 1 px
  // high, where the page still says it is visible.
  const onScreen = (tabId, ms) => run(tabId, () => document.visibilityState === 'visible' && innerHeight > 2, [], ms);

  // The tabs whose page is on screen. When no page answers in time (a busy
  // one), the last one seen on screen.
  let shown = { at: 0, ids: new Set() };
  let lastShown = null;
  async function shownTabs() {
    if (Date.now() - shown.at < 300) return shown.ids;
    const all = await tabs.query({});
    const states = await Promise.all(all.map((t) => onScreen(t.id, 1000)));
    let ids = new Set(all.filter((t, i) => states[i] === true).map((t) => t.id));
    // A page of this extension beside a site (its side panel) is not the
    // tab it acts on: the site is.
    const own = c.runtime.getURL('');
    const sites = all.filter((t) => ids.has(t.id) && !(t.url ?? '').startsWith(own)).map((t) => t.id);
    if (sites.length) ids = new Set(sites);
    if (ids.size) lastShown = [...ids][0];
    else if (all.some((t) => t.id === lastShown)) ids.add(lastShown);
    shown = { at: Date.now(), ids };
    return shown.ids;
  }

  // Brings a tab on screen and waits until it is: an extension acts on it,
  // and a tab out of sight (or asleep) draws nothing.
  async function show(tabId) {
    if (shown.ids.has(tabId) && Date.now() - shown.at < 2000) return;
    if ((await shownTabs()).has(tabId)) return;
    const message = { show: tabId };
    await introduce(tabId);
    const asked = await tell(tabId, message);
    if (!asked) await Promise.all([...shown.ids].map((id) => tell(id, message)));
    for (let i = 0; i < 20; i++) {
      await sleep(100);
      if ((await onScreen(tabId, 300)) === true) {
        lastShown = tabId;
        shown = { at: Date.now(), ids: new Set([tabId]) };
        return;
      }
    }
  }

  // ---------- groups ----------

  let state = { groups: {}, member: {}, next: 1 };
  const ready = (async () => {
    try {
      const saved = (await c.storage.session.get(KEY))[KEY];
      if (saved) state = saved;
    } catch {}
  })();
  const save = () => c.storage?.session?.set({ [KEY]: state }).catch(() => {});
  try {
    c.storage.onChanged.addListener((changes, area) => {
      if (area === 'session' && changes[KEY]?.newValue) state = changes[KEY].newValue;
    });
  } catch {}
  const groupOf = (tabId) => state.member[tabId] ?? NONE;

  // ---------- events ----------

  // Listeners of an engine event get what the engine sends, mapped; `fire`
  // calls them for what only this file knows (a tab joins a group).
  function wrapEvent(event, map) {
    if (!event?.addListener) return () => {};
    const add = event.addListener.bind(event);
    const remove = event.removeListener.bind(event);
    const has = event.hasListener.bind(event);
    const wrapped = new Map();
    event.addListener = (fn, ...rest) => {
      const w = (...args) => fn(...map(args));
      wrapped.set(fn, w);
      add(w, ...rest);
    };
    event.removeListener = (fn) => {
      remove(wrapped.get(fn) ?? fn);
      wrapped.delete(fn);
    };
    event.hasListener = (fn) => has(wrapped.get(fn) ?? fn);
    return (...args) => {
      for (const fn of wrapped.keys()) {
        try {
          fn(...args);
        } catch (e) {
          console.error(e);
        }
      }
    };
  }

  // ---------- tabs ----------

  let order = [];
  let activeWindow = null;
  let visible = null;

  const fix = (t) => {
    if (!t || typeof t !== 'object') return t;
    const index = order.indexOf(t.id);
    return {
      ...t,
      windowId: WINDOW,
      groupId: groupOf(t.id),
      index: index < 0 ? t.index : index,
      active: isActive(t),
      highlighted: isActive(t),
    };
  };

  // On screen: its page is visible; with no page to ask (about:blank, a
  // page of the browser), the window the engine saw focused last.
  const isActive = (t) => {
    if (visible?.size) return visible.has(t.id);
    return activeWindow !== null && t.windowId === activeWindow;
  };

  // The engine's tabs in their order, and which ones are on screen.
  async function refresh() {
    await ready;
    const all = await tabs.query({});
    order = all.map((t) => t.id);
    visible = await shownTabs();
    try {
      activeWindow = (await windows.getLastFocused()).id ?? null;
    } catch {
      activeWindow = null;
    }
    return all;
  }

  async function query(q = {}) {
    const { windowId, currentWindow, lastFocusedWindow, windowType, groupId, active, highlighted, index, ...rest } = q ?? {};
    const all = await refresh();
    const found = Object.keys(rest).length ? await tabs.query(rest) : all;
    return found
      .map(fix)
      .filter(
        (t) =>
          (groupId === undefined || t.groupId === groupId) &&
          (active === undefined || t.active === active) &&
          (highlighted === undefined || t.highlighted === highlighted) &&
          (index === undefined || t.index === index),
      );
  }

  async function get(id) {
    await refresh();
    return fix(await tabs.get(id));
  }

  // One at a time: the new tab is the id that was not there before.
  let creating = Promise.resolve();
  function create(props = {}) {
    const run = async () => {
      const { windowId, index, openerTabId, pinned, ...asked } = props;
      if (!asked.url || NEW_TAB.test(asked.url)) asked.url = 'about:blank';
      const before = new Set((await tabs.query({})).map((t) => t.id));
      const made = await tabs.create(asked);
      let id = made?.id;
      for (let i = 0; id === undefined && i < 100; i++) {
        await new Promise((r) => setTimeout(r, 50));
        id = (await tabs.query({})).map((t) => t.id).find((n) => !before.has(n));
      }
      if (id === undefined) throw new Error('Nea: the new tab did not appear');
      // Nea gives the new tab its view; until then a change is lost.
      for (let i = 0; i < 60; i++) {
        const tab = await tabs.get(id).catch(() => null);
        if (!tab || tab.status === 'complete') break;
        await sleep(50);
      }
      await sleep(150);
      void introduce(id);
      return get(id);
    };
    const result = creating.then(run, run);
    creating = result.catch(() => {});
    return result;
  }

  async function captureVisibleTab(...args) {
    const options = (typeof args[0] === 'object' && args[0]) || (typeof args[1] === 'object' && args[1]) || {};
    const format = options.format === 'png' ? 'png' : 'jpeg';
    const [shown] = await query({ active: true });
    if (!shown) throw new Error('Nea: no tab is on screen');
    const target = { tabId: shown.id };
    const params = format === 'jpeg' ? { format, quality: options.quality ?? 92 } : { format };
    // The engine's own command: this tab is on screen already.
    const send = debug.sendCommand ?? c.debugger.sendCommand.bind(c.debugger);
    const shot = async () => (await send(target, 'Page.captureScreenshot', params)).data;
    let data;
    try {
      data = await shot();
    } catch {
      await c.debugger.attach(target, '1.3');
      try {
        data = await shot();
      } finally {
        await c.debugger.detach(target).catch(() => {});
      }
    }
    return `data:image/${format};base64,${data}`;
  }

  // ---------- windows ----------

  async function theWindow(options = {}) {
    const window = { id: WINDOW, type: 'normal', state: 'normal', focused: true, incognito: false, alwaysOnTop: false };
    if (options?.populate) window.tabs = await query({});
    return window;
  }

  async function createWindow(props = {}) {
    const url = [].concat(props?.url ?? [])[0];
    const tab = await create({ url, active: props?.focused !== false });
    return { ...(await theWindow()), focused: props?.focused !== false, tabs: [tab] };
  }

  // ---------- tab groups ----------

  let fireGroupCreated = () => {};
  let fireGroupUpdated = () => {};
  let fireGroupRemoved = () => {};
  let fireTabUpdated = () => {};

  function dropEmptyGroups() {
    const used = new Set(Object.values(state.member));
    for (const id of Object.keys(state.groups)) {
      if (!used.has(Number(id))) {
        const group = state.groups[id];
        delete state.groups[id];
        fireGroupRemoved(group);
      }
    }
  }

  async function group(options = {}) {
    await ready;
    const ids = [].concat(options.tabIds ?? []);
    if (!ids.length) throw new Error('No tab ids given.');
    const found = await Promise.all(ids.map((id) => tabs.get(id)));
    let id = options.groupId;
    let made = null;
    if (id === undefined || id === null) {
      id = state.next++;
      made = { id, title: '', color: COLORS[(id - 1) % COLORS.length], collapsed: false, windowId: WINDOW };
      state.groups[id] = made;
    } else if (!state.groups[id]) {
      throw new Error(`No group with id: ${id}.`);
    }
    for (const tab of found) state.member[tab.id] = id;
    dropEmptyGroups();
    await save();
    if (made) fireGroupCreated({ ...made });
    await refresh();
    for (const tab of found) fireTabUpdated(tab.id, { groupId: id }, fix(tab));
    return id;
  }

  async function ungroup(tabIds) {
    await ready;
    const ids = [].concat(tabIds ?? []);
    for (const id of ids) delete state.member[id];
    dropEmptyGroups();
    await save();
    for (const id of ids) {
      try {
        fireTabUpdated(id, { groupId: NONE }, await get(id));
      } catch {}
    }
  }

  async function getGroup(id) {
    await ready;
    const found = state.groups[id];
    if (!found) throw new Error(`No group with id: ${id}.`);
    return { ...found };
  }

  async function queryGroups(q = {}) {
    await ready;
    return Object.values(state.groups)
      .filter(
        (g) =>
          (q.title === undefined || g.title === q.title) &&
          (q.color === undefined || g.color === q.color) &&
          (q.collapsed === undefined || g.collapsed === q.collapsed),
      )
      .map((g) => ({ ...g }));
  }

  async function updateGroup(id, props = {}) {
    await ready;
    const found = state.groups[id];
    if (!found) throw new Error(`No group with id: ${id}.`);
    for (const key of ['title', 'color', 'collapsed']) if (props[key] !== undefined) found[key] = props[key];
    await save();
    fireGroupUpdated({ ...found });
    return { ...found };
  }

  // ---------- the side panel ----------

  // The engine opens no side panel: the panel's page opens in a tab that
  // Nea shows beside the page it belongs to (split view), as Chrome shows
  // its panel. The extension keeps acting on that page.
  const panels = {};
  async function setPanelOptions(options = {}) {
    if (options.path) panels[options.tabId ?? '*'] = options.path;
    if (panel.setOptions) return panel.setOptions(options);
  }
  async function openPanel(options = {}) {
    try {
      if (panel.open) return await panel.open(options);
    } catch {}
    const path = panels[options.tabId] ?? panels['*'] ?? c.runtime.getManifest().side_panel?.default_path;
    if (!path) throw new Error('Nea: this extension has no side panel');
    const url = c.runtime.getURL(path);
    let target = options.tabId;
    if (target === undefined) [target] = [...(await shownTabs())];
    // Told first: Nea puts the new tab beside the page when it opens, or
    // shows the panel that is open already.
    const told = target !== undefined && (await tell(target, { panel: url }));
    const open = (await tabs.query({})).find((t) => t.url === url);
    if (open) {
      if (!told) await show(open.id);
      return;
    }
    await create({ url, active: true });
  }

  // ---------- callbacks ----------

  // Every replaced function also takes the old callback form.
  const api = (fn) =>
    function (...args) {
      const callback = typeof args[args.length - 1] === 'function' ? args.pop() : null;
      const result = fn(...args);
      if (!callback) return result;
      result.then(callback, (e) => {
        console.warn('Nea:', e);
        callback(undefined);
      });
    };

  const put = (ns, name, fn) => {
    if (!ns) return;
    try {
      ns[name] = api(fn);
    } catch (e) {
      console.warn('Nea: cannot replace', name, e);
    }
  };

  put(c.tabs, 'query', query);
  put(c.tabs, 'get', get);
  put(c.tabs, 'create', create);
  put(c.tabs, 'group', group);
  put(c.tabs, 'ungroup', ungroup);
  put(c.tabs, 'update', async (...args) => {
    const id = typeof args[0] === 'number' ? args[0] : undefined;
    const props = (typeof args[0] === 'object' ? args[0] : args[1]) ?? {};
    const { url } = props;
    if (url && NEW_TAB.test(url)) props.url = 'about:blank';
    // A tab asleep answers nothing: it comes on screen first.
    if (props.active && id !== undefined) await show(id);
    const updated = await (id === undefined ? tabs.update(props) : tabs.update(id, props));
    return fix(updated);
  });
  if (debug.sendCommand) {
    put(c.debugger, 'sendCommand', async (target, method, params) => {
      if (target?.tabId !== undefined) await show(target.tabId);
      return debug.sendCommand(target, method, params);
    });
  }
  put(c.tabs, 'move', async (ids) => {
    const list = await Promise.all([].concat(ids).map(get));
    return Array.isArray(ids) ? list : list[0];
  });
  put(c.tabs, 'highlight', async () => theWindow({ populate: true }));
  put(c.tabs, 'captureVisibleTab', captureVisibleTab);

  put(c.windows, 'get', (id, options) => theWindow(options));
  put(c.windows, 'getCurrent', (options) => theWindow(options));
  put(c.windows, 'getLastFocused', (options) => theWindow(options));
  put(c.windows, 'getAll', async (options) => [await theWindow(options)]);
  put(c.windows, 'create', createWindow);
  put(c.windows, 'update', async () => theWindow());
  // The window is all of Nea: an extension does not close it.
  put(c.windows, 'remove', async () => {});

  if (c.tabGroups) {
    put(c.tabGroups, 'get', getGroup);
    put(c.tabGroups, 'query', queryGroups);
    put(c.tabGroups, 'update', updateGroup);
    put(c.tabGroups, 'move', getGroup);
    fireGroupCreated = wrapEvent(c.tabGroups.onCreated, (a) => a);
    fireGroupUpdated = wrapEvent(c.tabGroups.onUpdated, (a) => a);
    fireGroupRemoved = wrapEvent(c.tabGroups.onRemoved, (a) => a);
  }
  if (c.sidePanel) {
    put(c.sidePanel, 'setOptions', setPanelOptions);
    put(c.sidePanel, 'open', openPanel);
  }

  fireTabUpdated = wrapEvent(c.tabs.onUpdated, ([id, change, tab]) => [id, change, fix(tab)]);
  wrapEvent(c.tabs.onCreated, ([tab]) => [fix(tab)]);
  const fireActivated = wrapEvent(c.tabs.onActivated, ([info]) => [{ ...info, windowId: WINDOW }]);
  // Closing a tab closes its engine window; to the extension the window stays.
  wrapEvent(c.tabs.onRemoved, ([id, info]) => [id, { ...info, windowId: WINDOW, isWindowClosing: false }]);
  wrapEvent(c.runtime.onMessage, ([message, sender, reply]) => [message, sender?.tab ? { ...sender, tab: fix(sender.tab) } : sender, reply]);
  wrapEvent(c.runtime.onConnect, ([port]) => {
    if (port?.sender?.tab) {
      try {
        Object.defineProperty(port, 'sender', { value: { ...port.sender, tab: fix(port.sender.tab) } });
      } catch {}
    }
    return [port];
  });

  // Nea learns each tab once its page is in.
  c.tabs.onUpdated.addListener((id, change) => {
    if (change.status === 'complete') void introduce(id);
  });
  tabs.query({}).then((all) => all.forEach((t) => void introduce(t.id)), () => {});

  // A tab that leaves keeps no group.
  c.tabs.onRemoved.addListener(async (id) => {
    await ready;
    if (state.member[id] === undefined) return;
    delete state.member[id];
    dropEmptyGroups();
    await save();
  });

  // Nea shows another tab: the engine sees another window focused.
  c.windows.onFocusChanged?.addListener(async (id) => {
    if (id === c.windows.WINDOW_ID_NONE) return;
    try {
      const [tab] = await tabs.query({ windowId: id });
      activeWindow = id;
      if (tab) fireActivated({ tabId: tab.id, windowId: WINDOW });
    } catch {}
  });

  // ---------- the toolbar button ----------

  // Nea opens nea-action.html?url=... for a click on the extension's button
  // (it has no pop-up): the button's listeners get the tab of that page, as
  // on a click in Chrome.
  if (c.action?.onClicked && typeof ServiceWorkerGlobalScope !== 'undefined') {
    const fireClicked = wrapEvent(c.action.onClicked, ([tab]) => [fix(tab)]);
    c.runtime.onMessage.addListener((message, sender, reply) => {
      if (!message || message.neaAction === undefined) return false;
      (async () => {
        const found = (await query({}).catch(() => [])).filter((t) => t.url === message.neaAction);
        const tab = found.find((t) => t.active) ?? found[0];
        if (tab) fireClicked(tab);
        reply(!!tab);
      })();
      return true;
    });
  }
})();
