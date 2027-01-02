use crate::{
    hero_advice::HeroContext,
    planner::{Focus, Role},
    recruit::{RecruitCard, TimewarpShop},
};
use std::collections::HashMap;
#[derive(Clone, Copy)]
struct Sample {
    avg: f64,
    games: u32,
    baseline: f64,
}
impl Sample {
    fn signal(&self) -> f64 {
        let n = f64::from(self.games);
        1.0 + (self.baseline - self.avg).clamp(-2., 2.) * n / (n + 500.)
    }
    fn label(&self, source: &str) -> String {
        tf!(
            "{source} · ср. {:.2} · n={}",
            "{source} · avg. {:.2} · n={}",
            self.avg,
            self.games
        )
    }
}
#[derive(Clone, Default)]
pub(crate) struct TimewarpStats {
    tc: Option<Sample>,
    mc: Option<Sample>,
}
impl TimewarpStats {
    pub(crate) fn community(avg: f64, games: u32) -> Self {
        Self {
            tc: Some(Sample {
                avg,
                games,
                baseline: 4.5,
            }),
            mc: None,
        }
    }
    pub(crate) fn add_manacost(&mut self, avg: f64, games: u32, baseline: f64) {
        self.mc = Some(Sample {
            avg,
            games,
            baseline,
        });
    }
    fn signal(&self) -> f64 {
        match (self.tc, self.mc) {
            (Some(tc), Some(mc)) => (tc.signal() + mc.signal()) / 2.,
            (Some(s), _) | (_, Some(s)) => s.signal(),
            _ => 0.,
        }
    }
    pub(crate) fn label(&self) -> String {
        match (self.tc, self.mc) {
            (Some(tc), Some(mc)) => format!("{} · {}", tc.label("TC"), mc.label("MC")),
            (Some(tc), _) => tc.label("TavernCompass"),
            (_, Some(mc)) => mc.label("Manacost"),
            _ => String::new(),
        }
    }
}
pub(crate) type TimewarpMeta = HashMap<String, TimewarpStats>;
pub(crate) struct Candidate<'a> {
    pub(crate) card: &'a RecruitCard,
    pub(crate) stats: Option<&'a TimewarpStats>,
    pub(crate) score: Option<f64>,
    pub(crate) reason: Vec<&'static str>,
}

