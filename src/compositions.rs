use crate::{hero_advice::HeroContext, stats_http::LivePatch};
use std::{collections::BTreeMap, sync::Arc};
use time::OffsetDateTime;

#[derive(Clone)]
pub(crate) struct Build {
    pub(crate) guide: Option<crate::tavern_compass::guides::Info>,
    pub(crate) description: Option<String>,
    pub(crate) card_ids: BTreeMap<String, String>,
    pub(crate) title: String,
    pub(crate) tier: Option<String>,
    pub(crate) difficulty: Option<String>,
    pub(crate) race: Option<&'static str>,
    pub(crate) core: Vec<String>,
    pub(crate) synergy: Vec<String>,
    pub(crate) commit: Vec<String>,
}

impl Build {
    pub(crate) fn id(&self, name: &str) -> Option<&str> {
        self.card_ids.get(name).map(String::as_str)
    }
    pub(crate) fn matches_card(&self, key: &str, id: Option<&str>, name: &str) -> bool {
        match (self.id(key), id) {
            (Some(expected), Some(actual)) => {
                actual == expected
                    || actual.strip_suffix("_G") == Some(expected)
                    || (actual.starts_with("TB_BaconUps_") && key.eq_ignore_ascii_case(name))
            }
            _ => key.eq_ignore_ascii_case(name),
        }
    }
    pub(crate) fn has_core(&self, id: Option<&str>, name: &str) -> bool {
        self.core.iter().any(|key| self.matches_card(key, id, name))
    }
    pub(crate) fn has_race(&self, race: &str) -> bool {
        self.race == Some(race) || self.guide.as_ref().is_some_and(|g| g.races.contains(&race))
    }
    pub(crate) fn allowed(&self, lobby: &BTreeMap<String, bool>) -> bool {
        self.guide
            .as_ref()
            .is_none_or(|g| g.races.iter().all(|&r| lobby.get(r) != Some(&false)))
            && self.race.is_none_or(|race| lobby.get(race) != Some(&false))
    }
}

pub(crate) fn ranked_builds<'a>(
    rows: &'a [Build],
    lobby: Option<&BTreeMap<String, bool>>,
    hero: Option<&HeroContext<'_>>,
) -> Vec<&'a Build> {
    let mut visible: Vec<_> = rows
        .iter()
        .filter(|build| lobby.is_none_or(|races| build.allowed(races)))
        .collect();
    if let Some(hero) = hero {
        let score = |build: &Build| {
            (6 - tier_rank(build.tier.as_deref())) as f64 * 0.65 + hero.build_bonus(build)
        };
        visible.sort_by(|a, b| {
            hero.power_fit(b)
                .is_some()
                .cmp(&hero.power_fit(a).is_some())
                .then_with(|| score(b).total_cmp(&score(a)))
                .then_with(|| tier_rank(a.tier.as_deref()).cmp(&tier_rank(b.tier.as_deref())))
                .then_with(|| a.title.cmp(&b.title))
        });
    }
    visible
}

pub(crate) struct Builds {
    pub(crate) rows: Vec<Build>,
    pub(crate) fetched_at: OffsetDateTime,
    pub(crate) patch: LivePatch,
}

#[derive(Default)]
pub(crate) struct BuildsFeed {
    compass: Option<Arc<Builds>>,
    manacost: Option<Arc<Builds>>,
    pub(crate) snapshot: Option<Arc<Builds>>,
    pub(crate) failure: Option<String>,
}
impl BuildsFeed {
    pub(crate) fn update(
        &mut self,
        compass: Option<Arc<Builds>>,
        manacost: Option<Arc<Builds>>,
    ) -> bool {
        let manacost = manacost.filter(|mc| compass.as_ref().is_none_or(|tc| tc.patch == mc.patch));
        let ptr = |input: &Option<Arc<Builds>>| input.as_ref().map(Arc::as_ptr);
        if ptr(&self.compass) == ptr(&compass) && ptr(&self.manacost) == ptr(&manacost) {
            return false;
        }
        self.snapshot = compass.as_ref().or(manacost.as_ref()).map(|base| {
            let rows = combine(
                compass.as_ref().map_or(&[], |c| c.rows.as_slice()),
                manacost.as_ref().map_or(&[], |m| m.rows.as_slice()),
            );
            Arc::new(Builds {
                rows,
                patch: base.patch.clone(),
                fetched_at: OffsetDateTime::now_utc(),
            })
        });
        self.compass = compass;
        self.manacost = manacost;
        true
    }

