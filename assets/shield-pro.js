(() => {
  if (window.__fibShieldPro) return;
  window.__fibShieldPro = true;

  const host = location.hostname.toLowerCase();
  const isYt = /(^|\.)youtube\.com$/i.test(host);

  // 1. Universal + YouTube cosmetic ad collapse CSS
  const css = [
    'ins.adsbygoogle, [id^="google_ads_iframe"], [id^="div-gpt-ad"], .adsbygoogle, iframe[src*="doubleclick.net"], iframe[src*="googlesyndication.com"] { display: none !important; height: 0 !important; min-height: 0 !important; }',
    '.OUTBRAIN, [data-widget-id^="OUTBRAIN"], #taboola-below-article-thumbnails, [id^="taboola-"], .trc_related_container { display: none !important; }',
    '[data-testid="placementTracking"], shreddit-ad-post, shreddit-comments-page-ad, shreddit-feed-ad-post { display: none !important; }',
  ];
  if (isYt) {
    css.push(
      'ytd-ad-slot-renderer, ytd-in-feed-ad-layout-renderer, ytd-banner-promo-renderer, ytd-promoted-sparkles-web-renderer, ytd-promoted-video-renderer, ytd-display-ad-renderer, ytd-companion-slot-renderer, ytd-action-companion-ad-renderer, ytd-statement-banner-renderer, #masthead-ad, #player-ads, .ytp-ad-overlay-container, .ytp-ad-text-overlay, .ytp-ad-message-container, .ytp-featured-product, ytd-merch-shelf-renderer, ytd-engagement-panel-section-list-renderer[target-id="engagement-panel-ads"] { display: none !important; }',
      'ytd-enforcement-message-view-model, tp-yt-paper-dialog:has(ytd-enforcement-message-view-model), tp-yt-iron-overlay-backdrop { display: none !important; }'
    );
  }
  const injectStyle = () => {
    if (document.getElementById('fib-shield-css')) return;
    const st = document.createElement('style');
    st.id = 'fib-shield-css';
    st.textContent = css.join('\n');
    (document.head || document.documentElement).appendChild(st);
  };
  injectStyle();

  // 2. Anti-tracking beacon blocker
  try {
    const origBeacon = navigator.sendBeacon && navigator.sendBeacon.bind(navigator);
    if (origBeacon) {
      const bad = /(\/pagead\/|\/api\/stats\/ads|\/ptracking|\/collect\b|doubleclick\.net|googlesyndication\.com|google-analytics\.com|clarity\.ms|hotjar\.|segment\.(io|com)|mixpanel\.com|facebook\.com\/tr|taboola\.com|outbrain\.com|sentry\.io)/i;
      navigator.sendBeacon = (url, data) => {
        if (typeof url === 'string' && bad.test(url)) return true;
        return origBeacon(url, data);
      };
    }
  } catch (_) {}

  // 3. YouTube in-stream ad neutralizer & anti-adblock bypass (skip if youtube-shield.js is already active)
  if (isYt && !window.__fibYtShield) {
    let wasMutedBeforeAd = null;
    let skippedAdAt = 0;
    const killYtAds = () => {
      injectStyle();
      const player = document.getElementById('movie_player');
      const video = player ? player.querySelector('video.html5-main-video') : null;
      const adClass = !!(player && (player.classList.contains('ad-showing') || player.classList.contains('ad-interrupting')));
      const adUi = !!(player && player.querySelector('.ytp-ad-player-overlay, .ytp-ad-player-overlay-layout, .ytp-ad-text, .ytp-ad-preview-container, .ytp-skip-ad-button, .ytp-ad-skip-button, .ytp-ad-skip-button-modern'));
      const adShowing = adClass && adUi;

      // Auto-click any skip button immediately
      const skip = document.querySelector('.ytp-skip-ad-button, .ytp-ad-skip-button, .ytp-ad-skip-button-modern, .ytp-ad-overlay-close-button');
      if (skip) {
        try { skip.click(); } catch (_) {}
        skippedAdAt = Date.now();
      }

      if (adShowing && video) {
        if (wasMutedBeforeAd === null) wasMutedBeforeAd = video.muted;
        video.muted = true;
        // Only fast-forward short ad clips (< 180s) so we never seek the main video during a src swap.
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
        // Resume main video if skipping the ad left the player paused
        if (video.paused && !video.ended && Date.now() - skippedAdAt < 3000) {
          try { video.play(); } catch (_) {}
        }
      }

      // Dismiss anti-adblock modal & resume video if paused by it
      const modal = document.querySelector('ytd-enforcement-message-view-model');
      if (modal) {
        const dialog = modal.closest('tp-yt-paper-dialog');
        if (dialog) dialog.remove();
        else modal.remove();
        if (video && video.paused && !video.ended) {
          try { video.play(); } catch (_) {}
        }
      }
    };

    setInterval(killYtAds, 300);
  }

  // 4. Anti-popunder & click-hijack guard (blocks streaming-site ad redirects & invisible overlays)
  try {
    const safeAuth = /(^|\.)(google|youtube|github|microsoft|live|apple|facebook|twitter|x|paypal|stripe)\.com$/i;
    const baseDomain = (h) => {
      const p = (h || '').toLowerCase().split('.');
      return p.length >= 2 ? p.slice(-2).join('.') : h;
    };
    const origOpen = window.open.bind(window);
    window.open = function(url, target, features) {
      try {
        if (url && typeof url === 'string' && /^https?:/i.test(url)) {
          const u = new URL(url, location.href);
          if (baseDomain(u.hostname) !== baseDomain(location.hostname) && !safeAuth.test(u.hostname)) {
            return { closed: true, close() {}, focus() {}, blur() {}, location: { href: '' } };
          }
        }
      } catch (_) {}
      return origOpen(url, target, features);
    };

    // Strip invisible full-page click-hijack overlays (common on streaming sites)
    const killOverlays = () => {
      const vw = window.innerWidth, vh = window.innerHeight;
      if (vw < 200 || vh < 200) return;
      document.querySelectorAll('a[target="_blank"], div[style*="z-index"], iframe[style*="z-index"]').forEach(el => {
        try {
          const cs = getComputedStyle(el);
          if (cs.position !== 'fixed' && cs.position !== 'absolute') return;
          const z = parseInt(cs.zIndex, 10);
          if (!Number.isFinite(z) || z < 1000) return;
          const r = el.getBoundingClientRect();
          const huge = r.width >= vw * 0.65 && r.height >= vh * 0.55;
          const transparent = parseFloat(cs.opacity) <= 0.05 || cs.backgroundColor === 'rgba(0, 0, 0, 0)';
          if (huge && transparent && !el.querySelector('video, input, form')) {
            el.remove();
          }
        } catch (_) {}
      });
    };
    setTimeout(killOverlays, 800);
    setInterval(killOverlays, 2500);
  } catch (_) {}
  // fib-popunder-guard
})();