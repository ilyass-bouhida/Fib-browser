// Nea shows the notifications a page sends as Windows toasts. A service
// worker's notification is not handed to Nea: the engine showed it in its
// own popup. So a page here has no push, and a notification it asks its
// service worker for is sent as a page notification.
(() => {
  if (typeof ServiceWorkerRegistration === 'undefined' || typeof Notification === 'undefined') return;
  const proto = ServiceWorkerRegistration.prototype;
  const push = Object.getOwnPropertyDescriptor(proto, 'pushManager');
  // A subscription made before ends, or the site keeps sending pushes.
  if (push && push.get && Notification.permission === 'granted' && navigator.serviceWorker) {
    navigator.serviceWorker.getRegistrations().then((list) => {
      for (const registration of list) {
        push.get.call(registration).getSubscription()
          .then((subscription) => subscription && subscription.unsubscribe())
          .catch(() => {});
      }
    }).catch(() => {});
  }
  delete proto.pushManager;
  delete window.PushManager;
  proto.showNotification = function (title, options) {
    try {
      // Actions are for service-worker notifications only.
      const { actions, ...rest } = options || {};
      new Notification(title, rest);
    } catch (_) {}
    return Promise.resolve();
  };
  // A site such as Telegram reads `'showNotification' in
  // ServiceWorkerRegistration.prototype` and then sends its notification to
  // the service worker as a message: that one goes to the engine's popup.
  // The test says "no", so the site sends a page notification. The real
  // prototype stays on the registrations, and `instanceof` still works.
  const Real = ServiceWorkerRegistration;
  const hidden = new Proxy(proto, {
    has: (target, key) => key !== 'showNotification' && key in target,
  });
  function Registration() {
    throw new TypeError('Illegal constructor');
  }
  Registration.prototype = hidden;
  Object.defineProperty(Registration, Symbol.hasInstance, { value: (value) => value instanceof Real });
  Object.defineProperty(Registration, 'name', { value: 'ServiceWorkerRegistration' });
  Object.defineProperty(window, 'ServiceWorkerRegistration', {
    value: Registration,
    writable: true,
    configurable: true,
    enumerable: false,
  });
})();
