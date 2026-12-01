# Vervalivo для Efirra

Как Efirra находит Vervalivo и что может у него попросить. Всё только на этом компьютере и под этим пользователем Windows: ни сети, ни сервера.

## Установлен ли Vervalivo
`HKCU\Software\Vervalivo` (пишет основной профиль Vervalivo при каждом запуске):

| Значение | Что это |
|---|---|
| `Exe` | путь к `vervalivo.exe` |
| `Data` | папка данных Vervalivo (`%LOCALAPPDATA%\Vervalivo`) |
| `Profile` | папка данных WebView2 — входы на сайты, куки, расширения |
| `Extensions` | распакованные расширения (uBO Lite, 7TV, BTTV…) |
| `WindowClass` | класс окна Vervalivo для `FindWindowW` |
| `Version` | версия Vervalivo |
| `BrowserArguments` | дополнительные аргументы браузера WebView2 (пусто — нет); с ними Efirra открывает папку `Profile` |

Нет ключа или нет файла `Exe` — Vervalivo не установлен, Efirra работает как раньше.

## Команды
Окно: `FindWindowW(WindowClass, NULL)`. Если окна нет, Vervalivo не запущен: запустить `Exe` (с адресом аргументом — он откроется вкладкой) и подождать окно.

Команда — `WM_COPYDATA`: `dwData = 0x565A4F32`, `lpData` — JSON в UTF-16 (до 64 КБ), отправлять `SendMessageTimeoutW` (`SMTO_ABORTIFHUNG`, 3 с). Ответ `1` — принято, `0` — нет. Перед командой, которая открывает окно, — `AllowSetForegroundWindow(ASFW_ANY)`, иначе Windows не даст Vervalivo выйти вперёд.

### Открыть страницу во вкладке Vervalivo
```json
{"cmd": "open", "url": "https://dashboard.twitch.tv/…", "background": false, "neverSleep": false}
```
- только `http://` и `https://`;
- такая вкладка не засыпает и не выгружается никогда (помнится и после перезапуска);
- `neverSleep: true` — ещё и сайт в «Не усыплять» (Настройки → Вкладки и память);
- `background: true` — открыть, не переключаясь и не выводя окно вперёд.

### Список вкладок
```json
{"cmd": "tabs"}
```
К ответу `1` готов файл `Data\efirra-tabs.json`:
```json
[{"id": 12, "url": "https://www.twitch.tv/…", "title": "…", "space": 1, "active": true, "audio": false}]
```
Свои страницы Vervalivo и приватные окна в список не попадают.

## Источник «Вкладка Vervalivo» (сторона Efirra, шаг 8.3)
Вырезать картинку и звук одной вкладки из чужого процесса нельзя: звук всех вкладок Chromium играет один общий процесс. Поэтому источник берёт **адрес** вкладки из списка и показывает страницу у себя — со своими картинкой и звуком, в фоне, как бы ни переключали вкладки в Vervalivo. Входы и расширения те же, если источник работает с профилем Vervalivo (ниже).

## Профиль Vervalivo в источниках и панелях Efirra (шаг 8.3, сделано 2026-11-30)
Страницы Efirra в папке Vervalivo не живут. Проверено: второй процесс попадает в папку запущенного Vervalivo только с его параметрами окружения, и тогда процесс браузера и звук общие с его вкладками — у страницы не было бы своего звука и флагов Efirra. Вдобавок Vervalivo забирал чужие страницы своего процесса вкладками (исправлено: забирает только окна расширений, `extension_window`).

Как сделано у Efirra:
1. Свои папки (`…\browser-vervalivo` для источников, `…\docks-vervalivo` для панелей). Перед страницей Efirra на долю секунды открывает папку `Profile` **ровно с параметрами Vervalivo** невидимой страницей, читает все куки (`GetCookies("")`) и копирует их к себе (`CopyCookie` → `AddOrUpdateCookie`). Только добавляет: выход из аккаунта не переносится.
2. Расширения: каждую папку из `Extensions` Efirra ставит к себе (`AddBrowserExtension`); номер распакованного расширения зависит от пути и совпадает с номером у Vervalivo; включены те же, лишние убираются. В профиль Vervalivo Efirra не пишет ничего.
3. **Параметры окружения Vervalivo не менять без правки Efirra** (`efirra_core::vervalivo::environment_options`): включены расширения (`AreBrowserExtensionsEnabled = true`), своя схема `vervalivo` (`TreatAsSecure`, с authority), аргументы — из `BrowserArguments` (по настройкам «Плавность страниц» и «Как представляться»: `--enable-features=ThrottleMainFrameTo60Hz` и `--user-agent="…Chrome/<версия движка>.0.0.0…"`, в кавычках; Efirra берёт строку целиком), без языка. С другими параметрами перенос в Efirra не сработает (страницы останутся без входов, причина — в её журнале), а если Efirra держит папку в момент запуска нового Vervalivo — не запустится уже он (`0x8007139F`).
