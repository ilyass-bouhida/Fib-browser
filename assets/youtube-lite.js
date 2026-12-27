(() => {
  if (!/(^|\.)youtube\.com$/i.test(location.hostname)) return;
  if (window.__fibYtLite) return;
  window.__fibYtLite = true;

  const style = document.createElement('style');
  style.id = 'fib-yt-lite';
  style.textContent = [
    '#cinematics, #cinematics-container, ytd-cinematics-container-renderer { display: none !important; }',
    '#video-preview, ytd-video-preview, ytd-moving-thumbnail-renderer { display: none !important; }',
    'ytd-live-chat-frame { max-height: 400px !important; }'
  ].join('\n');
  (document.head || document.documentElement).appendChild(style);

  const sweep = () => {
    const cin = document.getElementById('cinematics');
    if (cin) {
      cin.querySelectorAll('canvas').forEach(c => { c.width = 1; c.height = 1; c.remove(); });
    }
    document.querySelectorAll('ytd-video-preview video, #video-preview video, ytd-moving-thumbnail-renderer video').forEach(v => {
      if (!v.paused) {
        try { v.pause(); v.removeAttribute('src'); v.load(); } catch (_) {}
      }
    });
    document.querySelectorAll('img:not([loading])').forEach(img => {
      img.loading = 'lazy';
      img.decoding = 'async';
    });
  };

  sweep();
  setInterval(sweep, 3000);
})();
