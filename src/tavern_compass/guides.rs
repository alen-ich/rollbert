use super::{Game, translate::Prose};
use crate::{compositions::Build, hero_stats::Aliases, tribes::TRIBES};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, LazyLock},
};

#[derive(Serialize, Deserialize)]
pub(super) struct Post {
    kind: String,
    author: String,
    body: String,
}

#[derive(Deserialize)]
struct Translation {
    id: String,
    plan: Option<Plan>,
    author: String,
    license: String,
    title: String,
    ru: String,
    tip: String,
    en: String,
    races: Vec<String>,
    core: Vec<String>,
    support: Vec<String>,
    early: Vec<String>,
    warp: Vec<String>,
    lineup: Vec<String>,
    rating: Option<String>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Plan {
    ru: [String; 3],
    en: [String; 3],
}

impl Plan {
    pub(crate) fn steps(&self) -> &[String; 3] {
        if crate::i18n::english() {
            &self.en
        } else {
            &self.ru
        }
    }
}

static TRANSLATIONS: LazyLock<Vec<Translation>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("guides.json")).expect("TavernCompass translations")
});

#[derive(Clone, Default)]
pub(crate) struct Info {
    pub(crate) manacost: Option<crate::manacost::Rating>,
    pub(crate) compass_tier: Option<&'static str>,
    pub(crate) plan: Option<Plan>,
    pub(crate) prose: Option<Arc<Prose>>,
    pub(crate) races: Vec<&'static str>,
    pub(crate) warp: Vec<String>,
    pub(crate) lineup: Vec<String>,
    pub(crate) tip: String,
    pub(crate) credit: Option<String>,
    pub(crate) sample: u32,
}

pub(crate) fn russian(title: &str) -> Option<&'static str> {
    TRANSLATIONS
        .iter()
        .find(|g| g.title == title)
        .map(|g| g.ru.as_str())
}

fn tribe(name: &str) -> Option<&'static str> {
    TRIBES
        .iter()
        .find_map(|&(id, label)| (name == id || label.eq_ignore_ascii_case(name)).then_some(id))
}

impl Translation {
    fn build(&self, aliases: &Aliases) -> Option<Build> {
        let races = self
            .races
            .iter()
            .map(|r| tribe(r))
            .collect::<Option<Vec<_>>>()?;
        let mut card_ids = BTreeMap::new();
        let mut names = |ids: &[String]| {
            ids.iter()
                .filter_map(|id| {
                    let name = aliases.names.get(id)?.clone();
                    card_ids.insert(name.clone(), id.clone());
                    Some(name)
                })
                .collect::<Vec<_>>()
        };
        let core = names(&self.core);
        if core.len() != self.core.len()
            || core.len() < 2
            || self.core.iter().any(|id| {
                !aliases.pool.iter().any(|p| p.id == *id)
                    && !aliases
                        .faces
                        .get(id)
                        .is_some_and(|c| c.tribe == "Tavern Spell")
            })
        {
            return None;
        }
        let synergy = names(&self.support);
        let commit = names(&self.early);
        let warp = names(&self.warp);
        let lineup = names(&self.lineup);
        Some(Build {
            guide: Some(Info {
                plan: self.plan.clone(),
                prose: None,
                races: races.clone(),
                warp,
                lineup,
                tip: self.tip.clone(),
                credit: (self.license != "CC0 1.0").then(|| {
                    format!(
                        "TavernCompass · {} · {} · {}",
                        self.author, self.license, self.id
                    )
                }),
                ..Default::default()
            }),
            title: self.title.clone(),
            race: races.first().copied(),
            tier: self
                .rating
                .as_deref()
                .and_then(crate::compositions::grade)
                .map(str::to_owned),
            core,
            synergy,
            commit,
            card_ids,
            description: Some(self.en.clone()),
            difficulty: None,
        })
    }
}

