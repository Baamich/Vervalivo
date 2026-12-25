//! Настройки (`settings.json` рядом с профилем). Неизвестное и битое — значения по умолчанию.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// Поисковики на выбор: ключ, имя, начало адреса поиска (запрос дописывается в конец).
pub const ENGINES: [(&str, &str, &str); 4] = [
    ("google", "Google", "https://www.google.com/search?q="),
    ("yandex", "Яндекс", "https://yandex.ru/search/?text="),
    ("duckduckgo", "DuckDuckGo", "https://duckduckgo.com/?q="),
    ("bing", "Bing", "https://www.bing.com/search?q="),
];

/// Имя пояса IANA (`Europe/Berlin`, `Etc/GMT+3`) или пусто: в страницу идёт как есть.
fn timezone_ok(t: &str) -> bool {
    t.len() < 64
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+'))
}

/// Свой адрес поиска: http(s) и `%s` на месте запроса.
pub fn custom_ok(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://")) && url.contains("%s")
}

/// Запомненный ответ на звук вкладки для другой программы (Efirra): сайт, программа, ответ.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioRule {
    /// `https://www.twitch.tv` (`permissions::origin`).
    pub origin: String,
    /// Файл программы строчными (`efirra.exe`) и её имя для людей.
    pub exe: String,
    pub name: String,
    /// `true` — «Разрешать всегда», `false` — «Отмена» (на `tabAudio` ответ 2).
    pub allow: bool,
}

impl AudioRule {
    fn from_value(v: &Value) -> Option<Self> {
        let origin = v["origin"].as_str()?;
        let (scheme, host) = origin.split_once("://")?;
        let exe = v["app"].as_str()?;
        let name = v["name"].as_str().unwrap_or(exe);
        let ok = matches!(scheme, "http" | "https")
            && !host.is_empty()
            && host.len() < 256
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '[' | ']' | ':'))
            && exe.len() <= 64
            && exe.ends_with(".exe")
            && exe.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_')
            })
            && name.chars().count() <= 64
            && !name.chars().any(char::is_control);
        ok.then(|| Self {
            origin: origin.to_string(),
            exe: exe.to_string(),
            name: name.to_string(),
            allow: v["allow"].as_bool() == Some(true),
        })
    }

    fn to_value(&self) -> Value {
        json!({ "origin": self.origin, "app": self.exe, "name": self.name, "allow": self.allow })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Ключ из `ENGINES`. Пусто — ещё не выбирали (покажем выбор), ищем в Google.
    pub search: String,
    /// "auto" — как в Windows, иначе "ru" или "en".
    pub lang: String,
    /// Через сколько минут невидимая вкладка засыпает.
    pub sleep_minutes: u32,
    /// Через сколько минут невидимая вкладка выгружается совсем; 0 — никогда.
    pub discard_minutes: u32,
    /// Что открыть при запуске: "restore" — вкладки прошлого раза, "newtab", "page" — `start_page`.
    pub startup: String,
    /// Адрес для `startup == "page"`, как его ввели.
    pub start_page: String,
    /// Масштаб страниц по умолчанию, проценты.
    pub zoom: u32,
    /// Куда качать; пусто — «Загрузки» Windows.
    pub download_dir: String,
    /// Свой поисковик (`search == "custom"`): адрес с `%s` вместо запроса.
    pub custom_search: String,
    /// Часовой пояс для своих страниц (часы, история): пусто — как в Windows, иначе имя IANA.
    pub timezone: String,
    /// Сайты, которые не засыпают никогда (без `www.`).
    pub never_sleep: Vec<String>,
    /// «Запретить навсегда» на весь сайт со всеми поддоменами: «вид сайт»,
    /// например «notifications iyuslot.com» (`permissions::site_of`).
    pub blocked: Vec<String>,
    /// Звук вкладки для других программ: кому разрешили всегда и кому отказали.
    pub tab_audio: Vec<AudioRule>,
    /// Часы новой вкладки по порядку: пусто — свой пояс (`timezone`), иначе имя IANA. До трёх.
    pub clocks: Vec<String>,
    /// Расширения на панели всегда (id WebView2) и недавно открытые, свежие первыми.
    pub ext_pinned: Vec<String>,
    pub ext_recent: Vec<String>,
    /// Тема: "dark", "light" или "auto" (как в Windows). Ей же следуют сайты (`prefers-color-scheme`).
    pub theme: String,
    /// Какая светлая и какая тёмная тема (id из `themes`).
    pub theme_light: String,
    pub theme_dark: String,
    /// Работа страниц не чаще 60 кадров в секунду (`ThrottleMainFrameTo60Hz`): на экране 120 Гц
    /// анимированная страница стоит на треть меньше процессора, прокрутка и видео не меняются.
    /// Меняет параметры WebView2 — действует после перезапуска.
    pub fps60: bool,
    /// Кнопка «в мини-окно» на видео страниц (`pip.rs`).
    pub video_button: bool,
    /// Представляться Chrome и в расширениях (`--user-agent`): вкладки WebView2 и так видят Chrome,
    /// а расширения — Edge, и сайты расширений строят страницы «для Edge». Действует после перезапуска.
    pub site_chrome: bool,
    /// Microsoft SmartScreen: адреса страниц и загрузок проверяет Microsoft (встроено в WebView2).
    pub smart_screen: bool,
    /// Раз за запуск спрашивать GitHub о новой версии Vervalivo (кнопка «Проверить» — всегда).
    pub auto_update: bool,
    /// Раз за запуск спрашивать магазин Chrome о новых версиях расширений.
    pub ext_updates: bool,
    /// Громкость Vervalivo в микшере Windows (0…1) на каждом устройстве вывода (номер устройства
    /// Windows → громкость), как её поставил человек: у динамиков своя, у наушников своя. Новым
    /// сессиям звука возвращаем её (Windows помнит громкость за общий exe WebView2 и сбрасывала).
    pub mixer_volumes: std::collections::BTreeMap<String, f32>,
    /// Кнопка VPN: через что и включён ли.
    pub vpn: crate::vpn::Config,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            search: String::new(),
            lang: "auto".into(),
            sleep_minutes: 5,
            discard_minutes: 30,
            startup: "restore".into(),
            start_page: String::new(),
            zoom: 100,
            download_dir: String::new(),
            custom_search: String::new(),
            timezone: String::new(),
            never_sleep: Vec::new(),
            blocked: Vec::new(),
            tab_audio: Vec::new(),
            clocks: vec![String::new()],
            ext_pinned: Vec::new(),
            ext_recent: Vec::new(),
            theme: "dark".into(),
            theme_light: crate::themes::LIGHT_DEFAULT.into(),
            theme_dark: crate::themes::DARK_DEFAULT.into(),
            fps60: true,
            video_button: true,
            site_chrome: true,
            smart_screen: true,
            auto_update: true,
            ext_updates: true,
            mixer_volumes: std::collections::BTreeMap::new(),
            vpn: crate::vpn::Config::default(),
        }
    }
}

