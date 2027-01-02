//! UI locale. Worker threads use canonical Russian for saved reviews and logs.
//! Card IDs, matching keys and untrusted player input are never translated here.
use serde::{Deserialize, Serialize};
use std::cell::Cell;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Language {
    #[default]
    Russian,
    English,
}

impl Language {
    /// First-run choice. Keep in sync with tools/WizardView.cs.
    pub(crate) fn system() -> Self {
        // SAFETY: The call takes no arguments and only returns a language identifier.
        Self::from_windows(unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() })
    }

    fn from_windows(id: u16) -> Self {
        // The low ten bits hold the primary language. 0x19 is LANG_RUSSIAN.
        if id & 0x3ff == 0x19 {
            Self::Russian
        } else {
            Self::English
        }
    }
}

thread_local! {
    static LANGUAGE: Cell<Language> = const { Cell::new(Language::Russian) };
}

pub(crate) fn set(language: Language) {
    LANGUAGE.set(language);
}
pub(crate) fn current() -> Language {
    LANGUAGE.get()
}
pub(crate) fn english() -> bool {
    current() == Language::English
}

macro_rules! tr {
    ($ru:literal, $en:literal $(,)?) => {
        if $crate::i18n::english() { $en } else { $ru }
    };
}
use crate::hero_stats::Aliases;
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{Arc, Weak},
};

#[derive(Default)]
struct Index {
    source: Weak<Aliases>,
    en: HashMap<String, String>,
    ru: HashMap<String, String>,
}

thread_local! {
    static INDEX: RefCell<Index> = RefCell::default();
    static GUIDES: RefCell<Weak<crate::compositions::Builds>> = const { RefCell::new(Weak::new()) };

}

// Older matches contain only the printed card name for some actions.
// Build their reverse index once per catalogue, never per frame.
pub fn catalogue(source: Option<&Arc<Aliases>>) {
    INDEX.with_borrow_mut(|index| {
        let Some(a) = source else {
            if !index.ru.is_empty() {
                *index = Index::default();
            }
            return;
        };
        if index.source.as_ptr() == Arc::as_ptr(a) {
            return;
        }
        *index = Index {
            source: Arc::downgrade(a),
            ..Default::default()
        };
        let mut add = |id: &str, ru: &str| {
            if let Some(en) = a.names.get(id) {
                index.en.insert(ru.to_owned(), en.clone());
                index.ru.insert(en.clone(), ru.to_owned());
            }
        };
        for (id, ru) in &a.ru_names {
            add(id, ru);
        }
        for (id, face) in &a.ru {
            add(id, &face.name);
        }
    });
}

pub fn name(value: &str) -> String {
    if let Some(label) = match value {
        "карту" => Some(tr!("карту", "a card")),
        "существо" => Some(tr!("существо", "a minion")),
        "Неизвестная карта" => Some(tr!("Неизвестная карта", "Unknown card")),
        "Выбранный герой" => Some(tr!("Выбранный герой", "Selected hero")),
        _ => None,
    } {
        return label.to_owned();
    }
    INDEX.with_borrow(|index| {
        let names = if english() { &index.en } else { &index.ru };
        names
            .get(value)
            .cloned()
            .unwrap_or_else(|| value.to_owned())
    })
}