pub(crate) fn candidates<'a>(
    shop: &'a TimewarpShop,
    meta: Option<&'a TimewarpMeta>,
    hero: Option<&HeroContext<'_>>,
    focus: &Focus,
) -> Vec<Candidate<'a>> {
    let hero = hero.filter(|_| !focus.active());
    let mut result: Vec<_> = shop
        .offers
        .iter()
        .map(|card| {
            let stats = meta.and_then(|m| m.get(card.card_id.as_deref()?));
            let mut score = stats.map(TimewarpStats::signal);
            let mut reason = vec![];
            if card
                .card_id
                .as_ref()
                .is_some_and(|id| focus.warp.contains(id))
            {
                *score.get_or_insert(0.35) += 1.2;
                reason.push(tr!("Выбор для сборки", "Build recommendation"));
            }
            if let Some(context) = &shop.context {
                let races: Vec<_> = card.race.iter().map(String::as_str).collect();
                let matches = context
                    .board
                    .iter()
                    .filter(|b| b.race.as_deref().is_some_and(|r| races.contains(&r)))
                    .count();
                let is_minion = card.attack.is_some() && card.health.is_some() && !card.spell;
                let mut role = focus.role(card);
                if role == Role::Other && races.iter().any(|r| focus.matches_race(r)) {
                    role = Role::Tribe;
                }
                if is_minion && role != Role::Other {
                    let (bonus, why) = match role {
                        Role::MissingCore | Role::Core => (2., tr!("Основа сборки", "Build core")),
                        Role::Support => (1.2, tr!("Поддержка сборки", "Build support")),
                        _ => (0.65, tr!("Раса сборки", "Build type")),
                    };
                    *score.get_or_insert(0.35) += bonus;
                    reason.push(why);
                }
                if is_minion && score.is_none() && context.board.len() < 7 && !focus.established {
                    let stats = card
                        .attack
                        .unwrap_or_default()
                        .max(0)
                        .saturating_add(card.health.unwrap_or_default().max(0));
                    if stats > 0 {
                        score = Some(0.15 + (f64::from(stats) / 40.0).min(0.5));
                        reason.push(tr!("Учтены только характеристики", "Stats only"));
                    }
                }
                if is_minion && let Some(triple) = card.triple_id {
                    let copies = context
                        .board
                        .iter()
                        .filter(|c| c.triple_id == Some(triple))
                        .count()
                        + context
                            .hand_triples
                            .iter()
                            .filter(|&&id| id == triple)
                            .count();
                    if copies >= 2 {
                        *score.get_or_insert(0.35) += 1.2;
                        reason.push(tr!("Возможен триплет", "Possible triple"));
                    }
                }
                if is_minion
                    && matches >= 2
                    && !focus.menagerie
                    && (!focus.active() || role != Role::Other)
                {
                    *score.get_or_insert(0.35) += 0.15 * matches.min(4) as f64;
                    reason.push(tr!("Совпадение расы со столом", "Board type match"));
                }
                if is_minion && let Some(hero) = hero {
                    let mut best = hero.minion_bonus(card, context);
                    for race in races {
                        let mut candidate = card.clone();
                        candidate.race = Some(race.into());
                        let adjustment = hero.minion_bonus(&candidate, context);
                        if adjustment.0 > best.0 {
                            best = adjustment;
                        }
                    }
                    if let Some(why) = best.1 {
                        *score.get_or_insert(0.35) += 0.4 * best.0;
                        reason.push(why);
                    }
                }
                // The catalogue confirms these spells grant a Вторая сила героя.
                // Only score narrow, verified synergies; never apply Tavern spell rules.
                if let Some(id) = card
                    .card_id
                    .as_deref()
                    .filter(|id| id.starts_with("BG34_HeroPowerSpell_"))
                {
                    reason.push(tr!("Вторая сила героя", "Second Hero Power"));
                    match id {
                        "BG34_HeroPowerSpell_016" => {
                            let murlocs = context
                                .board
                                .iter()
                                .filter(|c| c.race.as_deref() == Some("MURLOC"))
                                .count();
                            if murlocs >= 2 {
                                *score.get_or_insert(0.35) += 0.15 * murlocs.min(4) as f64;
                                reason.push(tr!("На столе есть мурлоки", "Murlocs on board"));
                            }
                            if let Some(hero) = hero {
                                let probe = RecruitCard {
                                    race: Some("MURLOC".into()),
                                    ..Default::default()
                                };
                                let (bonus, why) = hero.minion_bonus(&probe, context);
                                if let Some(why) = why {
                                    *score.get_or_insert(0.35) += 0.3 * bonus;
                                    reason.push(why);
                                }
                            }
                        }
                        "BG34_HeroPowerSpell_012" => {
                            let mut counts = HashMap::new();
                            for triple in context
                                .board
                                .iter()
                                .filter_map(|c| c.triple_id)
                                .chain(context.hand_triples.iter().copied())
                            {
                                *counts.entry(triple).or_insert(0u32) += 1;
                            }
                            if counts.values().any(|&n| n == 2) {
                                *score.get_or_insert(0.35) += 0.8;
                                reason.push(tr!(
                                    "Есть пара для «Трёх желаний»",
                                    "Pair for Three Wishes"
                                ));
                            }
                        }
                        "BG34_HeroPowerSpell_006"
                            if context.board.iter().any(|c| {
                                !c.combat.divine_shield && c.attack.unwrap_or_default() >= 8
                            }) =>
                        {
                            *score.get_or_insert(0.35) += 0.3;
                            reason.push(tr!(
                                "Хорошая цель для божественного щита",
                                "Good Divine Shield target"
                            ));
                        }
                        _ => {}
                    }
                }
            }
            Candidate {
                card,
                stats,
                score,
                reason,
            }
        })
        .collect();
    result.sort_by(|a, b| {
        b.score
            .unwrap_or(f64::NEG_INFINITY)
            .total_cmp(&a.score.unwrap_or(f64::NEG_INFINITY))
            .then_with(|| a.card.slot.cmp(&b.card.slot))
    });
    result
}

