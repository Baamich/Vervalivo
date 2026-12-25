importScripts("common.js");
// Просыпается, только когда прокси поменялся. Браузеру говорит адресом страницы-записки: её
// появление видно по протоколу отладки (`watch_targets`), своего канала у расширения к нему нет.
let turn = Promise.resolve();
let n = 0;
function tell() {
  turn = turn.then(async () => {
    const state = await check();
    await chrome.offscreen.closeDocument().catch(() => {});
    await chrome.offscreen.createDocument({
      url: "note.html#" + state + "." + ++n,
      reasons: ["DOM_PARSER"],
      justification: "tells the browser that the proxy has changed",
    });
    await chrome.offscreen.closeDocument();
  }).catch(() => {});
}
chrome.proxy.settings.onChange.addListener(tell);
chrome.runtime.onInstalled.addListener(tell);
