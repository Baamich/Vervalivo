//! Темы оформления: цвета, шрифт, скругление и форма вкладок для панели и своих страниц.
//! Встроенные — ниже; свои — файлы `Themes/*.json` в папке профиля (как сделать — в настройках).
//! Каждое значение проверяется: в страницы уходят только цвета `#rrggbb`, имя шрифта,
//! число и слово из списка — никакого произвольного CSS.

use std::path::Path;

use serde_json::{json, Map, Value};

/// Цветовые поля темы.
const COLORS: [&str; 9] = [
    "sky", "sky2", "sky3", "line", "text", "dim", "accent", "rail", "field",
];
/// Формы вкладок.
const TABS: [&str; 6] = ["lift", "pill", "line", "notch", "block", "mark"];

pub const LIGHT_DEFAULT: &str = "gzhel";
pub const DARK_DEFAULT: &str = "obsidian";

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub id: String,
    pub name: String,
    pub dark: bool,
    /// Проверенные значения: цвета, `font`, `radius`, `tab`.
    pub vars: Map<String, Value>,
    pub custom: bool,
}

/// (id, имя по-русски, имя по-английски, тёмная, sky, sky2, sky3, line, text, dim, accent, rail, field, шрифт, скругление, вкладки)
type Row = (
    &'static str,
    &'static str,
    &'static str,
    bool,
    [&'static str; 9],
    &'static str,
    u32,
    &'static str,
);

const BUILTIN: [Row; 13] = [
    (
        "gzhel",
        "Гжель",
        "Gzhel",
        false,
        [
            "#fbfcfe", "#ffffff", "#e9eef9", "#c9d5ef", "#16285a", "#5a6d9c", "#1f4fb8", "#f4f7fd",
            "#f1f5fd",
        ],
        "Segoe UI",
        6,
        "line",
    ),
    (
        "ice",
        "Лёд",
        "Ice",
        false,
        [
            "#eaf4f8", "#f9fdfe", "#d6eaf1", "#bfdde6", "#123a45", "#56808c", "#0f8a9d", "#d6eaf1",
            "#e6f3f7",
        ],
        "Calibri",
        14,
        "pill",
    ),
    (
        "mint",
        "Мятный терминал",
        "Mint terminal",
        false,
        [
            "#edf6f0", "#f9fcfa", "#dcebe1", "#c3dccd", "#16382a", "#4f7563", "#1e7f4f", "#dcebe1",
            "#ffffff",
        ],
        "Consolas",
        3,
        "line",
    ),
    (
        "pop",
        "Поп",
        "Pop",
        false,
        [
            "#ffffff", "#fff3f8", "#ffe3ee", "#ffd1e3", "#1e1b2c", "#6c6a7d", "#ff3e8a", "#ffffff",
            "#f2fbfd",
        ],
        "Segoe UI Semibold",
        16,
        "pill",
    ),
    (
        "ink",
        "Синие чернила",
        "Blue ink",
        false,
        [
            "#f4f5fa", "#fbfbfd", "#e6e9f2", "#d4d9ea", "#1c2a5e", "#5e6890", "#2b46c9", "#e6e9f2",
            "#f2f4fa",
        ],
        "Cambria",
        6,
        "mark",
    ),
    (
        "haze",
        "Рассветная дымка",
        "Dawn haze",
        false,
        [
            "#f3eef4", "#fbf8fb", "#e8dfe9", "#e0d5e1", "#352c3d", "#7b6f84", "#c56a3a", "#e8dfe9",
            "#f4eef4",
        ],
        "Candara",
        12,
        "lift",
    ),
    (
        "obsidian",
        "Обсидиан",
        "Obsidian",
        true,
        [
            "#1a1b1e", "#222428", "#2c2e33", "#2f3237", "#e4e6ea", "#8d9199", "#8fa8c8", "#16171a",
            "#17181b",
        ],
        "Segoe UI",
        6,
        "lift",
    ),
    (
        "depth",
        "Глубина",
        "Depth",
        true,
        [
            "#06222b", "#0b2f3a", "#124452", "#15495a", "#d9f3f2", "#7fa9ad", "#39d5c9", "#041a21",
            "#041a21",
        ],
        "Calibri",
        14,
        "pill",
    ),
    (
        "aurora",
        "Северное сияние",
        "Aurora",
        true,
        [
            "#0b1a1e", "#12262b", "#1c3a3f", "#1c3a3f", "#e2f2ee", "#86a7a2", "#7be0b0", "#081316",
            "#081316",
        ],
        "Segoe UI",
        10,
        "lift",
    ),
    (
        "neon",
        "Вывеска",
        "Neon sign",
        true,
        [
            "#120d1f", "#19122b", "#2c2145", "#2c2145", "#f2e9ff", "#9b8db7", "#ff4fb4", "#0e0a18",
            "#0e0a18",
        ],
        "Bahnschrift",
        6,
        "notch",
    ),
    (
        "arena",
        "Арена",
        "Arena",
        true,
        [
            "#121015", "#1b181f", "#2c2731", "#2c2731", "#f1edf2", "#958d9c", "#e5293f", "#0d0b10",
            "#0d0b10",
        ],
        "Bahnschrift",
        2,
        "notch",
    ),
    (
        "terminal",
        "Терминал",
        "Terminal",
        true,
        [
            "#0a0f14", "#0f161d", "#1b2834", "#1b2834", "#cfe9ff", "#6f8aa1", "#7fd1ff", "#070b0f",
            "#070b0f",
        ],
        "Consolas",
        2,
        "block",
    ),
    (
        "space",
        "Космос",
        "Space",
        true,
        [
            "#070a14", "#0e1424", "#1a2240", "#1a2240", "#e8ecff", "#8b93b8", "#7fb2ff", "#05070e",
            "#05070e",
        ],
        "Bahnschrift Light",
        10,
        "line",
    ),
];

fn color_ok(c: &str) -> bool {
    let hex = c.strip_prefix('#').unwrap_or("");
    matches!(hex.len(), 3 | 6 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit())
}

fn font_ok(f: &str) -> bool {
    !f.is_empty()
        && f.len() <= 80
        && f.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | ',' | '-'))
}

fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

/// Проверенные поля темы из JSON; чужое и битое отбрасывается. Без цвета фона — не тема.
fn vars_of(v: &Value) -> Option<Map<String, Value>> {
    let mut out = Map::new();
    for key in COLORS {
        if let Some(c) = v[key].as_str().filter(|c| color_ok(c)) {
            out.insert(key.into(), json!(c));
        }
    }
    if let Some(f) = v["font"].as_str().filter(|f| font_ok(f)) {
        out.insert("font".into(), json!(f));
    }
    if let Some(r) = v["radius"].as_u64().filter(|r| *r <= 24) {
        out.insert("radius".into(), json!(r));
    }
    if let Some(t) = v["tab"].as_str().filter(|t| TABS.contains(t)) {
        out.insert("tab".into(), json!(t));
    }
    out.contains_key("sky").then_some(out)
}

/// Встроенные и свои из `dir/Themes`. `ru` — на каком языке имена встроенных.
pub fn load(dir: &Path, ru: bool) -> Vec<Theme> {
    let mut list: Vec<Theme> = BUILTIN
        .iter()
        .map(|(id, name_ru, name_en, dark, c, font, radius, tab)| {
            let mut vars = Map::new();
            for (key, value) in COLORS.iter().zip(c.iter()) {
                vars.insert((*key).into(), json!(value));
            }
            vars.insert("font".into(), json!(font));
            vars.insert("radius".into(), json!(radius));
            vars.insert("tab".into(), json!(tab));
            Theme {
                id: (*id).into(),
                name: if ru { *name_ru } else { *name_en }.into(),
                dark: *dark,
                vars,
                custom: false,
            }
        })
        .collect();
    let Ok(entries) = std::fs::read_dir(dir.join("Themes")) else {
        return list;
    };
    let mut files: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("json"))
        })
        .collect();
    files.sort();
    for path in files.into_iter().take(50) {
        let Some(stem) = path.file_stem().map(|s| s.to_string_lossy().to_string()) else {
            continue;
        };
        let id = format!("my-{stem}");
        if !id_ok(&id) || list.iter().any(|t| t.id == id) {
            continue;
        }
        let Some(v) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok())
        else {
            continue;
        };
        let Some(vars) = vars_of(&v) else { continue };
        let name: String = v["name"]
            .as_str()
            .unwrap_or(&stem)
            .chars()
            .filter(|c| !c.is_control())
            .take(40)
            .collect();
        list.push(Theme {
            id,
            name,
            dark: v["dark"].as_bool().unwrap_or(true),
            vars,
            custom: true,
        });
    }
    list
}

/// Тема по id нужной яркости; нет такой — встроенная по умолчанию.
pub fn pick<'a>(list: &'a [Theme], id: &str, dark: bool) -> &'a Theme {
    let fallback = if dark { DARK_DEFAULT } else { LIGHT_DEFAULT };
    list.iter()
        .find(|t| t.id == id && t.dark == dark)
        .or_else(|| list.iter().find(|t| t.id == fallback))
        .expect("встроенные темы есть всегда")
}

pub fn to_value(list: &[Theme]) -> Value {
    Value::Array(
        list.iter()
            .map(|t| json!({ "id": t.id, "name": t.name, "dark": t.dark, "vars": t.vars, "custom": t.custom }))
            .collect(),
    )
}

pub fn id_valid(id: &str) -> bool {
    id_ok(id)
}

