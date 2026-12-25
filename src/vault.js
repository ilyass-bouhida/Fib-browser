// Runs at the start of every top-level document. It never fills
// anything on its own: it tells the app when a login form is sent, whether
// the page that follows still asks for a password, and when the person
// clicks a login field; it fills only when the app calls the fill function
// after the person picked an account.
(() => {
  'use strict';
  if (window.top !== window) return;
  const webview = window.chrome && window.chrome.webview;
  if (!webview) return;

  const post = (message) => {
    message.nea = 'vault';
    try { webview.postMessage(message); } catch (_) { /* the view is closing */ }
  };
  const valueSetter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
  const TEXT_TYPES = ['text', 'email', 'tel', 'url'];
  const isInput = (el) => el instanceof HTMLInputElement;
  const isPassword = (el) => isInput(el) && el.type === 'password';
  const isText = (el) => isInput(el) && TEXT_TYPES.includes(el.type);
  const visible = (el) => {
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0 && getComputedStyle(el).visibility !== 'hidden';
  };
  const scopeOf = (el) => (el && (el.form || (el.closest && el.closest('form')))) || document;
  const passwords = (root) => Array.from(root.querySelectorAll('input[type=password]')).filter(visible);
  // A login's user field keeps its own autocomplete value here once this
  // script turns the engine's suggestions off on it (`quiet`).
  const own = new WeakMap();
  const autocompleteOf = (el) => (own.has(el) ? own.get(el) : el.autocomplete || '');
  const tagged = (el) => /\b(username|email)\b/.test(autocompleteOf(el));

  // The user name of a password field: the one marked as such, else the
  // last text field before it, else the first one of its form.
  const usernameFor = (password) => {
    const fields = Array.from(scopeOf(password).querySelectorAll('input')).filter(isText);
    const marked = fields.find(tagged);
    if (marked) return marked;
    const shown = fields.filter(visible);
    let before = null;
    for (const el of shown) {
      if (el.compareDocumentPosition(password) & Node.DOCUMENT_POSITION_FOLLOWING) before = el;
    }
    return before || shown[0] || null;
  };
  const looksLikeUsername = (el) => isText(el) && (tagged(el) || passwords(scopeOf(el)).length > 0);
  // The engine keeps what was typed in a field and lists it under the field
  // (its form history): on a login's user field that list opened on top of
  // the app's list of accounts. Off on that field, before the engine asks
  // (mousedown and focus come first). A password field shows none.
  const quiet = (el) => {
    if (!looksLikeUsername(el) || own.has(el)) return;
    own.set(el, el.autocomplete || '');
    el.setAttribute('autocomplete', 'off');
  };

  // A login that stays on the same document (a single-page app) is over
  // when its password field goes away.
  let watching = 0;
  const capture = (root) => {
    const password = passwords(root).find((el) => el.value);
    if (!password) return;
    const user = usernameFor(password);
    post({ kind: 'submit', username: user ? user.value : '', password: password.value });
    clearInterval(watching);
    let ticks = 0;
    watching = setInterval(() => {
      ticks += 1;
      if (!password.isConnected || !visible(password)) {
        clearInterval(watching);
        post({ kind: 'page', hasPassword: passwords(document).length > 0 });
      } else if (ticks > 20) {
        clearInterval(watching);
      }
    }, 500);
  };

  // The app's list of accounts under a field: 0 closed, 1 open, 2 open
  // with a row picked. Set by the app; while it is open, the keys that move
  // in it go to the app instead of the page.
  let menu = 0;
  let anchor = null;
  const dismiss = () => {
    if (menu) post({ kind: 'dismiss' });
  };
  const offer = (el) => {
    anchor = el;
    const r = el.getBoundingClientRect();
    const scale = window.devicePixelRatio || 1;
    const px = (v) => Math.round(v * scale);
    post({
      kind: 'field',
      left: px(r.left),
      top: px(r.top),
      right: px(r.right),
      bottom: px(r.bottom),
      // What is typed narrows the list; a password never leaves the page.
      value: isPassword(el) ? '' : el.value,
    });
  };
  const MENU_KEYS = ['ArrowDown', 'ArrowUp', 'Escape'];

  let lastKey = '';
  document.addEventListener('submit', (e) => capture(scopeOf(e.target)), true);
  // The key goes to the app on keydown, the earliest moment, because the app
  // fills only while Enter is still physically down. `isTrusted` guards this
  // script only: a page script can post the same message itself, so the app
  // does not take the message as proof of a key press.
  document.addEventListener('keydown', (e) => {
    lastKey = e.key;
    if (menu && e.isTrusted && e.target === anchor) {
      if (MENU_KEYS.includes(e.key) || (e.key === 'Enter' && menu === 2)) {
        e.preventDefault();
        e.stopImmediatePropagation();
        post({ kind: 'key', key: e.key });
        return;
      }
      if (e.key === 'Tab') dismiss();
    }
    if (e.isTrusted && e.key === 'Enter' && isPassword(e.target)) capture(scopeOf(e.target));
  }, true);
  document.addEventListener('input', (e) => {
    if (!menu || e.target !== anchor) return;
    if (isPassword(anchor)) dismiss();
    else post({ kind: 'typed', value: anchor.value });
  }, true);
  document.addEventListener('focusout', (e) => {
    if (e.target === anchor) dismiss();
  }, true);
  document.addEventListener('mousedown', (e) => {
    if (e.isTrusted) quiet(e.target);
    if (e.target !== anchor) dismiss();
  }, true);
  window.addEventListener('scroll', dismiss, true);
  window.addEventListener('pagehide', dismiss);
  Object.defineProperty(window, '__neaVaultMenu', {
    value: (state) => {
      menu = state;
    },
  });
  document.addEventListener('click', (e) => {
    if (!e.isTrusted) return;
    const target = e.target;
    if (isPassword(target) || looksLikeUsername(target)) {
      offer(target);
      return;
    }
    const button = target.closest && target.closest('button, input[type=submit], input[type=image], [role=button]');
    if (button) capture(scopeOf(button));
  }, true);
  document.addEventListener('focusin', (e) => {
    if (e.isTrusted) quiet(e.target);
    if (e.isTrusted && lastKey === 'Tab' && (isPassword(e.target) || looksLikeUsername(e.target))) offer(e.target);
  }, true);

  // Whether the page that loaded asks for a password: right after a login,
  // that means it failed and nothing is offered.
  window.addEventListener('load', () => {
    setTimeout(() => post({ kind: 'page', hasPassword: passwords(document).length > 0 }), 300);
  }, { once: true });

  const set = (el, value) => {
    el.focus();
    valueSetter.call(el, value);
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  };
  // Called by the app with the account the person chose. It checks the
  // origin again: the page may have moved on since the menu opened.
  Object.defineProperty(window, '__neaVaultFill', {
    value: (origin, username, password) => {
      menu = 0;
      if (location.origin !== origin) return false;
      const active = document.activeElement;
      const anchor = isInput(active) ? active : null;
      const field = isPassword(anchor) ? anchor : passwords(scopeOf(anchor))[0] || passwords(document)[0];
      const user = field ? usernameFor(field) : (anchor && looksLikeUsername(anchor) ? anchor : null);
      if (user) set(user, username);
      if (field) set(field, password);
      return Boolean(user || field);
    },
  });
})();