    #[cfg(test)]
    pub(crate) fn sample(rows: Vec<Build>) -> Self {
        Self {
            snapshot: Some(Arc::new(Builds {
                rows,
                fetched_at: OffsetDateTime::UNIX_EPOCH,
                patch: LivePatch {
                    period_start: 0,
                    patch_version: "test".into(),
                },
            })),
            ..Default::default()
        }
    }
    pub(crate) fn snapshot(&self) -> Option<&Builds> {
        self.snapshot.as_deref()
    }

    pub(crate) fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    pub(crate) fn status(&self) -> &str {
        if self.manacost.is_some() {
            if self.compass.as_ref().is_some_and(|c| !c.rows.is_empty()) {
                "TavernCompass + Manacost"
            } else {
                "Manacost"
            }
        } else if self.failure.is_some() && self.snapshot.is_some() {
            tr!(
                "Не удалось обновить сборки. Показаны последние проверенные данные.",
                "Could not update builds. Showing the last verified data."
            )
        } else if self.failure.is_some() {
            tr!(
                "Сборки недоступны. Не удалось проверить источник или патч.",
                "Builds unavailable. Could not verify the source or patch."
            )
        } else if self.snapshot().is_some() {
            tr!("Сборки от TavernCompass", "Builds from TavernCompass")
        } else {
            tr!("Нет данных о сборках", "No build data")
        }
    }
}

pub(crate) const TIERS: [&str; 5] = ["S", "A", "B", "C", "D"];

pub(crate) fn grade(tier: &str) -> Option<&'static str> {
    match tier {
        "S" | "T0" => Some("S"),
        "A" | "T1" => Some("A"),
        "B" | "T2" => Some("B"),
        "C" | "T3" => Some("C"),
        "D" | "T4" | "F" => Some("D"),
        _ => None,
    }
}

pub(crate) fn tier_rank(tier: Option<&str>) -> usize {
    TIERS
        .iter()
        .position(|&candidate| Some(candidate) == tier)
        .unwrap_or(6)
}

fn combined_tier(a: Option<&'static str>, b: Option<&'static str>) -> Option<String> {
    // Each source has one vote. Round half steps toward the weaker grade.
    match (a, b) {
        (Some(_), Some(_)) => Some(TIERS[(tier_rank(a) + tier_rank(b)).div_ceil(2)].into()),
        _ => a.or(b).map(str::to_owned),
    }
}

struct Signature<'a> {
    manacost: Option<&'a crate::manacost::Rating>,
    races: Vec<&'static str>,
    core: Vec<&'a str>,
    support: Vec<&'a str>,
}

impl<'a> Signature<'a> {
    fn new(b: &'a Build) -> Self {
        let mut races = b
            .guide
            .as_ref()
            .map(|g| g.races.clone())
            .unwrap_or_default();
        races.extend(b.race);
        races.sort_unstable();
        races.dedup();
        let ids = |names: &[String]| {
            let mut ids: Vec<_> = names.iter().filter_map(|n| b.id(n)).collect();
            ids.sort_unstable();
            ids.dedup();
            ids
        };
        Self {
            manacost: b.guide.as_ref().and_then(|g| g.manacost.as_ref()),
            races,
            core: ids(&b.core),
            support: ids(&b.synergy),
        }
    }

    fn coverage(&self, other: &Self) -> usize {
        self.core
            .iter()
            .filter(|id| other.core.contains(id) || other.support.contains(id))
            .count()
    }

    fn score(&self, other: &Self) -> Option<(bool, bool, usize, usize)> {
        // Evaluate the same pair in both directions, with the guide on the left.
        if self.manacost.is_some() && other.manacost.is_none() {
            return other.score(self);
        }
        if self.core.len().min(other.core.len()) < 2 {
            return None;
        }
        let common = self
            .core
            .iter()
            .filter(|id| other.core.contains(id))
            .count();
        let left = self.coverage(other);
        let right = other.coverage(self);
        let same_races = self.races == other.races;
        if let Some(mc) = other.manacost {
            if !mc.required.iter().all(|r| self.races.contains(r)) {
                return None;
            }
            if let Some(keys) = mc.anchors {
                // A general archetype can match a more specific guide. A single
                // key (Living Azerite) also needs the rest of the current core.
                if !keys.iter().all(|id| self.core.contains(id))
                    || (keys.len() == 1 && (right != other.core.len() || right < 3))
                {
                    return None;
                }
                return Some((self.core == other.core, same_races, common, right));
            }
        }
        // One off-tribe card can be optional in the guide. Never relax a
        // declared requirement or transfer a rating on a weak overlap.
        if !same_races
            && !(common >= 3
                && other.races.len() == self.races.len() + 1
                && self.races.iter().all(|r| other.races.contains(r))
                && other.manacost.is_some())
        {
            return None;
        }
        let core_match = common >= 2 && common * 2 >= self.core.len().max(other.core.len());
        let support_match =
            common >= 1 && left * 5 >= self.core.len() * 3 && right * 5 >= other.core.len() * 3;
        (core_match || support_match).then_some((
            self.core == other.core,
            same_races,
            common,
            left * 100 / self.core.len() + right * 100 / other.core.len(),
        ))
    }
}

