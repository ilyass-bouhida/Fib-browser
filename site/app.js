(() => {
  const buttons = document.querySelectorAll('[data-popover-target]');
  const popovers = document.querySelectorAll('.preview-popover');

  const closeAll = () => {
    popovers.forEach((p) => p.classList.remove('open'));
    buttons.forEach((b) => b.setAttribute('aria-expanded', 'false'));
  };

  buttons.forEach((btn) => {
    btn.addEventListener('click', (e) => {
      e.stopPropagation();
      const id = btn.getAttribute('data-popover-target');
      const target = document.getElementById(id);
      if (!target) return;
      const wasOpen = target.classList.contains('open');
      closeAll();
      if (!wasOpen) {
        target.classList.add('open');
        btn.setAttribute('aria-expanded', 'true');
      }
    });
  });

  document.addEventListener('click', (e) => {
    if (!e.target.closest('.preview-popover') && !e.target.closest('[data-popover-target]')) {
      closeAll();
    }
  });

  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') closeAll();
  });

  const volSlider = document.getElementById('preview-vol-slider');
  const volReadout = document.getElementById('preview-vol-readout');
  const telemetryVol = document.getElementById('telemetry-vol');
  if (volSlider && volReadout && telemetryVol) {
    volSlider.addEventListener('input', () => {
      const v = volSlider.value;
      volReadout.textContent = v === '0' ? 'Muted (0%)' : `${v}%`;
      telemetryVol.textContent = `${v}%`;
    });
  }

  document.querySelectorAll('[data-copy]').forEach((btn) => {
    btn.addEventListener('click', async () => {
      const text = btn.getAttribute('data-copy');
      try {
        await navigator.clipboard.writeText(text);
        const orig = btn.textContent;
        btn.textContent = 'Copied';
        setTimeout(() => { btn.textContent = orig; }, 1600);
      } catch (_) {}
    });
  });
})();
