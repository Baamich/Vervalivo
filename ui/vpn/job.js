// Задание браузера — в адресе после «#»: какой прокси поставить (`null` — никакого). Ответ — заголовок.
(async () => {
  const { proxy } = JSON.parse(decodeURIComponent(location.hash.slice(1)));
  if (proxy) {
    await chrome.proxy.settings.set({
      scope: "regular",
      value: {
        mode: "fixed_servers",
        // этот компьютер и домашняя сеть — мимо прокси: роутер и принтер открываются
        rules: { singleProxy: proxy, bypassList: ["<local>", "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16"] },
      },
    });
  } else await chrome.proxy.settings.clear({ scope: "regular" });
  document.title = "vpn:" + (await check());
})().catch((e) => { document.title = "vpn:error." + e.message; });
