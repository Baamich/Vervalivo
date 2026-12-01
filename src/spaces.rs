//! Пространства (`spaces.json`): наборы вкладок в одном окне с общими входами, историей и
//! закладками, как «рабочие пространства» Opera. У каждого имя, цвет и своё время сна.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

/// Цвета на выбор — те же, что у групп вкладок.
pub const COLORS: [&str; 8] = [
    "#f2a65a", "#6b8afd", "#4cc38a", "#e5484d", "#b07cf0", "#3fb6c7", "#e8c547", "#8a93ad",
];
const LIMIT: usize = 6;

#[derive(Clone, Debug, PartialEq)]
pub struct Space {
    pub id: u32,
    /// Пусто — «Основное» на языке Vervalivo.
    pub name: String,
    pub color: String,
    /// Значок из набора панели (`home`, `game`…); неизвестный панель рисует домиком.
    pub icon: String,
    /// Через сколько минут невидимая вкладка засыпает (замирает, экран сна).
    pub sleep: u32,
    /// Через сколько минут выгружается совсем; 0 — никогда.
    pub discard: u32,
}

impl Space {
    pub fn times(&self) -> (Duration, Option<Duration>) {
        let min = |m: u32| Duration::from_secs(u64::from(m) * 60);
        (
            min(self.sleep),
            (self.discard > 0).then(|| min(self.discard)),
        )
    }
}

pub struct Spaces {
    path: PathBuf,
    pub list: Vec<Space>,
}

impl Spaces {
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("spaces.json");
        let mut list: Vec<Space> = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(from_value)
            .take(LIMIT)
            .collect();
        list.dedup_by_key(|s| s.id);
        if list.is_empty() {
            list.push(Space {
                id: 1,
                name: String::new(),
                color: COLORS[0].into(),
                icon: "home".into(),
                sleep: 1,
                discard: 30,
            });
        }
        Self { path, list }
    }

    pub fn save(&self) {
        let temp = self.path.with_extension("json.tmp");
        let result = std::fs::write(&temp, self.to_value().to_string())
            .and_then(|_| std::fs::rename(&temp, &self.path));
        if let Err(e) = result {
            eprintln!("[vervalivo] пространства не сохранились: {e}");
        }
    }

    pub fn to_value(&self) -> Value {
        Value::Array(
            self.list
                .iter()
                .map(|s| {
                    json!({
                        "id": s.id, "name": s.name, "color": s.color, "icon": s.icon,
                        "sleep": s.sleep, "discard": s.discard,
                    })
                })
                .collect(),
        )
    }

    pub fn first(&self) -> u32 {
        self.list[0].id
    }

    pub fn get(&self, id: u32) -> &Space {
        self.list
            .iter()
            .find(|s| s.id == id)
            .unwrap_or(&self.list[0])
    }

    pub fn has(&self, id: u32) -> bool {
        self.list.iter().any(|s| s.id == id)
    }

    /// Новое пространство: цвет по кругу, сон как у первого. `None` — больше нельзя.
    pub fn add(&mut self, name: &str) -> Option<u32> {
        if self.list.len() >= LIMIT {
            return None;
        }
        let id = self.list.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        self.list.push(Space {
            id,
            name: clean_name(name),
            color: COLORS[(id as usize - 1) % COLORS.len()].into(),
            icon: "home".into(),
            sleep: 1,
            discard: 30,
        });
        Some(id)
    }

    /// Правка полей из `v`; чужие значения отбрасываются.
    pub fn edit(&mut self, id: u32, v: &Value) {
        let Some(s) = self.list.iter_mut().find(|s| s.id == id) else {
            return;
        };
        if let Some(name) = v["name"].as_str() {
            s.name = clean_name(name);
        }
        if let Some(color) = v["color"].as_str() {
            if COLORS.contains(&color) {
                s.color = color.into();
            }
        }
        if let Some(icon) = v["icon"].as_str() {
            if icon_ok(icon) {
                s.icon = icon.into();
            }
        }
        if let Some(m) = v["sleep"].as_u64() {
            s.sleep = (m as u32).clamp(1, 24 * 60);
        }
        if let Some(m) = v["discard"].as_u64() {
            s.discard = (m as u32).min(7 * 24 * 60);
        }
    }

    /// Убрать; последнее не убирается.
    pub fn remove(&mut self, id: u32) -> bool {
        if self.list.len() <= 1 || !self.has(id) {
            return false;
        }
        self.list.retain(|s| s.id != id);
        true
    }
}

fn icon_ok(icon: &str) -> bool {
    !icon.is_empty() && icon.len() <= 20 && icon.chars().all(|c| c.is_ascii_lowercase())
}

fn clean_name(name: &str) -> String {
    name.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect()
}

fn from_value(v: &Value) -> Option<Space> {
    let color = v["color"].as_str().unwrap_or_default();
    Some(Space {
        id: v["id"].as_u64().filter(|id| *id > 0)? as u32,
        name: clean_name(v["name"].as_str().unwrap_or_default()),
        color: if COLORS.contains(&color) {
            color.into()
        } else {
            COLORS[0].into()
        },
        icon: v["icon"]
            .as_str()
            .filter(|i| icon_ok(i))
            .unwrap_or("home")
            .into(),
        sleep: (v["sleep"].as_u64().unwrap_or(1) as u32).clamp(1, 24 * 60),
        discard: (v["discard"].as_u64().unwrap_or(30) as u32).min(7 * 24 * 60),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaces() {
        let dir = std::env::temp_dir().join(format!("vervalivo-spaces-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::remove_file(dir.join("spaces.json"));
        let mut s = Spaces::load(&dir);
        assert_eq!(s.list.len(), 1);
        assert_eq!(s.get(1).times().0, Duration::from_secs(60));
        assert!(!s.remove(1), "последнее не убирается");
        let id = s.add("  Работа\n").unwrap();
        assert_eq!(s.get(id).name, "Работа");
        s.edit(
            id,
            &json!({ "color": "#000", "sleep": 0, "discard": 0, "name": "Дом", "icon": "<svg>" }),
        );
        assert_eq!(s.get(id).icon, "home");
        s.edit(id, &json!({ "icon": "game" }));
        assert_eq!(s.get(id).icon, "game");
        let sp = s.get(id).clone();
        assert_eq!((sp.name.as_str(), sp.sleep, sp.discard), ("Дом", 1, 0));
        assert_eq!(sp.times().1, None);
        assert_ne!(sp.color, "#000");
        s.save();
        assert_eq!(Spaces::load(&dir).list, s.list);
        assert!(s.remove(1));
        assert_eq!(s.first(), id);
        // нет такого — первое
        assert_eq!(s.get(999).id, id);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