// Choose a feasible bundle, accounting for the opportunity cost of expensive cards.
// Scores are heuristic, not an estimate of win probability or card text effects.
pub(crate) fn best_bundle(candidates: &[Candidate<'_>], budget: Option<i32>) -> Vec<u32> {
    let Some(budget) = budget.filter(|n| *n >= 0) else {
        return vec![];
    };
    let known: Vec<_> = candidates
        .iter()
        .filter_map(|c| Some((c.card.slot, c.card.buy_cost.filter(|&n| n >= 0)?, c.score?)))
        .filter(|(_, cost, _)| *cost <= budget)
        .take(10)
        .collect();
    let mut best = (f64::NEG_INFINITY, 0, vec![]);
    for mask in 1usize..(1usize << known.len()) {
        let mut cost = 0i64;
        let mut score = 0.0;
        let mut slots = vec![];
        for (index, &(slot, price, value)) in known.iter().enumerate() {
            if mask & (1 << index) != 0 {
                cost += i64::from(price);
                score += value;
                slots.push(slot);
            }
        }
        if cost <= i64::from(budget) && (score > best.0 || (score == best.0 && cost > best.1)) {
            best = (score, cost, slots);
        }
    }
    best.2
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn independent_timewarp_scores_balance_without_pooling_games() {
        let mut s = TimewarpStats::community(4., 500);
        assert_eq!(s.signal(), 1.25);
        s.add_manacost(4.5, 500, 4.);
        assert_eq!(s.signal(), 1.);
        assert!(s.label().contains("TC") && s.label().contains("MC"));
    }

    #[test]
    fn active_guide_can_recommend_a_timewarp_spell_within_budget() {
        let shop = TimewarpShop {
            chronum: Some(2),
            visit: Some(1),
            context: None,
            offers: vec![RecruitCard {
                card_id: Some("S".into()),
                spell: true,
                slot: 1,
                buy_cost: Some(2),
                ..Default::default()
            }],
        };
        let mut focus = Focus::default();
        focus.warp.push("S".into());
        let ranked = candidates(&shop, None, None, &focus);
        assert_eq!(
            ranked[0].reason[0],
            tr!("Выбор для сборки", "Build recommendation")
        );
        assert_eq!(best_bundle(&ranked, Some(2)), [1]);
        assert!(best_bundle(&ranked, Some(1)).is_empty());
    }

    #[test]
    fn hero_and_board_change_timewarp_ranking_without_inventing_spell_effects() {
        use crate::{hero_stats::HeroStats, recruit::RecruitSnapshot};
        let stats: HeroStats = serde_json::from_value(json!({
            "hero_id":"HERO", "dbf_id":116920, "name_en":"Test hero",
            "hero_power":{"id":"TB_BaconShop_HP_015"}
        }))
        .unwrap();
        let lobby = Default::default();
        let hero = HeroContext {
            stats: &stats,
            detail: None,
            power_id: Some("TB_BaconShop_HP_015"),
            lobby: &lobby,
        };
        let card = |slot, id: &str, race: &str| RecruitCard {
            slot,
            card_id: Some(id.into()),
            race: Some(race.into()),
            attack: Some(5),
            health: Some(5),
            buy_cost: Some(1),
            ..Default::default()
        };
        let mech = card(2, "MECH", "MECHANICAL");
        let murloc = card(1, "MURLOC", "MURLOC");
        let shop = TimewarpShop {
            chronum: Some(1),
            visit: Some(1),
            offers: vec![
                murloc.clone(),
                mech.clone(),
                RecruitCard {
                    slot: 3,
                    card_id: Some("UNKNOWN_SPELL".into()),
                    spell: true,
                    buy_cost: Some(1),
                    ..Default::default()
                },
            ],
            context: Some(RecruitSnapshot {
                turn: 6,
                tier: Some(3),
                gold: Some(1),
                effective_health: None,
                upgrade: None,
                roll_cost: None,
                hero_power: None,
                board: vec![mech.clone(), mech],
                shop: vec![],
                excavation_ready: false,
                actions: Default::default(),
                hand_triples: vec![],
            }),
        };
        let ranked = candidates(&shop, None, Some(&hero), &Focus::default());
        assert_eq!(ranked[0].card.slot, 2);
        assert!(ranked[0].reason.contains(&"Синергия с силой героя"));
        assert!(ranked[0].reason.contains(&"Совпадение расы со столом"));
        assert!(
            ranked
                .iter()
                .find(|c| c.card.slot == 3)
                .unwrap()
                .score
                .is_none()
        );
        assert_eq!(best_bundle(&ranked, shop.chronum), vec![2]);
        let mut shop = shop;
        shop.context.as_mut().unwrap().board = vec![murloc; 3];
        let plan = crate::planner::evaluate_offers(
            shop.context.as_ref().unwrap(),
            &[],
            None,
            Some(&shop.offers),
            |_| true,
            |_| "",
        );
        assert!(plan.pinned.is_none() && plan.position.is_none() && plan.pivot.is_none());
        let ranked = candidates(&shop, None, Some(&hero), &plan.focus);
        assert_eq!(best_bundle(&ranked, Some(2)), vec![1]);
        let other = ranked.iter().find(|c| c.card.slot == 2).unwrap();
        assert!(other.score.is_none() && !other.reason.contains(&"Синергия с силой героя"));
    }

    #[test]
    fn picks_affordable_bundle_and_ignores_unpriced_or_unknown_offers() {
        let cards: Vec<_> = [Some(2), Some(1), Some(1), Some(1), None]
            .into_iter()
            .enumerate()
            .map(|(i, cost)| RecruitCard {
                slot: i as u32 + 1,
                buy_cost: cost,
                ..Default::default()
            })
            .collect();
        let c: Vec<_> = cards
            .iter()
            .zip([Some(1.7), Some(1.2), Some(1.1), None, Some(9.0)])
            .map(|(card, score)| Candidate {
                card,
                stats: None,
                score,
                reason: vec![],
            })
            .collect();
        assert_eq!(best_bundle(&c, Some(2)), vec![2, 3]);
        assert_eq!(best_bundle(&c, Some(1)), vec![2]);
        assert!(best_bundle(&c, None).is_empty());
    }
}
