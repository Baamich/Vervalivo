// Мини-окно для видео: кнопка на любом видео страницы и связь громкости с ползунком (`src/pip.rs`).
// Заодно следит за меткой времени в адресе YouTube. Ставится на каждый документ и в каждую рамку. Окно показывает сам движок — тот же элемент <video>,
// поэтому звук, время и качество те же, что на странице. Пока на странице нет видео, работы почти нет.
(() => {
  if (!/^(https?|file):$/.test(location.protocol)) return;
  const BUTTON = BUTTON_ON;
  const wv = window.chrome && window.chrome.webview;
  const open = HTMLVideoElement.prototype.requestPictureInPicture;
  if (!wv || !open) return;
  const send = (m) => { try { wv.postMessage({ vzPip: m }); } catch {} };

  // ---------- громкость ----------
  // у YouTube громкость ведёт плеер: прямую запись в видео он сбросил бы на следующем ролике
  const player = (v) => {
    const p = v.closest && v.closest(".html5-video-player");
    return p && typeof p.setVolume === "function" && typeof p.getVolume === "function" ? p : null;
  };
  const level = (v) => {
    if (v.muted) return 0;
    const p = player(v);
    return p ? p.getVolume() / 100 : v.volume;
  };
  const setLevel = (v, x) => {
    x = Math.min(1, Math.max(0, x));
    const p = player(v);
    if (p) {
      p.setVolume(Math.round(x * 100));
      if (x > 0) p.unMute(); else p.mute();
    } else {
      v.volume = x;
    }
    v.muted = x === 0;
  };
  let active = null;
  // открыли своей кнопкой (один раз): мини-окно встанет под мышью, а не в углу экрана
  let pressed = false;
  const tell = () => {
    if (!active) return;
    send({ open: true, volume: level(active), button: pressed });
    pressed = false;
  };
  // звук сменили на странице, кнопкой мини-окна или ползунком — ползунок показывает, как есть
  // события мини-окна из теневого дерева наружу не выходят: слушаем ещё и само видео
  const gone = (e) => left(e.currentTarget);
  const entered = (v) => {
    if (active !== v) {
      active = v;
      v.addEventListener("volumechange", tell);
      v.addEventListener("leavepictureinpicture", gone);
    }
    tell();
  };
  const left = (v) => {
    if (active !== v) return;
    active = null;
    v.removeEventListener("volumechange", tell);
    v.removeEventListener("leavepictureinpicture", gone);
    // крестик ставит видео на паузу, «вернуться во вкладку» — нет: по этому их и отличаем
    setTimeout(() => { if (!active) send({ open: false, back: !v.paused && !v.ended }); }, 60);
  };
  addEventListener("enterpictureinpicture", (e) => entered(e.composedPath()[0]), true);
  addEventListener("leavepictureinpicture", (e) => left(e.composedPath()[0]), true);
  wv.addEventListener("message", (e) => {
    const x = e.data && e.data.vzPipVolume;
    if (typeof x === "number" && active) setLevel(active, x);
  });
  // ---------- YouTube: продолжать с того места, где остановились ----------
  // «Продолжить» открывает ролик по адресу с `t=22s`, и метка остаётся в адресе вкладки: после перезапуска
  // браузера ролик снова начинался с 22-й секунды, а новое место YouTube этим затирал. Ушли от метки дальше
  // 15 с — убираем её, и место подставляет сам YouTube. Без входа в аккаунт он его не помнит: метка полезнее
  if (window === top && /^(www|m)\.youtube\.com$/.test(location.hostname)) {
    addEventListener("timeupdate", (e) => {
      if (location.pathname !== "/watch" || !/[?&]t=/.test(location.search)) return;
      const v = e.target, url = new URL(location.href);
      const t = /^(?:(\d+)h)?(?:(\d+)m)?(?:(\d+)s?)?$/.exec(url.searchParams.get("t"));
      // не реклама и не ролик-подсказка: у них своё время
      if (!t || !v.closest("#movie_player") || v.closest(".ad-showing")) return;
      const from = (t[1] || 0) * 3600 + (t[2] || 0) * 60 + (t[3] || 0) * 1;
      if (Math.abs(v.currentTime - from) < 15 || !window.ytcfg?.get?.("LOGGED_IN")) return;
      url.searchParams.delete("t");
      history.replaceState(history.state, "", url);
    }, true);
  }
  if (!BUTTON) return;

  // ---------- кнопка на видео ----------
  let host = null, over = null, hide = 0, last = 0;
  const css = (el, rules) => { for (const [k, v] of Object.entries(rules)) el.style.setProperty(k, v, "important"); };
  const make = () => {
    // закрытое теневое дерево и стили через CSSOM: чужие стили и строгий CSP кнопке не мешают
    host = document.createElement("div");
    const popover = "popover" in host;
    if (popover) host.setAttribute("popover", "manual");
    css(host, { all: "initial", position: "fixed", margin: "0", padding: "0", border: "0", background: "none",
      inset: "auto", width: "36px", height: "36px", overflow: "visible", "z-index": "2147483647", display: "none" });
    const root = host.attachShadow({ mode: "closed" });
    const b = document.createElement("button");
    b.title = "TIP_TEXT";
    b.setAttribute("aria-label", b.title);
    css(b, { all: "initial", display: "grid", "place-items": "center", width: "36px", height: "36px", "border-radius": "10px",
      background: "rgba(16,18,24,.55)", color: "#fff", cursor: "pointer", opacity: ".55", transition: "opacity .12s" });
    // полупрозрачная, пока на неё не навели: видео под ней видно
    b.addEventListener("pointerenter", () => css(b, { opacity: "1" }));
    b.addEventListener("pointerleave", () => css(b, { opacity: ".55" }));
    const NS = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(NS, "svg");
    svg.setAttribute("viewBox", "0 0 24 24");
    css(svg, { width: "20px", height: "20px", fill: "none", stroke: "currentColor", "stroke-width": "2", "pointer-events": "none" });
    for (const d of ["M21 11V6a1 1 0 0 0-1-1H4a1 1 0 0 0-1 1v12a1 1 0 0 0 1 1h6", "M13 14h8v5h-8z"]) {
      const p = document.createElementNS(NS, "path");
      p.setAttribute("d", d);
      svg.append(p);
    }
    b.append(svg);
    root.append(b);
    host.vzShow = (x, y) => {
      if (!host.isConnected) document.documentElement.append(host);
      css(host, { left: x + "px", top: y + "px", display: "block" });
      // верхний слой страницы: поверх плеера с любым z-index и поверх полного экрана
      if (popover && !host.matches(":popover-open")) try { host.showPopover(); } catch {}
    };
    host.vzHide = () => {
      if (popover) try { host.hidePopover(); } catch {}
      css(host, { display: "none" });
    };
  };
  // сверху посередине видимой части видео: по углам и снизу у плееров свои кнопки и надписи. Пока кнопка
  // видна, идёт за видео каждый кадр: полный экран, прокрутка, раздвинутый чат его двигают
  let place = "";
  const follow = () => {
    if (!over) return;
    const r = over.getBoundingClientRect();
    const from = Math.max(r.left, 0), to = Math.min(r.right, innerWidth), top = Math.max(r.top, 0);
    if (!over.isConnected || to - from < 100 || Math.min(r.bottom, innerHeight) - top < 60) { conceal(); return; }
    const x = Math.round((from + to) / 2 - 18), y = Math.round(top + 12);
    if (place !== x + "," + y) { place = x + "," + y; host.vzShow(x, y); }
    requestAnimationFrame(follow);
  };
  const conceal = () => { clearTimeout(hide); if (over) { over = null; place = ""; host.vzHide(); } };
  const fits = (v, x, y) => {
    const r = v.getBoundingClientRect();
    return r.width >= 180 && r.height >= 100 && x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
      && (v.readyState > 0 || v.srcObject) && v.videoWidth > 0 ? r : null;
  };
  // плеер почти всегда накрыт своими слоями, поэтому ищем по месту, а не по элементу под мышью;
  // видео внутри компонентов (Reddit) — в теневых деревьях по пути события
  const find = (e) => {
    const lists = [document.getElementsByTagName("video")];
    for (const n of e.composedPath()) if (n instanceof ShadowRoot && n !== host) lists.push(n.querySelectorAll("video"));
    let best = null;
    for (const list of lists) for (const v of list) {
      const r = fits(v, e.clientX, e.clientY);
      if (r && (!best || r.width * r.height < best.r.width * best.r.height)) best = { v, r };
    }
    return best;
  };
  addEventListener("pointermove", (e) => {
    if (e.timeStamp - last < 120 || e.pointerType === "touch") return;
    last = e.timeStamp;
    if (host && e.composedPath().includes(host)) { clearTimeout(hide); hide = setTimeout(conceal, 2500); return; }
    const hit = find(e);
    if (!hit || document.pictureInPictureElement === hit.v) { conceal(); return; }
    if (!host) make();
    if (over !== hit.v) {
      const idle = !over;
      over = hit.v;
      if (idle) follow();
    }
    clearTimeout(hide);
    hide = setTimeout(conceal, 2500);
  }, { capture: true, passive: true });
  document.documentElement?.addEventListener("pointerleave", conceal);
  // щелчок по кнопке не доходит до сайта: иначе плеер ещё и поставил бы паузу
  for (const kind of ["pointerdown", "mousedown", "pointerup", "mouseup", "click", "dblclick"]) {
    addEventListener(kind, (e) => {
      if (!host || !e.composedPath().includes(host)) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      if (kind !== "click" || !e.isTrusted || !over) return;
      const v = over;
      conceal();
      // сайт мог запретить мини-окно ради своего плеера: решает человек
      v.disablePictureInPicture = false;
      pressed = true;
      open.call(v).then(() => entered(v), () => { pressed = false; });
    }, true);
  }
})();