fn distinct(rows: &[Build]) -> Vec<(&Build, Signature<'_>)> {
    let mut cores = std::collections::HashSet::new();
    let mut boards = std::collections::HashSet::new();
    let mut candidates: Vec<_> = rows.iter().enumerate().collect();
    // Prefer a credited guide, then the fuller core, regardless of feed order.
    candidates.sort_by_key(|(_, b)| {
        std::cmp::Reverse((
            b.guide.as_ref().is_some_and(|g| g.credit.is_some()),
            b.core.len(),
            b.tier.is_some(),
        ))
    });
    let mut kept = Vec::new();
    for (index, b) in candidates {
        let sig = Signature::new(b);
        if sig.core.len() >= 2 && !cores.insert((sig.races.clone(), sig.core.clone())) {
            continue;
        }
        if let Some(guide) = &b.guide
            && guide.lineup.len() >= 5
            && let Some(mut ids) = guide
                .lineup
                .iter()
                .map(|name| b.id(name))
                .collect::<Option<Vec<_>>>()
        {
            // Board order can differ. Keep copy counts, unlike a set of core IDs.
            ids.sort_unstable();
            if !boards.insert((sig.races.clone(), ids)) {
                continue;
            }
        }
        kept.push((index, (b, sig)));
    }
    kept.sort_by_key(|(index, _)| *index);
    kept.into_iter().map(|(_, row)| row).collect()
}

fn best(sig: &Signature<'_>, candidates: &[(&Build, Signature<'_>)]) -> Option<usize> {
    let mut matches: Vec<_> = candidates
        .iter()
        .enumerate()
        .filter_map(|(i, (_, other))| Some((sig.score(other)?, i)))
        .collect();
    matches.sort_unstable_by(|a, b| b.cmp(a));
    let &(score, i) = matches.first()?;
    (matches.get(1).is_none_or(|m| m.0 != score)).then_some(i)
}

fn enrich(tc: &mut Build, mc: &Build) {
    let (Some(info), Some(extra)) = (&mut tc.guide, &mc.guide) else {
        return;
    };
    info.manacost.clone_from(&extra.manacost);
    tc.tier = combined_tier(info.compass_tier, mc.tier.as_deref().and_then(grade));
    tc.difficulty.clone_from(&mc.difficulty);
    // Keep the rated core, guide text and pinned title intact.
    let mut append = |cards: &[String], target: &mut Vec<String>| {
        for name in cards {
            if let Some(id) = mc.id(name)
                && !tc.core.contains(name)
                && !target.contains(name)
                && tc.card_ids.get(name).is_none_or(|known| known == id)
            {
                target.push(name.clone());
                tc.card_ids.insert(name.clone(), id.to_owned());
            }
        }
    };
    append(&mc.core, &mut tc.synergy);
    append(&mc.synergy, &mut tc.synergy);
    append(&extra.warp, &mut info.warp);
}

