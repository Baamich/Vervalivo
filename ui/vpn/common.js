// Подключён ли VPN: прокси задан (своим прокси или расширением), а не «как в Windows» и не «напрямую».
// Пока подключён, WebRTC ходит только через него: иначе сайт узнаёт настоящий адрес.
async function check() {
  const p = await chrome.proxy.settings.get({});
  const mode = p.value.mode;
  const rtc = chrome.privacy.network.webRTCIPHandlingPolicy;
  if (mode === "fixed_servers" || mode === "pac_script") await rtc.set({ value: "disable_non_proxied_udp" });
  else await rtc.clear({});
  return mode + "." + (p.levelOfControl === "controlled_by_this_extension" ? "own" : "other");
}