/// Сохранить тему из редактора. `base` — что правили: своя тема (`my-…`) перезаписывается
/// в свой файл, встроенная — в новый файл-копию, сама встроенная остаётся как была.
/// Возвращает номер сохранённой темы.
pub fn save(
    dir: &Path,
    base: &str,
    name: &str,
    dark: bool,
    values: &Value,
) -> Result<String, String> {
    let vars = vars_of(values).ok_or("нет цветов")?;
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect::<String>()
        .trim()
        .to_string();
    if name.is_empty() {
        return Err("нет имени".into());
    }
    let folder = dir.join("Themes");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let stem = match base.strip_prefix("my-") {
        Some(stem) if id_ok(base) && folder.join(format!("{stem}.json")).is_file() => {
            stem.to_string()
        }
        _ => {
            // копия встроенной: «gzhel-my», «gzhel-my-2»… — свободное имя файла
            let root: String = base
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                .take(30)
                .collect();
            let root = if root.is_empty() {
                "theme".to_string()
            } else {
                format!("{root}-my")
            };
            let mut stem = root.clone();
            let mut n = 2;
            while folder.join(format!("{stem}.json")).exists() {
                stem = format!("{root}-{n}");
                n += 1;
            }
            stem
        }
    };
    let mut file = vars;
    file.insert("name".into(), json!(name));
    file.insert("dark".into(), json!(dark));
    let text = serde_json::to_string_pretty(&Value::Object(file)).map_err(|e| e.to_string())?;
    std::fs::write(folder.join(format!("{stem}.json")), text).map_err(|e| e.to_string())?;
    Ok(format!("my-{stem}"))
}

/// Удалить свою тему (файл в `Themes`). Встроенные не удаляются.
pub fn remove(dir: &Path, id: &str) -> bool {
    let Some(stem) = id.strip_prefix("my-").filter(|_| id_ok(id)) else {
        return false;
    };
    std::fs::remove_file(dir.join("Themes").join(format!("{stem}.json"))).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_builtin_as_copy_then_own_in_place() {
        let dir = std::env::temp_dir().join(format!("vervalivo-theme-edit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let gzhel = load(&dir, true)
            .into_iter()
            .find(|t| t.id == "gzhel")
            .unwrap();
        let mut vars = Value::Object(gzhel.vars.clone());
        vars["accent"] = json!("#ff0000");
        // встроенная — копией, сама остаётся
        let id = save(&dir, "gzhel", "Гжель (моя)", false, &vars).unwrap();
        assert_eq!(id, "my-gzhel-my");
        let list = load(&dir, true);
        assert_eq!(
            list.iter().find(|t| t.id == "gzhel").unwrap().vars["accent"],
            "#1f4fb8"
        );
        let mine = list.iter().find(|t| t.id == id).unwrap();
        assert!(mine.custom && !mine.dark);
        assert_eq!(mine.vars["accent"], "#ff0000");
        assert_eq!(mine.name, "Гжель (моя)");
        // своя — в тот же файл
        vars["accent"] = json!("#00ff00");
        assert_eq!(save(&dir, &id, "Моя", false, &vars).unwrap(), id);
        assert_eq!(
            load(&dir, true).iter().find(|t| t.id == id).unwrap().vars["accent"],
            "#00ff00"
        );
        // вторая копия встроенной — своё имя файла
        assert_eq!(
            save(&dir, "gzhel", "Ещё", false, &vars).unwrap(),
            "my-gzhel-my-2"
        );
        // мусор не сохраняется, встроенную не удалить
        assert!(save(&dir, "gzhel", "x", false, &json!({ "accent": "red" })).is_err());
        assert!(!remove(&dir, "gzhel"));
        assert!(remove(&dir, &id));
        assert!(!load(&dir, true).iter().any(|t| t.id == id));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn themes() {
        let dir = std::env::temp_dir().join(format!("vervalivo-themes-{}", std::process::id()));
        let _ = std::fs::create_dir_all(dir.join("Themes"));
        std::fs::write(
            dir.join("Themes").join("night.json"),
            r##"{"name":"Ночь","dark":true,"sky":"#000000","accent":"#ff0000","font":"Arial","radius":99,"tab":"wavy","text":"red;}body{x"}"##,
        )
        .unwrap();
        std::fs::write(
            dir.join("Themes").join("bad.json"),
            r##"{"accent":"#fff"}"##,
        )
        .unwrap();
        let list = load(&dir, true);
        assert_eq!(list.iter().filter(|t| !t.custom).count(), 13);
        let mine = list.iter().find(|t| t.id == "my-night").unwrap();
        assert_eq!(mine.name, "Ночь");
        // чужое отброшено: скругление больше 24, неизвестная форма, CSS вместо цвета
        assert!(!mine.vars.contains_key("radius") && !mine.vars.contains_key("tab"));
        assert!(!mine.vars.contains_key("text"));
        assert!(!list.iter().any(|t| t.id == "my-bad"), "без фона — не тема");
        assert_eq!(pick(&list, "my-night", true).id, "my-night");
        // светлой с таким id нет — светлая по умолчанию
        assert_eq!(pick(&list, "my-night", false).id, LIGHT_DEFAULT);
        assert_eq!(pick(&list, "nope", true).id, DARK_DEFAULT);
        assert!(id_valid("my-night") && !id_valid("../x"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