pub fn path(dir: &Path) -> PathBuf {
    dir.join("settings.json")
}

impl Settings {
    pub fn engine(&self) -> &str {
        if self.search == "custom" && custom_ok(&self.custom_search) {
            return &self.custom_search;
        }
        ENGINES
            .iter()
            .find(|e| e.0 == self.search)
            .unwrap_or(&ENGINES[0])
            .2
    }

    /// Имя поисковика для подписей («Найти в …»).
    pub fn engine_name(&self) -> String {
        if self.search == "custom" && custom_ok(&self.custom_search) {
            let rest = self.custom_search.split_once("://").map_or("", |(_, r)| r);
            return rest
                .split(['/', '?'])
                .next()
                .unwrap_or(rest)
                .trim_start_matches("www.")
                .to_string();
        }
        ENGINES
            .iter()
            .find(|e| e.0 == self.search)
            .unwrap_or(&ENGINES[0])
            .1
            .to_string()
    }

    pub fn to_value(&self) -> Value {
        json!({
            "search": self.search,
            "lang": self.lang,
            "sleepMinutes": self.sleep_minutes,
            "discardMinutes": self.discard_minutes,
            "startup": self.startup,
            "startPage": self.start_page,
            "zoom": self.zoom,
            "downloadDir": self.download_dir,
            "customSearch": self.custom_search,
            "timezone": self.timezone,
            "neverSleep": self.never_sleep,
            "blockedSites": self.blocked,
            "tabAudio": self.tab_audio.iter().map(AudioRule::to_value).collect::<Vec<_>>(),
            "clocks": self.clocks,
            "extPinned": self.ext_pinned,
            "extRecent": self.ext_recent,
            "theme": self.theme,
            "themeLight": self.theme_light,
            "themeDark": self.theme_dark,
            "fps60": self.fps60,
            "videoButton": self.video_button,
            "siteChrome": self.site_chrome,
            "smartScreen": self.smart_screen,
            "autoUpdate": self.auto_update,
            "extUpdates": self.ext_updates,
            "mixerVolumes": self.mixer_volumes,
            "vpn": self.vpn.to_value(),
        })
    }