fn combine(compass: &[Build], manacost: &[Build]) -> Vec<Build> {
    let tc = distinct(compass);
    let mc = distinct(manacost);
    let mut rows: Vec<_> = tc
        .iter()
        .map(|(b, _)| {
            let mut row = (*b).clone();
            if let Some(info) = &mut row.guide {
                info.compass_tier = row.tier.as_deref().and_then(grade);
            }
            row
        })
        .collect();
    for (i, (build, sig)) in mc.iter().enumerate() {
        // Only merge mutual, unambiguous matches. Never match against an enriched row.
        if let Some(j) = best(sig, &tc)
            && best(&tc[j].1, &mc) == Some(i)
        {
            enrich(&mut rows[j], build);
        } else {
            rows.push((*build).clone());
        }
    }
    rows.sort_by_key(|b| tier_rank(b.tier.as_deref()));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tavern_compass::guides::Info;

    fn build(title: &str, ids: &[&str], tier: &str) -> Build {
        Build {
            title: title.into(),
            guide: Some(Info::default()),
            description: None,
            race: Some("BEAST"),
            difficulty: None,
            tier: grade(tier).map(str::to_owned),
            core: ids.iter().map(|id| id.to_string()).collect(),
            card_ids: ids
                .iter()
                .map(|id| (id.to_string(), id.to_string()))
                .collect(),
            commit: vec![],
            synergy: vec![],
        }
    }

    #[test]
    fn both_sources_have_equal_weight_and_missing_grades_are_not_votes() {
        assert_eq!(
            ["T0", "T1", "T2", "T3", "T4"].map(|s| grade(s).unwrap()),
            TIERS
        );
        assert_eq!(grade("F"), Some("D"));
        assert_eq!(grade("T5"), None);
        for (a, b, expected) in [
            ("S", "D", "B"),
            ("B", "A", "B"),
            ("C", "D", "D"),
            ("", "S", "S"),
            ("", "", ""),
        ] {
            assert_eq!(
                combined_tier(grade(a), grade(b)).as_deref(),
                grade(expected)
            );
            assert_eq!(
                combined_tier(grade(b), grade(a)).as_deref(),
                grade(expected)
            );
        }
    }

    #[test]
    fn one_entry_per_core_preserves_guide_and_merges_support_by_id() {
        let mut guide = build("Guide", &["x", "y", "z"], "T1");
        guide.guide.as_mut().unwrap().credit = Some("Author".into());
        let duplicate = build("Another title", &["z", "x", "y"], "A");
        let mut extra = build("Variant", &["y", "x", "w"], "C");
        extra.synergy.push("w".into());
        let solo = build("Solo", &["a", "b"], "S");
        let rows = combine(&[guide, duplicate], &[extra, solo]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title, "Solo");
        let b = &rows[1];
        assert_eq!(b.title, "Guide");
        assert_eq!(b.tier.as_deref(), Some("B"));
        assert_eq!(b.core, ["x", "y", "z"]);
        assert_eq!(b.synergy, ["w"]);
        assert_eq!(b.id("w"), Some("w"));
        let info = b.guide.as_ref().unwrap();
        assert_eq!(info.credit.as_deref(), Some("Author"));
        assert_eq!(info.compass_tier, Some("A"));
    }

    #[test]
    fn identical_final_boards_keep_the_full_guide_but_copy_counts_matter() {
        let mut a = build("Example", &["x", "y"], "");
        let mut b = build("Complete", &["x", "y", "z"], "S");
        a.guide.as_mut().unwrap().lineup = ["x", "x", "x", "y", "y"].map(String::from).into();
        b.guide.as_mut().unwrap().lineup = ["y", "x", "x", "y", "x"].map(String::from).into();
        let rows = combine(&[a.clone(), b.clone()], &[]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Complete");
        b.guide.as_mut().unwrap().lineup[4] = "z".into();
        assert_eq!(combine(&[a, b], &[]).len(), 2);
    }

    #[test]
    fn ambiguous_overlap_and_distinct_lobby_requirements_keep_separate_rows() {
        let a = build("A", &["x", "y", "a"], "S");
        let b = build("B", &["x", "y", "b"], "D");
        let mut c = build("C", &["x", "y", "c"], "B");
        assert_eq!(combine(&[a.clone(), b.clone()], &[c.clone()]).len(), 3);
        assert_eq!(combine(&[c.clone()], &[a.clone(), b]).len(), 3);
        c.guide.as_mut().unwrap().races.push("PIRATE");
        assert_eq!(combine(&[a], &[c]).len(), 2);
    }

    fn with_stats(mut row: Build, anchors: Option<&'static [&'static str]>) -> Build {
        row.guide.as_mut().unwrap().manacost = Some(crate::manacost::Rating {
            title: row.title.clone(),
            tier: row.tier.as_deref().and_then(grade),
            average: 4.5,
            games: 150,
            day: OffsetDateTime::UNIX_EPOCH.date(),
            required: row.race.into_iter().collect(),
            anchors,
        });
        row
    }

    #[test]
    fn overflow_can_drop_one_inferred_tribe_but_never_a_required_one() {
        let mut tc = build(
            "Skeleton",
            &["crasher", "titus", "scaretaker", "reborn"],
            "",
        );
        tc.race = Some("UNDEAD");
        let mut row = build(
            "Overflow",
            &["crasher", "titus", "scaretaker", "ghoul", "macaw"],
            "A",
        );
        row.race = Some("UNDEAD");
        row.guide.as_mut().unwrap().races = vec!["UNDEAD", "BEAST"];
        let mut mc = with_stats(row, None);
        let rows = combine(std::slice::from_ref(&tc), std::slice::from_ref(&mc));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].tier.as_deref(), Some("A"));
        assert!(rows[0].synergy.contains(&"macaw".into()));
        assert!(rows[0].allowed(&[("BEAST".into(), false)].into()));
        mc.guide
            .as_mut()
            .unwrap()
            .manacost
            .as_mut()
            .unwrap()
            .required
            .push("BEAST");
        assert_eq!(combine(&[tc], &[mc]).len(), 2);
    }

    #[test]
    fn broader_archetypes_need_defining_cards_and_a_unique_guide() {
        let mut tc = build("Scholar", &["azerite", "spell", "scholar"], "");
        tc.guide.as_mut().unwrap().races.push("MURLOC");
        let mc = with_stats(
            build("Azerite", &["azerite", "brann", "balinda"], "C"),
            Some(&["azerite"]),
        );
        assert_eq!(
            combine(std::slice::from_ref(&tc), std::slice::from_ref(&mc)).len(),
            2
        );
        tc.synergy = vec!["brann".into(), "balinda".into()];
        tc.card_ids.extend(mc.card_ids.clone());
        assert_eq!(
            combine(std::slice::from_ref(&tc), std::slice::from_ref(&mc)).len(),
            1
        );
        let mut other = tc.clone();
        other.core[1] = "other".into();
        other.card_ids.insert("other".into(), "other".into());
        assert_eq!(combine(&[tc, other], &[mc]).len(), 3);
        let hand = build("Hand", &["brann", "support", "drakkari"], "");
        let apm = with_stats(
            build("APM", &["brann", "support", "gardener"], "B"),
            Some(&["gardener", "support"]),
        );
        assert_eq!(combine(&[hand], &[apm]).len(), 2);
    }

    #[test]
    fn a_pin_follows_the_manacost_build_when_a_guide_arrives_or_leaves() {
        let tc = BuildsFeed::sample(vec![build("Guide", &["x", "y"], "A")]).snapshot;
        let row = with_stats(build("Other", &["x", "y"], "C"), None);
        let mc = BuildsFeed::sample(vec![row]).snapshot;
        let mut feed = BuildsFeed::default();
        feed.update(tc, mc.clone());
        let mut pin = crate::planner::BuildPin::default();
        pin.toggle("Other".into(), Some(8));
        pin.refresh_catalogue(mc.as_deref(), feed.snapshot());
        assert_eq!(pin.title(), Some("Guide"));
        assert_eq!(pin.pending_title(), None);
        pin.refresh_catalogue(feed.snapshot(), mc.as_deref());
        assert_eq!(pin.title(), Some("Other"));
    }

    #[test]
    fn refresh_keeps_inputs_immutable_and_drops_expired_or_mismatched_sources() {
        let tc = BuildsFeed::sample(vec![build("Guide", &["x", "y"], "S")]).snapshot;
        let mut mc = BuildsFeed::sample(vec![build("Other", &["x", "y"], "D")]).snapshot;
        let mut feed = BuildsFeed::default();
        feed.update(tc.clone(), mc.clone());
        let snapshot = feed.snapshot.clone().unwrap();
        assert_eq!(snapshot.rows[0].tier.as_deref(), Some("B"));
        feed.update(tc.clone(), mc.clone());
        assert!(Arc::ptr_eq(&snapshot, feed.snapshot.as_ref().unwrap()));
        feed.update(None, mc.clone());
        assert_eq!(feed.snapshot().unwrap().rows[0].tier.as_deref(), Some("D"));
        feed.update(tc.clone(), None);
        assert_eq!(feed.snapshot().unwrap().rows[0].tier.as_deref(), Some("S"));
        Arc::get_mut(mc.as_mut().unwrap())
            .unwrap()
            .patch
            .period_start = 100;
        feed.update(tc, mc);
        assert_eq!(feed.snapshot().unwrap().rows[0].tier.as_deref(), Some("S"));
        feed.update(None, None);
        assert!(feed.snapshot().is_none());
    }
}
