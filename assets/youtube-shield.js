// FiB Brave-grade YouTube Ad Blocker (runs at document_start before YouTube JS)
// Layer 1: Prunes adPlacements / playerAds / adSlots / enforcement payloads from
//          ytInitialPlayerResponse, ytInitialData, JSON.parse, and fetch Response.json.
// Layer 2: Neutralizes YouTube ad/telemetry requests with clean empty 200 responses.
// Layer 3: Cosmetic ad hiding + safe SSAI fallback skipper (never pauses real videos).
(() => {
  if (!/(^|\.)youtube\.com$/i.test(location.hostname)) return;
  if (window.__fibYtShield) return;
  window.__fibYtShield = true;

  // Respect FiB's per-site Shield & Aggressive toggles via local synchronous check.
  try {
    const xhr = new XMLHttpRequest();
    xhr.open("GET", "/*STATE_PATH*/", false);
    xhr.send();
    if (xhr.status === 200) {
      const state = JSON.parse(xhr.responseText);
      if (!state || !state.on || !state.aggressive) return;
    }
  } catch (_) {}

  // --- 1. Fast, targeted JSON pruner (Brave / uBlock json-prune technique) ---
  const AD_KEYS = [
    "adPlacements",
    "playerAds",
    "adSlots",
    "adBreakHeartbeatParams",
    "adBreakParams",
  ];

  const FEED_AD_KEYS = [
    "adSlotRenderer",
    "promotedSparklesWebRenderer",
    "promotedSparklesTextSearchRenderer",
    "promotedVideoRenderer",
    "inFeedAdLayoutRenderer",
    "bannerPromoRenderer",
    "displayAdRenderer",
    "statementBannerRenderer",
    "actionCompanionAdRenderer",
    "compactPromotedVideoRenderer",
    "brandVideoShelfRenderer",
    "brandVideoSingletonRenderer",
  ];

  const isFeedAdItem = (item) => {
    if (!item || typeof item !== "object") return false;
    for (let i = 0; i < FEED_AD_KEYS.length; i++) {
      if (FEED_AD_KEYS[i] in item) return true;
    }
    const r = item.richItemRenderer && item.richItemRenderer.content;
    if (r && typeof r === "object") {
      for (let i = 0; i < FEED_AD_KEYS.length; i++) {
        if (FEED_AD_KEYS[i] in r) return true;
      }
    }
    return false;
  };

  const pruneFeedArray = (arr) => {
    if (!Array.isArray(arr) || arr.length === 0) return;
    for (let i = arr.length - 1; i >= 0; i--) {
      if (isFeedAdItem(arr[i])) {
        arr.splice(i, 1);
      }
    }
  };

  const pruneObject = (obj, depth) => {
    if (!obj || typeof obj !== "object" || depth > 6) return obj;

    if (Array.isArray(obj)) {
      pruneFeedArray(obj);
      if (depth < 4) {
        for (let i = 0; i < obj.length; i++) {
          const el = obj[i];
          if (el && typeof el === "object") {
            if ("playerResponse" in el || "adPlacements" in el || "contents" in el || "items" in el) {
              pruneObject(el, depth + 1);
            }
          }
        }
      }
      return obj;
    }

    for (let i = 0; i < AD_KEYS.length; i++) {
      const k = AD_KEYS[i];
      if (k in obj) {
        try { delete obj[k]; } catch (_) {}
      }
    }

    // Neutralize anti-adblock enforcement payloads
    if (obj.auxiliaryUi && obj.auxiliaryUi.messageRenderers) {
      const mr = obj.auxiliaryUi.messageRenderers;
      if ("bkaEnforcementMessageViewModel" in mr) delete mr.bkaEnforcementMessageViewModel;
      if ("enforcementMessageViewModel" in mr) delete mr.enforcementMessageViewModel;
    }

    // Nested playerResponse (Shorts / reel_item_watch / watch_next)
    if (obj.playerResponse && typeof obj.playerResponse === "object") {
      pruneObject(obj.playerResponse, depth + 1);
    }

    // Prune feed ad slots in browse/next/search responses
    if (Array.isArray(obj.contents)) pruneObject(obj.contents, depth + 1);
    if (Array.isArray(obj.items)) pruneObject(obj.items, depth + 1);
    if (obj.contents && typeof obj.contents === "object" && !Array.isArray(obj.contents)) {
      pruneObject(obj.contents, depth + 1);
    }
    if (obj.twoColumnBrowseResultsRenderer) pruneObject(obj.twoColumnBrowseResultsRenderer, depth + 1);
    if (obj.twoColumnWatchNextResults) pruneObject(obj.twoColumnWatchNextResults, depth + 1);
    if (obj.twoColumnSearchResultsRenderer) pruneObject(obj.twoColumnSearchResultsRenderer, depth + 1);
    if (obj.primaryContents) pruneObject(obj.primaryContents, depth + 1);
    if (obj.secondaryResults) pruneObject(obj.secondaryResults, depth + 1);
    if (obj.sectionListRenderer) pruneObject(obj.sectionListRenderer, depth + 1);
    if (obj.itemSectionRenderer) pruneObject(obj.itemSectionRenderer, depth + 1);
    if (obj.richGridRenderer) pruneObject(obj.richGridRenderer, depth + 1);
    if (Array.isArray(obj.tabs)) {
      for (let i = 0; i < obj.tabs.length; i++) {
        const tab = obj.tabs[i] && obj.tabs[i].tabRenderer;
        if (tab && tab.content) pruneObject(tab.content, depth + 1);
      }
    }
    if (Array.isArray(obj.onResponseReceivedActions)) {
      for (let i = 0; i < obj.onResponseReceivedActions.length; i++) {
        const a = obj.onResponseReceivedActions[i];
        if (a && a.appendContinuationItemsAction && Array.isArray(a.appendContinuationItemsAction.continuationItems)) {
          pruneFeedArray(a.appendContinuationItemsAction.continuationItems);
        }
      }
    }
    if (Array.isArray(obj.onResponseReceivedEndpoints)) {
      for (let i = 0; i < obj.onResponseReceivedEndpoints.length; i++) {
        const e = obj.onResponseReceivedEndpoints[i];
        if (e && e.appendContinuationItemsAction && Array.isArray(e.appendContinuationItemsAction.continuationItems)) {
          pruneFeedArray(e.appendContinuationItemsAction.continuationItems);
        }
      }
    }
    if (obj.playerOverlays && obj.playerOverlays.playerOverlayRenderer) {
      delete obj.playerOverlays.playerOverlayRenderer.adSlotRenderer;
    }

    return obj;
  };

  const mightHaveYtAds = (val) => {
    if (!val || typeof val !== "object") return false;
    return (
      "adPlacements" in val ||
      "playerAds" in val ||
      "adSlots" in val ||
      "adBreakHeartbeatParams" in val ||
      "playerResponse" in val ||
      "auxiliaryUi" in val ||
      "twoColumnBrowseResultsRenderer" in val ||
      "twoColumnWatchNextResults" in val ||
      "onResponseReceivedActions" in val ||
      "onResponseReceivedEndpoints" in val
    );
  };

  // --- 2. Trap window.ytInitialPlayerResponse & window.ytInitialData at document_start ---
  const trapGlobal = (name) => {
    let current = window[name];
    if (current && typeof current === "object") {
      pruneObject(current, 0);
    }
    try {
      Object.defineProperty(window, name, {
        configurable: true,
        enumerable: true,
        get() {
          return current;
        },
        set(val) {
          current = val && typeof val === "object" ? pruneObject(val, 0) : val;
        },
      });
    } catch (_) {}
  };
  trapGlobal("ytInitialPlayerResponse");
  trapGlobal("ytInitialData");

  // --- 3. Hook JSON.parse & Response.prototype.json for SPA navigations ---
  try {
    const origParse = JSON.parse;
    JSON.parse = function (...args) {
      const res = origParse.apply(this, args);
      if (mightHaveYtAds(res)) {
        try { pruneObject(res, 0); } catch (_) {}
      }
      return res;
    };
  } catch (_) {}

  try {
    const origRespJson = Response.prototype.json;
    Response.prototype.json = function (...args) {
      return origRespJson.apply(this, args).then((data) => {
        if (mightHaveYtAds(data)) {
          try { pruneObject(data, 0); } catch (_) {}
        }
        return data;
      });
    };
  } catch (_) {}

  // --- 4. Neutralize YouTube ad/telemetry fetch calls cleanly (200 OK empty) ---
  try {
    const adUrlRe = /(\/pagead\/|\/api\/stats\/ads|\/ptracking|\/get_midroll_info|doubleclick\.net|googlesyndication\.com|googleadservices\.com)/i;
    const origFetch = window.fetch;
    if (origFetch) {
      window.fetch = function (input, init) {
        try {
          const url = typeof input === "string" ? input : input && input.url ? input.url : "";
          if (url && adUrlRe.test(url)) {
            return Promise.resolve(new Response("", { status: 200, statusText: "OK" }));
          }
        } catch (_) {}
        return origFetch.apply(this, arguments);
      };
    }
  } catch (_) {}

  // --- 5. Cosmetic CSS injected immediately at document_start ---
  const YT_CSS = [
    "ytd-ad-slot-renderer, ytd-in-feed-ad-layout-renderer, ytd-banner-promo-renderer,",
    "ytd-promoted-sparkles-web-renderer, ytd-promoted-sparkles-text-search-renderer,",
    "ytd-promoted-video-renderer, ytd-display-ad-renderer, ytd-companion-slot-renderer,",
    "ytd-action-companion-ad-renderer, ytd-statement-banner-renderer, ytd-merch-shelf-renderer,",
    "#masthead-ad, #player-ads, ytd-player-legacy-desktop-watch-ads-renderer,",
    ".ytp-ad-overlay-container, .ytp-ad-text-overlay, .ytp-ad-message-container,",
    ".ytp-featured-product, ytd-engagement-panel-section-list-renderer[target-id='engagement-panel-ads'],",
    "ytd-reel-video-renderer:has(ytd-ad-slot-renderer),",
    "ytd-enforcement-message-view-model, tp-yt-paper-dialog:has(ytd-enforcement-message-view-model)",
    "{ display: none !important; }",
  ].join("\n");

  const ensureCss = () => {
    if (document.getElementById("fib-yt-shield-css")) return;
    const root = document.head || document.documentElement;
    if (!root) return;
    const st = document.createElement("style");
    st.id = "fib-yt-shield-css";
    st.textContent = YT_CSS;
    root.appendChild(st);
  };
  ensureCss();
  document.addEventListener("DOMContentLoaded", ensureCss, { once: true });

  // --- 6. Unsolicited-Pause Guard (blocks YouTube auto-pause / anti-adblock pause without user touch) ---
  let lastUserGesture = 0;
  const markGesture = () => { lastUserGesture = Date.now(); };
  ["pointerdown", "mousedown", "click", "keydown", "touchstart"].forEach((ev) => {
    window.addEventListener(ev, markGesture, { capture: true, passive: true });
  });

  const isMainYtVideo = (el) => {
    if (!el || el.tagName !== "VIDEO") return false;
    return !!(el.closest && el.closest("#movie_player, #shorts-player"));
  };

  // Track videos that have genuinely been playing
  document.addEventListener("playing", (e) => {
    const v = e.target;
    if (isMainYtVideo(v)) {
      v.__fibWasPlaying = true;
      v.__fibUserPaused = false;
    }
  }, true);

  // Guard HTMLMediaElement.prototype.pause against unsolicited programmatic pauses
  try {
    const origPause = HTMLMediaElement.prototype.pause;
    HTMLMediaElement.prototype.pause = function () {
      try {
        if (
          isMainYtVideo(this) &&
          this.__fibWasPlaying &&
          !this.__fibUserPaused &&
          !this.ended &&
          this.readyState >= 2 &&
          Date.now() - lastUserGesture > 1500
        ) {
          // Unsolicited pause (no click/key in last 1.5s): ignore so video keeps playing
          return;
        }
        if (isMainYtVideo(this) && Date.now() - lastUserGesture <= 1500) {
          this.__fibUserPaused = true;
        }
      } catch (_) {}
      return origPause.apply(this, arguments);
    };
  } catch (_) {}

  // Safety net: if a native/internal pause event still fires without user touch, resume immediately
  document.addEventListener("pause", (e) => {
    const v = e.target;
    if (
      isMainYtVideo(v) &&
      v.__fibWasPlaying &&
      !v.__fibUserPaused &&
      !v.ended &&
      v.readyState >= 2 &&
      Date.now() - lastUserGesture > 1500
    ) {
      setTimeout(() => {
        if (v.paused && !v.ended && !v.__fibUserPaused && Date.now() - lastUserGesture > 1500) {
          try { v.play(); } catch (_) {}
        }
      }, 60);
    }
  }, true);

  // Keep YouTube's inactivity timestamp fresh so "Video paused. Continue watching?" never triggers
  setInterval(() => {
    try { window._lact = Date.now(); } catch (_) {}
  }, 30000);

  // --- 7. Safe SSAI fallback (only triggers if a server-stitched ad bypasses JSON pruning) ---
  let wasMutedBeforeAd = null;
  let skippedAdAt = 0;

  const fallbackGuard = () => {
    ensureCss();
    const player = document.getElementById("movie_player");
    const video = player ? player.querySelector("video.html5-main-video") : null;
    const adClass = !!(player && (player.classList.contains("ad-showing") || player.classList.contains("ad-interrupting")));
    const adUi = !!(player && player.querySelector(
      ".ytp-ad-player-overlay, .ytp-ad-player-overlay-layout, .ytp-ad-text, .ytp-ad-preview-container, .ytp-skip-ad-button, .ytp-ad-skip-button, .ytp-ad-skip-button-modern"
    ));
    const adShowing = adClass && adUi;

    const skip = document.querySelector(
      ".ytp-skip-ad-button, .ytp-ad-skip-button, .ytp-ad-skip-button-modern, .ytp-ad-overlay-close-button"
    );
    if (skip) {
      try { skip.click(); } catch (_) {}
      skippedAdAt = Date.now();
    }

    if (adShowing && video) {
      if (wasMutedBeforeAd === null) wasMutedBeforeAd = video.muted;
      video.muted = true;
      if (Number.isFinite(video.duration) && video.duration > 0.2 && video.duration < 180) {
        if (video.currentTime < video.duration - 0.1) {
          try { video.currentTime = video.duration - 0.05; } catch (_) {}
        }
      }
      try { video.playbackRate = 16; } catch (_) {}
      skippedAdAt = Date.now();
    } else if (wasMutedBeforeAd !== null && video) {
      video.muted = wasMutedBeforeAd;
      if (video.playbackRate > 4) video.playbackRate = 1;
      wasMutedBeforeAd = null;
      if (video.paused && !video.ended && Date.now() - skippedAdAt < 3000) {
        try { video.play(); } catch (_) {}
      }
    }

    // Dismiss anti-adblock modal & resume if paused
    const modal = document.querySelector("ytd-enforcement-message-view-model");
    if (modal) {
      const dialog = modal.closest("tp-yt-paper-dialog");
      if (dialog) dialog.remove();
      else modal.remove();
      if (video && video.paused && !video.ended) {
        try { video.play(); } catch (_) {}
      }
    }
  };

  setInterval(fallbackGuard, 300);
})();