fn guide_id(body: &str) -> String {
    use sha2::{Digest, Sha256};
    let lines = body
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|line| {
            if let Some((k, v)) = line.split_once(['：', ':']) {
                let k = k.trim();
                if (1..=6).contains(&k.chars().count()) && !k.contains(' ') {
                    return format!("{k}：{}", v.trim());
                }
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("{:x}", Sha256::digest(lines.as_bytes()))[..12].to_owned()
}

fn season_matches(patch: &str, season: &str) -> bool {
    !season.is_empty()
        && (patch == season
            || patch
                .strip_prefix(season)
                .is_some_and(|v| v.starts_with('.')))
}

fn translated(id: &str) -> Option<&'static Translation> {
    TRANSLATIONS.iter().find(|g| g.id == id)
}

// Preserve multiline advice, including indented subheadings such as
// "card name: effect". Other fields never become part of a translation.
fn fields(body: &str) -> HashMap<String, String> {
    let mut fields = HashMap::new();
    let mut continuation: Option<&mut String> = None;
    for line in body.lines() {
        let text = line.trim();
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = text.split_once(['：', ':']) {
            let key = key.trim().to_ascii_lowercase();
            let multiline = matches!(
                key.as_str(),
                "成型" | "时机" | "timing" | "要点" | "思路" | "运营" | "tips"
            );
            let metadata = matches!(
                key.as_str(),
                "作者"
                    | "author"
                    | "来源"
                    | "source"
                    | "许可"
                    | "license"
                    | "基于"
                    | "based"
                    | "赛季"
                    | "版本"
                    | "season"
                    | "种族"
                    | "tribes"
                    | "核心"
                    | "核心卡"
                    | "core"
                    | "辅助"
                    | "辅助卡"
                    | "可选"
                    | "support"
                    | "过渡"
                    | "early"
                    | "评级"
                    | "强度"
                    | "rating"
                    | "流派"
                    | "名称"
                    | "comp"
            );
            if multiline || metadata || !line.starts_with(char::is_whitespace) {
                let field = fields.entry(key).or_insert_with(|| value.trim().to_owned());
                continuation = multiline.then_some(field);
                continue;
            }
        }
        if let Some(out) = &mut continuation {
            out.push('\n');
            out.push_str(text);
        }
    }
    fields
}

fn structured(
    post: &Post,
    id: String,
    aliases: &Aliases,
    zh: &HashMap<String, String>,
    patch: &str,
) -> Option<Build> {
    let fields = fields(&post.body);
    let field = |keys: &[&str]| {
        keys.iter()
            .find_map(|&key| fields.get(key).map(String::as_str))
            .unwrap_or("")
    };
    let season = field(&["赛季", "版本", "season"]);
    if !season.is_empty() && !season_matches(patch, season) {
        return None;
    }
    let name = field(&["流派", "名称", "comp"]);
    if name.is_empty() {
        return None;
    }
    let license = ["CC0 1.0", "CC BY 4.0", "CC BY-SA 4.0"]
        .into_iter()
        .find(|s| field(&["许可", "license"]).starts_with(s))?;
    let author = field(&["作者", "author"]);
    if author.is_empty() || author.chars().count() > 60 || author.chars().any(char::is_control) {
        return None;
    }
    let split = |s: &str| {
        s.split(['、', '，', ',', ';', '；', '/'])
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let races = split(field(&["种族", "tribes"]))
        .iter()
        .map(|s| {
            Some(
                match s.as_str() {
                    "野兽" => "BEAST",
                    "恶魔" => "DEMON",
                    "龙" | "龙族" => "DRAGON",
                    "元素" => "ELEMENTAL",
                    "机械" | "机甲" => "MECHANICAL",
                    "鱼人" => "MURLOC",
                    "娜迦" | "纳迦" => "NAGA",
                    "海盗" => "PIRATE",
                    "野猪人" | "野猪" => "QUILBOAR",
                    "亡灵" => "UNDEAD",
                    "畸变怪" | "畸变" => "ABERRATION",
                    other => tribe(other)?,
                }
                .to_owned(),
            )
        })
        .collect::<Option<Vec<_>>>()?;
    let resolve = |name: &str| {
        zh.get(name).cloned().or_else(|| {
            aliases
                .pool
                .iter()
                .find(|p| {
                    aliases
                        .names
                        .get(&p.id)
                        .is_some_and(|s| s.eq_ignore_ascii_case(name))
                })
                .map(|p| p.id.clone())
        })
    };
    let core = split(field(&["核心", "核心卡", "core"]))
        .iter()
        .map(|n| resolve(n))
        .collect::<Option<Vec<_>>>()?;
    if !(2..=12).contains(&core.len()) || core.iter().collect::<HashSet<_>>().len() != core.len() {
        return None;
    }
    let optional = |keys: &[&str]| {
        split(field(keys))
            .iter()
            .filter_map(|n| resolve(n))
            .collect()
    };
    let title = format!("TC {id} · {}", aliases.names.get(&core[0])?);
    let rating = field(&["评级", "强度", "rating"]);
    let rating = crate::compositions::grade(rating).map(str::to_owned);
    let warp = zh
        .iter()
        .filter(|(n, _)| n.starts_with("时空扭曲") && post.body.contains(n.as_str()))
        .map(|(_, id)| id.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut build = Translation {
        id: id.clone(),
        plan: None,
        title,
        ru: String::new(),
        tip: String::new(),
        en: String::new(),
        author: author.into(),
        license: license.into(),
        races,
        core,
        support: optional(&["辅助", "辅助卡", "可选", "support"]),
        early: optional(&["过渡", "early"]),
        warp,
        lineup: Vec::new(),
        rating,
    }
    .build(aliases)?;
    build.guide.as_mut()?.prose = Some(Arc::new(Prose::new(
        &id,
        name.into(),
        field(&["成型", "时机", "timing"]).trim().into(),
        field(&["要点", "思路", "运营", "tips"]).trim().into(),
    )));
    Some(build)
}

pub(super) fn needs_chinese(posts: &[Post]) -> bool {
    posts
        .iter()
        .any(|p| p.kind == "guide" && translated(&guide_id(&p.body)).is_none())
}

#[cfg(test)]
pub(crate) fn bundled(aliases: &Aliases, patch: &str) -> Vec<Build> {
    catalogue(None, aliases, patch, &HashMap::new())
}

pub(super) fn catalogue(
    posts: Option<&[Post]>,
    aliases: &Aliases,
    patch: &str,
    zh: &HashMap<String, String>,
) -> Vec<Build> {
    let current = season_matches(patch, "37.2");
    let Some(posts) = posts else {
        return TRANSLATIONS
            .iter()
            .filter(|_| current)
            .filter_map(|g| g.build(aliases))
            .collect();
    };
    let removed: HashSet<_> = posts
        .iter()
        .filter(|p| p.kind == "retract")
        .map(|p| (&p.author, &p.body))
        .collect();
    let mut seen = HashSet::new();
    posts
        .iter()
        .filter(|p| p.kind == "guide")
        .filter_map(|post| {
            let id = guide_id(&post.body);
            if removed.contains(&(&post.author, &id)) || !seen.insert(id.clone()) {
                return None;
            }
            if let Some(g) = translated(&id) {
                if !current {
                    return None;
                }
                g.build(aliases)
            } else {
                structured(post, id, aliases, zh, patch)
            }
        })
        .collect()
}
// Compare first commitments at the same turn. End-of-game-only boards
// overrate expensive builds because players must survive to complete them.
pub(super) fn rate(rows: &mut [Build], games: &[Game], aliases: &Aliases, through: time::Date) {
    if rows.is_empty() {
        return;
    }
    let gold: HashMap<_, _> = aliases
        .pool
        .iter()
        .filter_map(|p| Some((p.golden.as_deref()?, p.id.as_str())))
        .collect();
    let cores: Vec<HashSet<_>> = rows
        .iter()
        .map(|b| b.core.iter().filter_map(|n| b.id(n)).collect())
        .collect();
    let mut results = HashMap::<&str, super::Results>::new();
    let mut groups: [Vec<_>; 4] = Default::default();
    for g in games {
        let age = (through - g.date().unwrap()).whole_days();
        let weight = 0.5_f64.powf(age as f64 / 14.);
        let players = std::iter::once((&g.hero, g.place, &g.my_boards, true)).chain(
            g.lobby_heroes
                .iter()
                .map(|p| (&p.hero, p.place, &p.boards, false)),
        );
        for (hero, place, boards, own) in players {
            let hero = aliases.base_hero(hero);
            let place = place.unwrap();
            results.entry(hero).or_default().add(place);
            let mut seen = HashSet::new();
            for (group, t) in groups.iter_mut().zip([6, 8, 10, 12]) {
                let Some(board) = boards
                    .get(&t)
                    .or_else(|| if own { None } else { boards.get(&(t - 1)) })
                else {
                    continue;
                };
                let ids: HashSet<_> = board
                    .iter()
                    .map(|id| gold.get(id.as_str()).copied().unwrap_or(id))
                    .collect();
                let hits: Vec<_> = cores
                    .iter()
                    .enumerate()
                    .filter_map(|(i, core)| {
                        let n = core.intersection(&ids).count();
                        (n >= 2 && n * 5 >= core.len() * 3).then_some((i, n))
                    })
                    .collect();
                let Some(best) = hits.iter().map(|x| x.1).max() else {
                    continue;
                };
                let choices: Vec<_> = hits
                    .into_iter()
                    .filter_map(|(i, n)| (n == best && seen.insert(i)).then_some(i))
                    .collect();
                group.push((hero, f64::from(place), weight, choices));
            }
        }
    }
    let mut scores = vec![(0., 0., 0.); rows.len()];
    for group in groups {
        if group.is_empty() {
            continue;
        }
        let base = group.iter().map(|x| x.1).sum::<f64>() / group.len() as f64;
        for (hero, place, w, choices) in group {
            let r = results[hero];
            let adjust = (r.avg() - 4.5) * f64::from(r.games) / (f64::from(r.games) + 20.)
                * (base - 1.)
                / 3.5;
            for i in choices {
                let (score, sum, squares) = &mut scores[i];
                *score += w * (place - base - adjust);
                *sum += w;
                *squares += w * w;
            }
        }
    }
    for (b, (score, sum, squares)) in rows.iter_mut().zip(scores) {
        if squares == 0. {
            continue;
        }
        let n = (sum * sum / squares).floor() as u32;
        if let Some(info) = &mut b.guide {
            info.sample = n;
        }
        if n >= 50 {
            let d = score / (sum + 40.);
            b.tier = Some(tier(d).into());
        }
    }
    rows.sort_by_key(|b| {
        (
            crate::compositions::tier_rank(b.tier.as_deref()),
            std::cmp::Reverse(b.guide.as_ref().map(|g| g.sample)),
        )
    });
}

pub(crate) fn tier(delta: f64) -> &'static str {
    if delta <= -0.5 {
        "S"
    } else if delta <= -0.2 {
        "A"
    } else if delta < 0.2 {
        "B"
    } else if delta < 0.5 {
        "C"
    } else {
        "D"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translations_cover_distinct_revisions_and_titles() {
        assert_eq!(TRANSLATIONS.len(), 27);
        let mut ids = HashSet::new();
        let mut titles = HashSet::new();
        for g in TRANSLATIONS.iter() {
            let plan = g.plan.as_ref().expect("bundled guide needs a plan");
            assert!(
                plan.ru
                    .iter()
                    .all(|s| s.contains(|c: char| ('а'..='я').contains(&c)))
            );
            assert!(
                plan.en
                    .iter()
                    .all(|s| s.contains(|c: char| c.is_ascii_alphabetic()))
            );
            assert!(ids.insert(&g.id) && titles.insert(&g.title));
            assert!(g.tip.contains(|c: char| ('а'..='я').contains(&c)));
            assert_eq!(russian(&g.title), Some(g.ru.as_str()));
            assert!(g.core.len() >= 2 && g.races.iter().all(|r| tribe(r).is_some()));
            assert!(!g.license.is_empty() && !g.author.is_empty());
        }
        assert!(season_matches("37.2.2", "37.2"));
        assert!(!season_matches("37.20", "37.2"));
    }

    #[test]
    fn new_posts_require_resolved_cores_and_respect_withdrawals() {
        let aliases=serde_json::from_value(serde_json::json!({"skins":{},"names":{"a":"A","b":"B"},"pool":[{"id":"a","races":[]},{"id":"b","races":[]}]})).unwrap();
        let body = "作者：Test\n许可：CC0 1.0\n流派: 甲\n种族：野兽\n核心：一、二";
        let id = guide_id(body);
        assert_eq!(
            id,
            guide_id(&body.replace("流派: 甲", "\n# note\n流派：甲"))
        );
        let mut posts = vec![Post {
            author: "author".into(),
            kind: "guide".into(),
            body: body.into(),
        }];
        let dict = HashMap::from([("一".into(), "a".into()), ("二".into(), "b".into())]);
        assert!(catalogue(Some(&posts), &aliases, "37.2", &HashMap::new()).is_empty());
        assert_eq!(
            catalogue(Some(&posts), &aliases, "37.2", &dict)[0].race,
            Some("BEAST")
        );
        posts.push(Post {
            author: "other".into(),
            kind: "retract".into(),
            body: id,
        });
        assert_eq!(catalogue(Some(&posts), &aliases, "37.2", &dict).len(), 1);
        posts[1].author = "author".into();
        assert!(catalogue(Some(&posts), &aliases, "37.2", &dict).is_empty());
    }
}