pub fn card(id: &str, fallback: &str) -> String {
    INDEX
        .with_borrow(|index| {
            index
                .source
                .upgrade()?
                .localized_name(id)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| name(fallback))
}

pub fn tribe(tribe: &str) -> String {
    tribe
        .split(" / ")
        .map(|t| match t {
            "" | "Minion" => tr!("Существо", "Minion"),
            "Tavern Spell" => tr!("Заклинание таверны", "Tavern Spell"),
            "All" => tr!("Все", "All"),
            "Pirate" => tr!("Пират", "Pirate"),
            "Quilboar" => tr!("Свинобраз", "Quilboar"),
            "Mech" => tr!("Механизм", "Mech"),
            "Dragon" => tr!("Дракон", "Dragon"),
            "Murloc" => tr!("Мурлок", "Murloc"),
            "Beast" => tr!("Зверь", "Beast"),
            "Elemental" => tr!("Элементаль", "Elemental"),
            "Demon" => tr!("Демон", "Demon"),
            "Undead" => tr!("Нежить", "Undead"),
            "Naga" => tr!("Нага", "Naga"),
            "Aberration" => tr!("Аберрация", "Aberration"),
            _ => t,
        })
        .collect::<Vec<_>>()
        .join(" / ")
}

pub(crate) fn guides(builds: Option<&Arc<crate::compositions::Builds>>) {
    GUIDES.with_borrow_mut(|slot| {
        if builds.is_none_or(|b| slot.as_ptr() != Arc::as_ptr(b)) {
            *slot = builds.map(Arc::downgrade).unwrap_or_default();
        }
    });
}

fn localized_title(key: &str, english: bool) -> Option<String> {
    if !key.starts_with("TC ") {
        return None;
    }
    GUIDES.with_borrow(|slot| {
        let source = slot.upgrade()?;
        let row = source.rows.iter().find(|b| b.title == key)?;
        row.guide
            .as_ref()?
            .prose
            .as_ref()?
            .title(english)
            .map(str::to_owned)
    })
}

pub fn build_key(title: &str) -> &str {
    match title {
        "No direction" => "Без направления",
        "Multiple builds" => "Несколько сборок",
        "Menagerie" => "Солянка",
        _ => crate::tribes::TRIBES
            .iter()
            .find_map(|&(key, en)| (title == en || title == key).then(|| crate::hud::tribe_ru(key)))
            .unwrap_or(title),
    }
}
pub fn build(title: &str) -> String {
    let key = build_key(title);
    if !english() {
        return build_ru(key);
    }
    if let Some(name) = localized_title(key, true) {
        return name;
    }
    match key {
        "Несколько сборок" => "Multiple builds",
        "Без направления" => "No direction",
        "Солянка" => "Menagerie",
        _ => crate::tribes::TRIBES
            .iter()
            .find_map(|&(id, en)| (crate::hud::tribe_ru(id) == key).then_some(en))
            .unwrap_or(title),
    }
    .to_owned()
}
pub fn build_ru(title: &str) -> String {
    if let Some(name) = localized_title(title, false) {
        return name;
    }
    if title.starts_with("TC ")
        && let Some((id, card)) = title.split_once(" · ")
    {
        return format!("{id} · {}", name(card));
    }
    if let Some(name) = crate::tavern_compass::guides::russian(title) {
        return name.into();
    }
    let title = build_key(title);
    let translated = match title {
        "Eclectic Lightfang" => "Солянка · Клыки Света",
        "Demon Self Damage" => "Демоны · урон герою",
        "Pirate Bounty" => "Пираты · награды",
        "Aberration Ooze" => "Аберрации · слизни",
        "Beast Goldrinn's Blessing" => "Звери · благословение Голдринна",
        "Beast Goldrinn" => "Звери · Голдринн",
        "Demon Shop Buff" => "Демоны · усиление лавки",
        "Dragon End Of Turn" => "Драконы · конец хода",
        "Dragon Evoker" => "Драконы · Огневой пробудитель",
        "Elemental Bonus Keyword" => "Элементали · ключевые эффекты",
        "Mech Divine Shield" => "Механизмы · божественные щиты",
        "Mech Automaton" => "Механизмы · автоматоны",
        "Quilboar Bonus Keyword" => "Свинобразы · ключевые эффекты",
        "Undead Attack" => "Нежить · усиление атаки",
        "Undead Overflow" => "Нежить · переполнение стола",
        "Elemental Deathrattle" => "Элементали · предсмертные хрипы",
        "Murloc APM" => "Мурлоки · быстрый розыгрыш",
        "Elemental Azerite" => "Элементали · Живой азерит",
        "Neutral Tea Set" => "Солянка · чайный сервиз",
        "Neutral Eclectic Musician" => "Солянка · музыкант",
        "Murloc Squirky" => "Мурлоки · Сквирки",
        _ => "",
    };
    if !translated.is_empty() {
        return translated.into();
    }
    let Some((family, style)) = title.split_once(" - ") else {
        return title.to_owned();
    };
    let style = match style {
        "Spells/Shop Buff" => "заклинания и усиление лавки",
        "APM" => "быстрый розыгрыш",
        "Keywords" | "Keyword" => "ключевые эффекты",
        "Damage" | "Self Damage" => "урон герою",
        "APM Undead" => "быстрый розыгрыш",
        "Deathrattle" => "предсмертные хрипы",
        "Living Azerite" => "Живой азерит",
        "Ooze" => "слизь",
        "Overflow" => "переполнение стола",
        "Battlecries" => "боевые кличи",
        "Dragonstorm" => "драконий шторм",
        "Goldrinn" => "Голдринн",
        "Moonbeast" => "Лунный зверь",
        "Nether Drake" => "Дракон Пустоты",
        "Quilboars - End of Turn" | "End of Turn" => "конец хода",
        "Squirky Scholar" => "учёный мурлок",
        "APM Bounties" => "быстрый розыгрыш наград",
        "APM Evoker" => "Огневой пробудитель",
        "Divine Shield" => "Божественный щит",
        "Magnetic" => "магнетизм",
        _ => return title.to_owned(),
    };
    format!("{} · {style}", build_key(family))
}

// Expand both literals so Rust checks both sets of format arguments.
macro_rules! tf {
    ($ru:literal, $en:literal $(, $($args:tt)*)?) => {
        if $crate::i18n::english() {
            format!($en $(, $($args)*)?)
        } else {
            format!($ru $(, $($args)*)?)
        }
    };
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    #[test]
    fn language_migration_and_roundtrip() {
        let mut settings: Settings =
            serde_json::from_str(r#"{"english_names":true,"font_size":17}"#).unwrap();
        assert_eq!(settings.language, Language::Russian);
        settings.language = Language::English;
        let saved = serde_json::to_string(&settings).unwrap();
        assert!(!saved.contains("english_names"));
        let loaded: Settings = serde_json::from_str(&saved).unwrap();
        assert_eq!(loaded.language, Language::English);
        assert_eq!(loaded.font_size, 17);
    }

    #[test]
    fn only_russian_windows_starts_in_russian() {
        assert_eq!(Language::from_windows(0x0419), Language::Russian);
        for id in [0x0409, 0x0809, 0x0407, 0x0422, 0] {
            assert_eq!(Language::from_windows(id), Language::English);
        }
    }

    #[test]
    fn switching_changes_titles_and_effects_but_keeps_custom_labels() {
        let key = "Mechs - Divine Shield";
        for language in [Language::Russian, Language::English, Language::Russian] {
            set(language);
            assert_eq!(
                build(key),
                if english() {
                    key
                } else {
                    "Механизмы · Божественный щит"
                }
            );
            assert_eq!(build("Солянка"), tr!("Солянка", "Menagerie"));
            assert_eq!(
                tribe("Mech / Beast"),
                tr!("Механизм / Зверь", "Mech / Beast")
            );
            assert_eq!(
                crate::planner::State::Hand.label(),
                tr!("В руке", "In hand")
            );
            assert_eq!(build_key("Mechs"), build_key("Механизмы"));
            assert_eq!(build_key("No direction"), build_key("Без направления"));
            assert_eq!(build("My deck #1"), "My deck #1");
        }
    }
}
