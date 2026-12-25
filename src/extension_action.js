// Nea: a click on the button of an extension with no pop-up. Nea opens this
// page out of sight with the address of the tab on screen; the service worker
// gives the click to the extension (extension_shim.js), and the page closes.
const url = new URLSearchParams(location.search).get('url') ?? '';
chrome.runtime.sendMessage({ neaAction: url }, () => {
  void chrome.runtime.lastError;
  window.close();
});