    /// Поля из `v` поверх текущих; чужие значения отбрасываются.
    pub fn apply(&mut self, v: &Value) {
        if let Some(c) = v["customSearch"].as_str() {
            let c = c.trim();
            if c.is_empty() || custom_ok(c) {
                self.custom_search = c.chars().take(2048).collect();
            }
        }
        if let Some(s) = v["search"].as_str() {
            if ENGINES.iter().any(|e| e.0 == s) || (s == "custom" && custom_ok(&self.custom_search))
            {
                self.search = s.to_string();
            }
        }
        if let Some(t) = v["theme"].as_str() {
            if matches!(t, "auto" | "dark" | "light") {
                self.theme = t.to_string();
            }
        }
        if let Some(t) = v["themeLight"]
            .as_str()
            .filter(|t| crate::themes::id_valid(t))
        {
            self.theme_light = t.to_string();
        }
        if let Some(t) = v["themeDark"]
            .as_str()
            .filter(|t| crate::themes::id_valid(t))
        {
            self.theme_dark = t.to_string();
        }
        if let Some(on) = v["videoButton"].as_bool() {
            self.video_button = on;
        }
        if let Some(f) = v["fps60"].as_bool() {
            self.fps60 = f;
        }
        if let Some(c) = v["siteChrome"].as_bool() {
            self.site_chrome = c;
        }
        if let Some(on) = v["smartScreen"].as_bool() {
            self.smart_screen = on;
        }
        if let Some(on) = v["autoUpdate"].as_bool() {
            self.auto_update = on;
        }
        if v["vpn"].is_object() {
            self.vpn = crate::vpn::Config::from_value(&v["vpn"]);
        }
        if let Some(on) = v["extUpdates"].as_bool() {
            self.ext_updates = on;
        }
        if let Some(map) = v["mixerVolumes"].as_object() {
            for (device, level) in map.iter().take(64) {
                if let Some(level) = level.as_f64().filter(|l| (0.0..=1.0).contains(l)) {
                    if device.len() <= 256 {
                        self.mixer_volumes.insert(device.clone(), level as f32);
                    }
                }
            }
        }
        if let Some(l) = v["lang"].as_str() {
            if matches!(l, "auto" | "ru" | "en") {
                self.lang = l.to_string();
            }
        }
        if let Some(m) = v["sleepMinutes"].as_u64() {
            self.sleep_minutes = (m as u32).clamp(1, 24 * 60);
        }
        if let Some(m) = v["discardMinutes"].as_u64() {
            self.discard_minutes = (m as u32).min(7 * 24 * 60);
        }
        if let Some(s) = v["startup"].as_str() {
            if matches!(s, "restore" | "newtab" | "page") {
                self.startup = s.to_string();
            }
        }
        if let Some(p) = v["startPage"].as_str() {
            self.start_page = p.trim().chars().take(2048).collect();
        }
        if let Some(d) = v["downloadDir"].as_str() {
            if d.is_empty() || Path::new(d).is_dir() {
                self.download_dir = d.to_string();
            }
        }
        if let Some(t) = v["timezone"].as_str() {
            if timezone_ok(t) {
                self.timezone = t.to_string();
            }
        }
        let ids = |v: &Value, limit: usize| -> Option<Vec<String>> {
            Some(
                v.as_array()?
                    .iter()
                    .filter_map(|x| x.as_str())
                    .filter(|x| {
                        !x.is_empty()
                            && x.len() <= 64
                            && x.chars().all(|c| c.is_ascii_alphanumeric())
                    })
                    .map(String::from)
                    .take(limit)
                    .collect(),
            )
        };
        if let Some(list) = ids(&v["extPinned"], 50) {
            self.ext_pinned = list;
        }
        if let Some(list) = ids(&v["extRecent"], 10) {
            self.ext_recent = list;
        }
        if let Some(list) = v["clocks"].as_array() {
            let clocks: Vec<String> = list
                .iter()
                .filter_map(|c| c.as_str())
                .filter(|c| timezone_ok(c))
                .map(String::from)
                .collect();
            // свои часы ровно одни, всего не больше трёх
            if clocks.len() <= 3 && clocks.iter().filter(|c| c.is_empty()).count() == 1 {
                self.clocks = clocks;
            }
        }
        if let Some(list) = v["blockedSites"].as_array() {
            self.blocked = list
                .iter()
                .filter_map(|b| b.as_str())
                .filter(|b| {
                    b.split_once(' ').is_some_and(|(kind, site)| {
                        !kind.is_empty()
                            && kind.chars().all(|c| c.is_ascii_lowercase())
                            && !site.is_empty()
                            && site.len() < 256
                            && site.chars().all(|c| {
                                c.is_ascii_alphanumeric()
                                    || matches!(c, '.' | '-' | '[' | ']' | ':')
                            })
                    })
                })
                .take(500)
                .map(String::from)
                .collect();
        }
        if let Some(list) = v["tabAudio"].as_array() {
            self.tab_audio = list
                .iter()
                .filter_map(AudioRule::from_value)
                .take(500)
                .collect();
        }
        if let Some(list) = v["neverSleep"].as_array() {
            self.never_sleep = list
                .iter()
                .filter_map(|h| h.as_str())
                .map(|h| h.trim().to_ascii_lowercase())
                .filter(|h| {
                    !h.is_empty()
                        && h.len() < 256
                        && h.chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
                })
                .take(500)
                .collect();
        }
        if let Some(z) = v["zoom"].as_u64() {
            if (25..=500).contains(&z) {
                self.zoom = z as u32;
            }
        }
    }

