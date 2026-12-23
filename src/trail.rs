//! История вкладки «назад — вперёд», которая переживает сон и выгрузку. У движка история живёт
//! вместе со страницей: закрыли страницу — пропала. Здесь то, что было до неё (`past`) и после
//! (`future`), а середина (`live`) — список самого движка, он приходит по `HistoryChanged`.

/// Больше не храним (у Chromium предел тоже 50).
const LIMIT: usize = 50;

#[derive(Default)]
pub struct Trail {
    past: Vec<String>,
    live: Vec<String>,
    at: usize,
    future: Vec<String>,
    /// Номер открытой записи у движка.
    entry: i64,
    /// Идём по `past`/`future` в живой странице: движок сочтёт это новым переходом, и, когда он
    /// откроется, историю движка надо сбросить (`seen` вернёт `true`).
    hop: Option<String>,
}

/// Ответ `Page.getNavigationHistory`: записи (номер, адрес) и какая открыта.
pub fn parse(json: &str) -> Option<(Vec<(i64, String)>, usize)> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let list = v["entries"]
        .as_array()?
        .iter()
        .map(|e| Some((e["id"].as_i64()?, e["url"].as_str()?.to_string())))
        .collect::<Option<Vec<_>>>()?;
    let at = v["currentIndex"].as_u64()? as usize;
    (at < list.len()).then_some((list, at))
}

impl Trail {
    /// Движок показал свою историю. `true` — сбросить её (`Page.resetNavigationHistory`).
    pub fn seen(&mut self, mut list: Vec<(i64, String)>, mut at: usize) -> bool {
        let entry = list[at].0;
        if self.hop.is_some() {
            if entry == self.entry {
                return false; // ещё старая страница
            }
            self.hop = None;
            self.entry = entry;
            self.live = vec![list.swap_remove(at).1];
            self.at = 0;
            return true;
        }
        self.entry = entry;
        // пустая страница, с которой начинается вкладка: возвращаться на неё незачем
        if list[0].1 == "about:blank" {
            list.remove(0);
            at = at.saturating_sub(1);
        }
        // новый переход со страницы, за которой что-то было: «вперёд» больше некуда
        if !self.live.is_empty() && list.len() > self.live.len() {
            self.future.clear();
        }
        self.live = list.into_iter().map(|(_, url)| url).collect();
        self.at = at;
        false
    }

    /// Может ли сам движок (`engine` — что говорит он).
    pub fn engine_can(&self, back: bool, engine: bool) -> bool {
        // пока идём по своей истории, у движка она чужая
        engine && self.hop.is_none() && !(back && self.at == 0 && !self.live.is_empty())
    }

    pub fn can(&self, back: bool, engine: bool) -> bool {
        self.engine_can(back, engine) || !if back { &self.past } else { &self.future }.is_empty()
    }

    /// Страницу закрывают: её историю — к себе. Открытый адрес остаётся у вкладки.
    pub fn stow(&mut self) {
        let mut live = std::mem::take(&mut self.live);
        if !live.is_empty() {
            let mut after = live.split_off(self.at + 1);
            live.pop();
            self.past.append(&mut live);
            after.append(&mut self.future);
            self.future = after;
        }
        self.at = 0;
        let extra = self.past.len().saturating_sub(LIMIT);
        self.past.drain(..extra);
        self.future.truncate(LIMIT);
    }

    /// Новый адрес, а страницы движка нет (спит, выгружена) или она ещё в пути по нашей истории.
    pub fn leave(&mut self, current: &str, url: &str) {
        let hop = self.hop.take();
        self.stow();
        let from = hop.as_deref().unwrap_or(current);
        if !crate::pages::is_blank(from) {
            self.past.push(from.to_string());
        }
        self.future.clear();
        self.hop = hop.is_some().then(|| url.to_string());
    }

    pub fn hopping(&self) -> bool {
        self.hop.is_some()
    }

    /// Шаг по своей истории: куда идти. `alive` — страница есть и останется.
    pub fn step(&mut self, back: bool, current: &str, alive: bool) -> Option<String> {
        if if back { &self.past } else { &self.future }.is_empty() {
            return None;
        }
        let from = self.hop.take().unwrap_or_else(|| current.to_string());
        self.stow();
        let url = if back {
            self.future.insert(0, from);
            self.past.pop()?
        } else {
            self.past.push(from);
            self.future.remove(0)
        };
        self.hop = alive.then(|| url.clone());
        Some(url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(urls: &[&str]) -> Vec<(i64, String)> {
        let id = |u: &str| u.bytes().map(i64::from).sum();
        urls.iter().map(|u| (id(u), u.to_string())).collect()
    }

    #[test]
    fn steps_through_a_tab_that_slept() {
        let mut t = Trail::default();
        assert!(!t.seen(list(&["a", "b", "c"]), 1));
        assert!(t.engine_can(true, true) && t.can(false, true));
        // уснула на b, ушли на d: страница новая
        t.leave("b", "d");
        assert!(!t.seen(list(&["d"]), 0));
        assert!(t.can(true, false) && !t.can(false, false));
        // назад на b, ещё назад на a — и обратно
        assert_eq!(t.step(true, "d", true).as_deref(), Some("b"));
        assert!(!t.seen(list(&["d"]), 0), "ещё не открылась");
        assert!(t.seen(list(&["d", "b"]), 1), "открылась: сбросить");
        assert_eq!(t.step(true, "b", true).as_deref(), Some("a"));
        assert!(t.seen(list(&["b", "a"]), 1));
        assert!(!t.can(true, false));
        assert_eq!(t.step(false, "a", true).as_deref(), Some("b"));
        // не дождались — ещё раз вперёд
        assert_eq!(t.step(false, "a", true).as_deref(), Some("d"));
        assert!(t.seen(list(&["a", "d"]), 1));
        assert!(!t.can(false, false) && t.can(true, false));
        assert_eq!(t.step(true, "d", true).as_deref(), Some("b"));
        assert!(t.seen(list(&["d", "b"]), 1));
        // щелчок по ссылке посреди истории: «вперёд» пропадает, «назад» остаётся
        assert!(!t.seen(list(&["b"]), 0));
        assert!(!t.seen(list(&["b", "x"]), 1));
        assert!(!t.can(false, false) && t.engine_can(true, true));
    }

    #[test]
    fn unloaded_page_keeps_both_ways() {
        let mut t = Trail::default();
        t.seen(list(&["about:blank", "a", "b", "c"]), 2);
        t.stow();
        assert_eq!(t.step(false, "b", false).as_deref(), Some("c"));
        assert_eq!(t.step(true, "c", false).as_deref(), Some("b"));
        assert_eq!(t.step(true, "b", false).as_deref(), Some("a"));
        assert_eq!(t.step(true, "a", false), None);
    }

    #[test]
    fn the_blank_start_is_not_a_page() {
        let mut t = Trail::default();
        t.seen(list(&["about:blank", "a"]), 1);
        assert!(!t.can(true, true));
        t.seen(list(&["about:blank", "a", "b"]), 2);
        assert!(t.engine_can(true, true));
    }

    #[test]
    fn reads_the_engine_answer() {
        let json = r#"{"currentIndex":1,"entries":[{"id":3,"url":"a"},{"id":5,"url":"b"}]}"#;
        assert_eq!(
            parse(json),
            Some((vec![(3, "a".into()), (5, "b".into())], 1))
        );
        assert_eq!(parse(r#"{"currentIndex":2,"entries":[]}"#), None);
    }
}
