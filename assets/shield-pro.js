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

  // 3. YouTube in-stream ad neutralizer & anti-adblock bypass
  if (isYt) {
    let wasMutedBeforeAd = null;
    const killYtAds = () => {
      injectStyle();
      const player = document.getElementById('movie_player');
      const video = player ? player.querySelector('video.html5-main-video') : document.querySelector('video');
      const adShowing = player && (player.classList.contains('ad-showing') || player.classList.contains('ad-interrupting'));

      // Auto-click any skip button immediately
      const skip = document.querySelector('.ytp-skip-ad-button, .ytp-ad-skip-button, .ytp-ad-skip-button-modern, .ytp-ad-overlay-close-button');
      if (skip) {
        try { skip.click(); } catch (_) {}
      }

      if (adShowing && video) {
        if (wasMutedBeforeAd === null) wasMutedBeforeAd = video.muted;
        video.muted = true;
        if (Number.isFinite(video.duration) && video.duration > 0.2) {
          try { video.currentTime = video.duration - 0.05; } catch (_) {}
        }
        try { video.playbackRate = 16; } catch (_) {}
      } else if (wasMutedBeforeAd !== null && video) {
        video.muted = wasMutedBeforeAd;
        if (video.playbackRate > 4) video.playbackRate = 1;
        wasMutedBeforeAd = null;
      }

      // Dismiss anti-adblock modal & resume video if paused by it
      const modal = document.querySelector('ytd-enforcement-message-view-model');
      if (modal) {
        const dialog = modal.closest('tp-yt-paper-dialog');
        if (dialog) dialog.remove();
        else modal.remove();
        if (video && video.paused) {
          try { video.play(); } catch (_) {}
        }
      }
    };

    const obs = new MutationObserver(killYtAds);
    const startObs = () => {
      if (document.body) obs.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ['class'] });
    };
    if (document.body) startObs();
    else document.addEventListener('DOMContentLoaded', startObs, { once: true });
    setInterval(killYtAds, 250);
  }
})();