    /// Масштаб для WebView2 (`ZoomFactor`).
    pub fn zoom_factor(&self) -> f64 {
        f64::from(self.zoom) / 100.0
    }

    pub fn load(dir: &Path) -> Self {
        let mut s = Self::default();
        if let Some(v) = crate::files::read_json(&path(dir)) {
            s.apply(&v);
        }
        #[cfg(windows)]
        crate::efirra::set_rules(&s.tab_audio);
        s
    }

    /// Ответ на звук вкладки для сайта и программы: старый на ту же пару заменяется.
    pub fn set_audio_rule(&mut self, rule: AudioRule) {
        self.tab_audio
            .retain(|r| !(r.origin == rule.origin && r.exe == rule.exe));
        if self.tab_audio.len() < 500 {
            self.tab_audio.push(rule);
        }
    }

    /// Забыть ответ сайту (для всех программ).
    pub fn forget_audio_rule(&mut self, origin: &str, exe: Option<&str>) {
        self.tab_audio
            .retain(|r| !(r.origin == origin && exe.is_none_or(|e| r.exe == e)));
    }

    pub fn save(&self, dir: &Path) {
        crate::files::write_later(&path(dir), self.to_value().to_string());
        #[cfg(windows)]
        crate::efirra::set_rules(&self.tab_audio);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_audio_rules() {
        let mut s = Settings::default();
        s.apply(&json!({ "tabAudio": [
            { "origin": "https://www.twitch.tv", "app": "efirra.exe", "name": "Efirra", "allow": true },
            { "origin": "javascript:alert(1)", "app": "efirra.exe", "allow": true },
            { "origin": "https://a.b", "app": "..\\x.dll", "allow": true },
            { "origin": "https://a.b", "app": "efirra.exe", "name": "E\u{7}", "allow": true },
        ]}));
        assert_eq!(s.tab_audio.len(), 1);
        assert!(s.tab_audio[0].allow);
        let mut back = Settings::default();
        back.apply(&s.to_value());
        assert_eq!(back.tab_audio, s.tab_audio);
        s.set_audio_rule(AudioRule {
            origin: "https://www.twitch.tv".into(),
            exe: "efirra.exe".into(),
            name: "Efirra".into(),
            allow: false,
        });
        assert_eq!(s.tab_audio.len(), 1);
        assert!(!s.tab_audio[0].allow);
        s.forget_audio_rule("https://www.twitch.tv", None);
        assert!(s.tab_audio.is_empty());
    }

    // аргументы движка — только у WebView2
    #[cfg(windows)]
    #[test]
    fn fps60_is_on_by_default_and_saved() {
        let mut s = Settings::default();
        assert!(s.fps60 && s.site_chrome);
        // сеть: всё включено, пока не выключат; чужие значения не принимаются
        assert!(s.smart_screen && s.auto_update && s.ext_updates);
        s.apply(&json!({ "smartScreen": false, "autoUpdate": "no", "extUpdates": false }));
        assert!(!s.smart_screen && s.auto_update && !s.ext_updates);
        assert_eq!(s.to_value()["smartScreen"], false);
        s.apply(&json!({ "siteChrome": false }));
        assert!(!s.site_chrome);
        // флаг захвата своей вкладки — всегда последним (если движок знает `ScreenCaptureStarting`)
        // флаг «рисовать и под чужим окном» — всегда первым
        const ALWAYS: &str = "--disable-features=CalculateNativeWinOcclusion";
        let args = |s: &Settings| {
            let a = crate::browser::browser_arguments(s);
            a.trim_end_matches(crate::browser::CAPTURE_FLAG)
                .trim_end()
                .strip_prefix(ALWAYS)
                .expect("флаг закрытого окна первым")
                .trim_start()
                .to_string()
        };
        assert_eq!(args(&s), "--enable-features=ThrottleMainFrameTo60Hz");
        s.apply(&json!({ "fps60": false }));
        assert!(!s.fps60);
        assert_eq!(args(&s), "");
        // чужое значение не меняет настройку
        s.apply(&json!({ "fps60": "yes" }));
        assert!(!s.fps60);
        assert_eq!(s.to_value()["fps60"], false);
        // строка Chrome без «Edg/»: так сайты расширений не строят страницы «для Edge»
        assert_eq!(
            crate::browser::chrome_user_agent("158"),
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
        );
        s.apply(&json!({ "siteChrome": true }));
        assert!(crate::browser::browser_arguments(&s)
            .starts_with(&format!("{ALWAYS} --user-agent=\"Mozilla/5.0 ")));
    }

    #[test]
    fn apply_and_engine() {
        let mut s = Settings::default();
        assert_eq!(s.engine(), ENGINES[0].2);
        s.apply(&json!({ "search": "yandex", "lang": "en", "sleepMinutes": 0, "discardMinutes": 99999999 }));
        assert_eq!(s.engine(), "https://yandex.ru/search/?text=");
        assert_eq!(s.lang, "en");
        assert_eq!(s.sleep_minutes, 1);
        assert_eq!(s.discard_minutes, 7 * 24 * 60);
        s.apply(&json!({ "search": "evil", "lang": "de" }));
        assert_eq!(s.search, "yandex");
        assert_eq!(s.lang, "en");
        s.apply(&json!({ "startup": "page", "startPage": "  ya.ru ", "zoom": 125 }));
        assert_eq!(
            (s.startup.as_str(), s.start_page.as_str(), s.zoom),
            ("page", "ya.ru", 125)
        );
        s.apply(&json!({ "startup": "boom", "zoom": 999 }));
        assert_eq!((s.startup.as_str(), s.zoom), ("page", 125));
        s.apply(&json!({ "search": "custom", "customSearch": "https://search.example/?q=%s&x=1" }));
        assert_eq!(s.engine(), "https://search.example/?q=%s&x=1");
        assert_eq!(s.engine_name(), "search.example");
        s.apply(&json!({ "customSearch": "ftp://bad/%s" }));
        assert_eq!(s.custom_search, "https://search.example/?q=%s&x=1");
        s.apply(&json!({ "timezone": "Europe/Berlin" }));
        s.apply(&json!({ "timezone": "</script>" }));
        assert_eq!(s.timezone, "Europe/Berlin");
        s.apply(&json!({ "theme": "light" }));
        s.apply(&json!({ "theme": "purple" }));
        assert_eq!(s.theme, "light");
        s.apply(&json!({ "clocks": ["Asia/Tokyo", "", "America/New_York"] }));
        assert_eq!(s.clocks, ["Asia/Tokyo", "", "America/New_York"]);
        s.apply(&json!({ "clocks": ["Asia/Tokyo", "Europe/Paris"] }));
        s.apply(&json!({ "clocks": ["", "", ""] }));
        assert_eq!(s.clocks.len(), 3);
        s.apply(&json!({ "extPinned": ["abc123", "../x"], "extRecent": ["a", "b"] }));
        assert_eq!(s.ext_pinned, ["abc123"]);
        s.apply(&json!({ "neverSleep": ["Twitch.tv", "bad/host", "youtube.com"] }));
        assert_eq!(s.never_sleep, ["twitch.tv", "youtube.com"]);
        let mut back = Settings::default();
        back.apply(&s.to_value());
        assert_eq!(back, s);
    }
}
