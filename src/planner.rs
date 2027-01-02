//! Match-local hints. A suggested pivot never changes the player's pin.
pub(crate) mod counter;
mod direction;
mod menagerie;
mod strategy;
mod summons;
use crate::{
    compositions::Build,
    recruit::{RecruitCard, RecruitSnapshot},
};
pub(crate) use direction::is_engine;
pub(crate) use strategy::Outlook;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Board,
    Substitute,
    Hand,
    Shop(u32),
    Missing,
}
impl State {
    pub(crate) fn label(self) -> String {
        match self {
            Self::Board => tr!("На столе", "On board").into(),
            Self::Substitute => tr!("Замена", "Substitute").into(),
            Self::Hand => tr!("В руке", "In hand").into(),
            Self::Shop(n) => tf!("Лавка №{n}", "Shop #{n}"),
            Self::Missing => tr!("Ищем", "Looking").into(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Piece {
    pub name: String,
    pub id: Option<String>,
    pub state: State,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Progress {
    // A temporary replacement can be on the board while the real card is in hand.
    pub held_behind_substitute: usize,
    pub title: String,
    pub pieces: Vec<Piece>,
}
impl Progress {
    pub fn count(&self) -> usize {
        self.pieces
            .iter()
            .filter(|p| matches!(p.state, State::Board | State::Substitute))
            .count()
    }
    pub fn complete(&self) -> bool {
        !self.pieces.is_empty() && self.count() == self.pieces.len()
    }

    // Possession is distinct from board readiness, which allows substitutes.
    pub fn owned(&self) -> usize {
        self.held_behind_substitute
            + self
                .pieces
                .iter()
                .filter(|p| matches!(p.state, State::Board | State::Hand))
                .count()
    }
    pub fn summary(&self) -> String {
        let owned = self.owned();
        let total = self.pieces.len();
        let title = crate::i18n::build(&self.title);
        if total == 0 {
            return title.to_string();
        }
        tf!(
            "Ядро {owned}/{total}  ·  {title}",
            "Core {owned}/{total}  ·  {title}"
        )
    }
    pub fn ribbon_detail(&self) -> String {
        let mut line = self.target();
        if self
            .pieces
            .iter()
            .any(|p| matches!(p.state, State::Shop(_) | State::Missing))
        {
            let count = |s| self.pieces.iter().filter(|p| p.state == s).count();
            let hand = count(State::Hand) + self.held_behind_substitute;
            let subs = count(State::Substitute);
            if hand > 0 {
                line.push_str(&tf!("   /   {hand} в руке", "   /   {hand} in hand"));
            }
            if subs > 0 {
                line.push_str(&tf!("   /   Замены: {subs}", "   /   Substitutes: {subs}"));
            }
        }
        line
    }
    pub fn shop_target(&self, shown: &[u32]) -> Option<String> {
        let mut offers: Vec<_> = self
            .pieces
            .iter()
            .filter_map(|p| match p.state {
                State::Shop(slot) if !shown.contains(&slot) => Some((slot, &p.name)),
                _ => None,
            })
            .collect();
        (!offers.is_empty()).then(|| {
            offers.sort_by_key(|(slot, _)| *slot);
            let cards = offers
                .into_iter()
                .map(|(slot, name)| {
                    let name = crate::i18n::name(name);
                    tf!("№{slot} · {name}", "#{slot} · {name}")
                })
                .collect::<Vec<_>>()
                .join("   /   ");
            tf!("В магазине {cards}", "Shop {cards}")
        })
    }
    pub fn target(&self) -> String {
        if self.pieces.is_empty() {
            return tr!("Нет данных об основе", "Core unavailable").into();
        }
        if let Some(offers) = self.shop_target(&[]) {
            offers
        } else if let Some(p) = self.pieces.iter().find(|p| p.state == State::Missing) {
            tf!(
                "Ищем  ·  {}",
                "Looking for  ·  {}",
                crate::i18n::name(&p.name)
            )
        } else {
            if let Some(p) = self.pieces.iter().find(|p| p.state == State::Hand) {
                return tf!("В руке · {}", "In hand · {}", crate::i18n::name(&p.name));
            }
            if self.pieces.iter().any(|p| p.state == State::Substitute) {
                return tr!(
                    "Основа на столе с заменой",
                    "Core on board with a substitute"
                )
                .into();
            }
            tr!("Основа собрана", "Core complete").into()
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Tip {
    pub from: u32,
    pub to: u32,
    pub count: u32,
    pub stats: Option<(i32, i32)>,
    pub reason: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pivot {
    pub title: String,
    pub reason: String,
}
/// A build chosen between matches belongs to the next playable match.
/// Ignore intermediate match IDs during log replay.
#[derive(Default)]
pub(crate) struct BuildPin {
    title: Option<String>,
    assigned: Option<u64>,
}
impl BuildPin {
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }
    pub fn pending_title(&self) -> Option<&str> {
        self.title().filter(|_| self.assigned.is_none())
    }
    pub fn toggle(&mut self, title: String, active: Option<u64>) {
        if self.title() == Some(&title) {
            *self = Self::default();
        } else {
            self.title = Some(title);
            self.assigned = active;
        }
    }
    pub fn refresh_catalogue(
        &mut self,
        old: Option<&crate::compositions::Builds>,
        new: Option<&crate::compositions::Builds>,
    ) {
        let (Some(title), Some(old), Some(new)) = (self.title(), old, new) else {
            return;
        };
        if old.patch != new.patch || new.rows.iter().any(|b| b.title == title) {
            return;
        }
        // When a source joins or leaves, the same build can switch display titles.
        let Some(mc) = old
            .rows
            .iter()
            .find(|b| b.title == title)
            .and_then(|b| b.guide.as_ref()?.manacost.as_ref())
        else {
            return;
        };
        if let Some(b) = new.rows.iter().find(|b| {
            b.guide
                .as_ref()
                .and_then(|g| g.manacost.as_ref())
                .is_some_and(|other| other.title == mc.title)
        }) {
            self.title = Some(b.title.clone());
        }
    }
    pub fn sync(&mut self, match_id: u64, active: bool) {
        if self.assigned.is_some_and(|id| id != match_id) {
            *self = Self::default();
        }
        if self.title.is_some() && active {
            self.assigned = Some(match_id);
        }
    }
}
/// Evidence for staying on a build comes from the board or an explicit pin.
/// Shop offers and the hero-aware order may inform a pivot, never this choice.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Role {
    #[default]
    Other,
    Tribe,
    Support,
    Core,
    MissingCore,
}

#[derive(Default, Debug)]
pub(crate) struct Focus {
    pub outlook: Option<Outlook>,
    pub title: Option<String>,
    race: Option<String>,
    roles: std::collections::BTreeMap<String, Role>,
    pub(crate) warp: Vec<String>,
    other_races: Vec<&'static str>,
    pub established: bool,
    pub menagerie: bool,
    pub direction_title: Option<String>,
    pub counter: Option<counter::Counter>,
    pinned: std::collections::BTreeSet<u32>,
    protected: std::collections::BTreeSet<u32>,
    spent_battlecries: std::collections::BTreeSet<u32>,
}
impl Focus {
    pub fn consider_sale(&mut self, card: &RecruitCard, pinned: bool, text: Option<&str>) {
        // A spent, single-use battlecry is safer to replace than a persistent engine.
        let text = text.map(str::trim);
        if pinned {
            self.pinned.insert(card.entity_id);
        } else if direction::is_engine(card) || text.is_none() {
            self.protected.insert(card.entity_id);
        } else if let Some(effect) = text.filter(|t| !t.is_empty()) {
            if effect.starts_with("Battlecry:")
                && ![
                    "Whenever",
                    "After ",
                    "At the ",
                    "Rally:",
                    "Mission:",
                    "Magnetic",
                    "Deathrattle:",
                    "Start of Combat:",
                    "Activate (",
                    "When you sell",
                ]
                .iter()
                .any(|part| effect.contains(part))
            {
                self.spent_battlecries.insert(card.entity_id);
            } else {
                self.protected.insert(card.entity_id);
            }
        }
    }
    pub fn protected_effect(&self, c: &RecruitCard) -> bool {
        self.protected.contains(&c.entity_id)
    }
    pub fn pinned(&self, c: &RecruitCard) -> bool {
        self.pinned.contains(&c.entity_id)
    }
    pub fn reserved(&self, c: &RecruitCard) -> bool {
        self.pinned(c) || self.role(c) != Role::Other
    }
    pub fn spent(&self, c: &RecruitCard) -> bool {
        self.spent_battlecries.contains(&c.entity_id)
    }
    pub fn active(&self) -> bool {
        self.title.is_some()
    }
    pub fn spell_target<'a>(
        &self,
        s: &'a RecruitSnapshot,
        spell: &RecruitCard,
    ) -> Option<&'a RecruitCard> {
        if self.menagerie
            && matches!(
                spell.card_id.as_deref()?,
                "BG28_814"
                    | "BG28_897"
                    | "EBG_Spell_014"
                    | "BG36_624"
                    | "BG35_952"
                    | "BG28_885"
                    | "BG32_815"
                    | "BG36_883"
            )
        {
            menagerie::gatekeeper(s)
        } else {
            None
        }
    }
    pub fn counters_enemy(&self, c: &RecruitCard) -> bool {
        self.counter.as_ref().is_some_and(|tech| tech.matches(c))
    }
    pub fn role(&self, card: &RecruitCard) -> Role {
        if let Some(role) = card.card_id.as_ref().and_then(|id| self.roles.get(id)) {
            return *role;
        }
        if card
            .race
            .as_deref()
            .is_some_and(|race| self.matches_race(race))
        {
            Role::Tribe
        } else {
            Role::Other
        }
    }
    pub fn competition<'a>(
        &self,
        turn: u32,
        seen: impl Iterator<Item = &'a crate::recruit::OpponentBoard>,
    ) -> Option<String> {
        let race = self
            .race
            .as_deref()
            .filter(|r| crate::tribes::name(r).is_some())?;
        // RecruitLog::opponents supplies the last sighting only, once per player.
        let mut recent = 0;
        let mut matching = 0;
        for o in seen.filter(|o| (1..=3).contains(&turn.saturating_sub(o.turn))) {
            let known = o
                .cards
                .iter()
                .filter_map(|c| c.race.as_deref())
                .filter(|r| crate::tribes::name(r).is_some())
                .collect::<Vec<_>>();
            if known.len() < 3 {
                continue;
            }
            recent += 1;
            if known.iter().filter(|&&r| r == race).count() >= 3 {
                matching += 1;
            }
        }
        (recent > 0).then(|| {
            tf!(
                "{} · 3+ на столе у {matching} из {recent} соперников за 3 хода",
                "{} · 3+ on {matching} of {recent} opposing boards in 3 turns",
                crate::hud::tribe(race)
            )
        })
    }

    pub fn matches_race(&self, race: &str) -> bool {
        self.race.as_deref() == Some(race) || self.other_races.contains(&race)
    }

    fn on_board<'a>(
        board: &'a [RecruitCard],
        offers: &'a [RecruitCard],
        hand: &'a [RecruitCard],
        build: Option<&Build>,
        ambiguous: bool,
        name: impl Fn(&'a RecruitCard) -> &'a str,
    ) -> Self {
        let mut counts = std::collections::BTreeMap::new();
        for card in board.iter().filter(|c| !c.spell) {
            if let Some(race) = card
                .race
                .as_deref()
                .filter(|r| crate::tribes::TRIBES.iter().any(|(k, _)| k == r))
            {
                *counts.entry(race).or_insert(0usize) += 1;
            }
        }
        let dominant = counts.iter().find_map(|(&race, &n)| {
            (n >= 3 && counts.iter().all(|(&other, &m)| other == race || m < n)).then_some(race)
        });
        let Some(b) = build else {
            let title = dominant
                .map(|race| crate::hud::tribe(race).to_string())
                .or_else(|| ambiguous.then(|| tr!("Несколько сборок", "Multiple builds").into()));
            return Self {
                established: dominant.is_some(),
                title,
                race: dominant.map(str::to_owned),
                ..Default::default()
            };
        };
        let mut roles = std::collections::BTreeMap::new();
        let matches =
            |key: &str, c: &'a RecruitCard| b.matches_card(key, c.card_id.as_deref(), name(c));
        let owned = |key: &str| board.iter().any(|c| matches(key, c));
        for card in board.iter().chain(offers).chain(hand).filter(|c| !c.spell) {
            let Some(id) = &card.card_id else {
                continue;
            };
            let role = if let Some(key) = b.core.iter().find(|k| matches(k, card)) {
                if owned(key) {
                    Role::Core
                } else {
                    Role::MissingCore
                }
            } else if b.synergy.iter().chain(&b.commit).any(|k| matches(k, card)) {
                Role::Support
            } else {
                continue;
            };
            roles.insert(id.clone(), role);
        }
        Self {
            title: Some(b.title.clone()),
            race: b.race.map(str::to_owned),
            other_races: b
                .guide
                .as_ref()
                .map(|g| g.races.iter().skip(1).copied().collect())
                .unwrap_or_default(),
            warp: b
                .guide
                .as_ref()
                .map(|g| {
                    g.warp
                        .iter()
                        .filter_map(|name| b.id(name).map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
            roles,
            pinned: Default::default(),
            protected: Default::default(),
            spent_battlecries: Default::default(),
            direction_title: None,
            menagerie: false,
            counter: None,
            outlook: None,
            established: board.len() >= 4
                || dominant.is_some()
                || board
                    .iter()
                    .any(|c| b.has_core(c.card_id.as_deref(), name(c))),
        }
    }
}
#[derive(Default)]
pub(crate) struct Plan {
    pub focus: Focus,
    pub pinned: Option<Progress>,
    pub pivot: Option<Pivot>,
    pub direction: Option<Pivot>,
    pub comparison: Option<Pivot>,
    pub transition: Vec<(&'static str, Piece)>,
    pub position: Option<Tip>,
}
struct Evidence<'a> {
    build: &'a Build,
    have: usize,
    first_board: Option<&'a str>,
    hand: Vec<&'a str>,
    offers: Vec<(i32, u32, &'a str)>,
    commit: Option<&'a str>,
}
impl Evidence<'_> {
    fn offer(&self) -> Option<(&str, u32)> {
        self.offers.first().map(|&(_, slot, key)| (key, slot))
    }
    fn rank(&self) -> (usize, usize, usize, bool) {
        (
            self.have + self.hand.len(),
            self.have,
            self.offers.len(),
            self.commit.is_some(),
        )
    }
    fn suggestion(&self) -> Pivot {
        let mut cues = Vec::new();
        for &(_, slot, key) in self.offers.iter().take(2) {
            let name = crate::i18n::name(key);
            cues.push(tf!("Лавка №{slot} · {name}", "Shop #{slot} · {name}"));
        }
        if let Some(key) = self.first_board {
            cues.push(tf!(
                "На столе · {}",
                "On board · {}",
                crate::i18n::name(key)
            ));
        }
        if let Some(key) = self.hand.first() {
            cues.push(tf!("В руке · {}", "In hand · {}", crate::i18n::name(key)));
        }
        let owned = self.have + self.hand.len();
        if owned > 0 {
            cues.push(tf!(
                "Есть {owned}/{} основы",
                "Own {owned}/{} core",
                self.build.core.len()
            ));
        }
        Pivot {
            title: self.build.title.clone(),
            reason: cues.join("   /   "),
        }
    }
    fn strength(&self) -> usize {
        // A confirmed core card outweighs a shop offer and a transition cue.
        self.have * 4 + usize::from(self.offer().is_some()) * 2 + usize::from(self.commit.is_some())
    }
    fn qualifies(&self) -> bool {
        self.have >= 2 || (self.have == 1 && (self.offer().is_some() || self.commit.is_some()))
    }
}
#[cfg(test)]
pub(crate) fn evaluate<'a>(
    s: &'a RecruitSnapshot,
    rows: &[&Build],
    pin: Option<&str>,
    name: impl Fn(&'a RecruitCard) -> &'a str,
) -> Plan {
    evaluate_offers(s, rows, pin, None, |_| true, name)
}
pub(crate) fn evaluate_offers<'a>(
    s: &'a RecruitSnapshot,
    rows: &[&Build],
    pin: Option<&str>,
    special_offers: Option<&'a [RecruitCard]>,
    available: impl Fn(&str) -> bool,
    name: impl Fn(&'a RecruitCard) -> &'a str,
) -> Plan {
    evaluate_for_hero(s, rows, pin, None, special_offers, available, name)
}
#[derive(Clone, Copy, PartialEq)]
enum BuildUse {
    Browse,
    Pinned,
    Candidate,
}

fn core_evidence<'a, 'b>(
    s: &'a RecruitSnapshot,
    b: &'b Build,
    usage: BuildUse,
    name: &impl Fn(&'a RecruitCard) -> &'a str,
) -> (Evidence<'b>, Vec<Piece>) {
    let is_card = |key: &str, c: &'a RecruitCard| {
        // Guides can list Tavern spells. Keep the automatic pivot and pinned
        // minion checklist independent of consumable spells.
        if c.spell && usage != BuildUse::Browse {
            return false;
        }
        let id = c.card_id.as_deref();
        let label = if b.id(key).is_none() || id.is_none_or(|id| id.starts_with("TB_BaconUps_")) {
            name(c)
        } else {
            ""
        };
        b.matches_card(key, id, label)
    };
    let have = |key: &str| s.board.iter().any(|c| is_card(key, c));
    let mut ev = Evidence {
        build: b,
        have: 0,
        first_board: None,
        hand: Vec::new(),
        offers: Vec::new(),
        commit: b
            .commit
            .iter()
            .find(|k| !b.core.contains(k) && have(k))
            .map(String::as_str),
    };
    let mut pieces = Vec::new();
    for key in &b.core {
        let held = s
            .actions
            .hand_minions
            .iter()
            .find(|c| is_card(key, c))
            .or_else(|| {
                if usage == BuildUse::Browse {
                    s.actions
                        .playable
                        .iter()
                        .find(|c| c.spell && is_card(key, c))
                } else {
                    None
                }
            });
        let state = if have(key) {
            ev.have += 1;
            ev.first_board.get_or_insert(key);
            State::Board
        } else if held.is_some() {
            ev.hand.push(key);
            State::Hand
        } else if let Some(card) = s.shop.iter().filter(|c| is_card(key, c)).min_by_key(|c| {
            (
                c.health_cost.is_some(),
                c.buy_cost.unwrap_or(i32::MAX),
                c.slot,
            )
        }) {
            if let Some(price) = card.buy_cost
                && price >= 0
                && card.health_cost.is_none()
            {
                ev.offers.push((price, card.slot, key));
            }
            State::Shop(card.slot)
        } else {
            State::Missing
        };
        if usage == BuildUse::Pinned {
            let mut piece = Piece {
                name: key.clone(),
                id: b.id(key).map(str::to_owned),
                state,
            };
            // These two minions cast Sanctify with different triggers. Only the
            // pinned checklist accepts the substitute. Never merge triple IDs or scores.
            if state != State::Board {
                let sanctifier = piece.id.as_deref().map_or_else(
                    || key.eq_ignore_ascii_case("Surging Sanctifier"),
                    |id| id == "BG37_173",
                );
                if sanctifier
                    && let Some(card) = s.board.iter().find(|c| {
                        matches!(
                            c.card_id.as_deref(),
                            Some("BG37_Giant_171" | "BG37_Giant_171_G")
                        ) && !b.has_core(c.card_id.as_deref(), "Timewarped Sanctifier")
                    })
                {
                    piece.state = State::Substitute;
                    piece.name = "Timewarped Sanctifier".to_owned();
                    piece.id.clone_from(&card.card_id);
                } else if let Some(card) = held
                    && card.card_id.is_some()
                {
                    piece.id.clone_from(&card.card_id);
                }
            }
            pieces.push(piece);
        }
    }
    // Count only distinct missing pieces that can be bought together now.
    ev.offers.sort_unstable();
    ev.offers
        .truncate(10usize.saturating_sub(s.actions.hand_size));
    let mut gold = s.gold.unwrap_or(-1);
    ev.offers.retain(|&(price, _, _)| {
        if price > gold {
            return false;
        }
        gold -= price;
        true
    });
    (ev, pieces)
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Fit {
    pub owned: usize,
    pub affordable: usize,
}

pub(crate) fn build_fit<'a>(
    s: &'a RecruitSnapshot,
    b: &Build,
    name: impl Fn(&'a RecruitCard) -> &'a str,
) -> Fit {
    let (ev, _) = core_evidence(s, b, BuildUse::Browse, &name);
    Fit {
        owned: ev.have + ev.hand.len(),
        affordable: ev.offers.len(),
    }
}

pub(crate) fn evaluate_for_hero<'a>(
    s: &'a RecruitSnapshot,
    rows: &[&Build],
    pin: Option<&str>,
    power_tribe: Option<&str>,
    special_offers: Option<&'a [RecruitCard]>,
    available: impl Fn(&str) -> bool,
    name: impl Fn(&'a RecruitCard) -> &'a str,
) -> Plan {
    let mut plan = Plan {
        position: position(&s.board),
        ..Default::default()
    };
    let mixed = pin.map_or_else(|| menagerie::detected(&s.board), menagerie::named);
    let mut inferred = None;
    let mut strongest = (0, false);
    let mut tied = false;
    let mut active = None;
    let mut alternatives = Vec::new();
    for &b in rows {
        let selected = pin == Some(b.title.as_str());
        // A pair of the same dual-type scaler isn't a reason to pivot.
        if mixed && !menagerie::named(&b.title) && !selected {
            continue;
        }
        let usage = if selected {
            BuildUse::Pinned
        } else {
            BuildUse::Candidate
        };
        let (ev, pieces) = core_evidence(s, b, usage, &name);
        let evidence = (ev.have, ev.commit.is_some());
        if ev.have >= 2 || (ev.have == 1 && ev.commit.is_some()) {
            if evidence > strongest {
                inferred = Some(b);
                strongest = evidence;
                tied = false;
            } else if evidence == strongest
                && inferred.is_none_or(|other| {
                    other.core.len() != b.core.len()
                        || !b.core.iter().all(|n| other.core.contains(n))
                })
            {
                tied = true;
            }
        }
        if selected {
            plan.pinned = Some(Progress {
                held_behind_substitute: ev.hand.len()
                    - pieces.iter().filter(|p| p.state == State::Hand).count(),
                title: b.title.clone(),
                pieces,
            });
            active = Some(ev);
        } else if ev.have > 0 || !ev.hand.is_empty() || !ev.offers.is_empty() {
            alternatives.push(ev);
        }
    }
    let build = active
        .as_ref()
        .map(|ev| ev.build)
        .or(inferred.filter(|_| !tied));
    plan.focus = Focus::on_board(
        &s.board,
        special_offers.unwrap_or(&s.shop),
        &s.actions.playable,
        build,
        tied,
        &name,
    );
    if mixed {
        plan.direction = Some(menagerie::apply(
            &mut plan.focus,
            s,
            special_offers.unwrap_or(&s.shop),
            build.is_some(),
        ));
    } else if pin.is_none() || active.is_some() {
        let offers = special_offers.unwrap_or(&s.shop);
        plan.direction =
            direction::suggest(s, rows, build, offers, &mut plan.focus, &available, &name);
    }
    if special_offers.is_some() {
        // Never project ordinary tavern slots, tips or pivots onto a special shop.
        return Plan {
            focus: plan.focus,
            direction: plan.direction,
            ..Default::default()
        };
    }
    if pin.is_some() && active.is_none() {
        return plan;
    }
    // A single core card can suggest a build without committing the action
    // planner to it. Preserve hero-aware feed order for equally good fits.
    if pin.is_none() && build.is_none() {
        plan.pivot = alternatives
            .iter()
            .filter(|ev| power_tribe.is_none_or(|r| ev.build.has_race(r)))
            .min_by_key(|ev| std::cmp::Reverse(ev.rank()))
            .map(Evidence::suggestion);
        return plan;
    }
    // Changing course still needs the stronger board evidence and risk checks.
    alternatives.retain(Evidence::qualifies);
    alternatives.sort_by_key(|ev| std::cmp::Reverse(ev.strength()));
    let best = alternatives.first();
    if let Some(current) = active.as_ref().or_else(|| {
        alternatives
            .iter()
            .find(|v| Some(v.build.title.as_str()) == build.map(|b| b.title.as_str()))
    }) && let Some(other) = alternatives
        .iter()
        .find(|ev| ev.build.title != current.build.title)
    {
        let gained = usize::from(other.offer().is_some());
        let shared = current
            .build
            .core
            .iter()
            .filter(|key| {
                other.build.has_core(current.build.id(key), key)
                    && s.board.iter().any(|c| {
                        current
                            .build
                            .matches_card(key, c.card_id.as_deref(), name(c))
                    })
            })
            .count();
        let lost = current.have.saturating_sub(shared);
        // Assess the cost of dropping old-only pieces, not just their count.
        // A pivot never implies that the player must sell them immediately.
        let at_risk = (lost > 0)
            .then(|| {
                let total = crate::strength::total(&s.board)?;
                let exposed = s
                    .board
                    .iter()
                    .filter(|c| {
                        current.build.has_core(c.card_id.as_deref(), name(c))
                            && !other.build.has_core(c.card_id.as_deref(), name(c))
                    })
                    .map(crate::strength::power)
                    .sum::<Option<f64>>()?;
                (total > 0.0 && exposed > 0.0).then_some(exposed / total)
            })
            .flatten();
        let risk = match at_risk {
            Some(share) => tf!(
                "\nВ них ≈{:.0}% силы стола",
                "\nThey hold ≈{:.0}% of your board’s power",
                share * 100.0
            ),
            None if lost > 0 => {
                tr!("\nСила этих карт неизвестна", "\nTheir power is unknown").into()
            }
            _ => String::new(),
        };
        let preserve = lost > 0 && s.board.len() >= 6 && at_risk.is_none_or(|share| share >= 0.35);
        let stronger = !preserve
            && current.have < current.build.core.len()
            && other.strength() > current.strength()
            && other.have * current.build.core.len() >= current.have * other.build.core.len()
            && other.have + gained >= current.have + lost;
        let verdict = if stronger {
            tr!("Рассмотри переход", "Consider pivoting")
        } else {
            tr!("Сохрани курс", "Stay the course")
        };
        let gain = other.offer().map_or(String::new(), |(label, slot)| {
            format!(" · №{slot} {}", crate::i18n::name(label))
        });
        for key in &current.build.core {
            if let Some(c) = s.board.iter().find(|c| {
                current
                    .build
                    .matches_card(key, c.card_id.as_deref(), name(c))
            }) {
                let shared = other.build.has_core(current.build.id(key), key);
                plan.transition.push((
                    if shared {
                        tr!("Сохранить", "Keep")
                    } else {
                        tr!("Вне новой основы", "Outside new core")
                    },
                    Piece {
                        name: key.clone(),
                        id: c.card_id.clone(),
                        state: State::Board,
                    },
                ));
            }
        }
        for key in &other.build.core {
            let same =
                |c: &&'a RecruitCard| other.build.matches_card(key, c.card_id.as_deref(), name(c));
            let shared = current.build.has_core(other.build.id(key), key);
            let has = s.board.iter().any(|c| same(&c));
            if shared && has {
                continue;
            }
            let offer = s
                .shop
                .iter()
                .filter(same)
                .min_by_key(|c| c.buy_cost.unwrap_or(i32::MAX));
            let (label, state) = if has {
                (tr!("Уже есть", "Owned"), State::Board)
            } else if other.hand.contains(&key.as_str()) {
                (tr!("В руке", "In hand"), State::Hand)
            } else if let Some(c) = offer {
                let funded = c.health_cost.is_none()
                    && c.buy_cost
                        .zip(s.gold)
                        .is_some_and(|(p, g)| (0..=g).contains(&p));
                (
                    if funded {
                        tr!("Можно купить", "Can buy")
                    } else {
                        tr!("В магазине · проверить цену", "In shop · check cost")
                    },
                    State::Shop(c.slot),
                )
            } else {
                (
                    if shared {
                        tr!("Нужна обеим", "Both need this")
                    } else {
                        tr!("Не хватает", "Missing")
                    },
                    State::Missing,
                )
            };
            plan.transition.push((
                label,
                Piece {
                    name: key.clone(),
                    id: other.build.id(key).map(str::to_owned),
                    state,
                },
            ));
        }
        plan.comparison = Some(Pivot {
            title: verdict.into(),
            reason: tf!(
                "{} · {}/{} основы\n{} · {}/{}{}\nОбщих на столе {shared} · вне новой основы {lost}{risk}",
                "{} · {}/{} core\n{} · {}/{}{}\nShared on board {shared} · outside new core {lost}{risk}",
                crate::i18n::build(&current.build.title),
                current.have,
                current.build.core.len(),
                crate::i18n::build(&other.build.title),
                other.have,
                other.build.core.len(),
                gain
            ),
        });
        if !stronger {
            if pin.is_none() {
                plan.pivot = Some(current.suggestion());
            }
            return plan;
        }
    }
    if let Some(next) = best {
        if let Some(old) = active
            && (old.have == old.build.core.len()
                || old.strength() >= next.strength()
                || old.have * next.build.core.len() > next.have * old.build.core.len())
        {
            return plan;
        }
        plan.pivot = Some(next.suggestion());
    }
    plan
}

// Give one actionable, local change. No assumption about a hidden opponent board.
impl Tip {
    // Keep the intended drag explicit: swapping neighbours has two valid
    // representations, but only one of the two cards motivated the advice.
    fn new(board: &[RecruitCard], from: u32, to: u32, reason: String) -> Self {
        let card = &board[from as usize - 1];
        Self {
            from,
            to,
            count: board.len() as u32,
            stats: card.attack.zip(card.health),
            reason,
        }
    }
    pub(crate) fn instruction(&self) -> String {
        let stats = self
            .stats
            .map_or(String::new(), |(a, h)| format!(" ({a}/{h})"));
        let dest = match self.to {
            1 => tr!("в начало", "first").into(),
            n if n == self.count => tr!("в конец", "last").into(),
            n if n < self.from => tf!("перед №{n}", "before #{n}"),
            n => tf!("после №{n}", "after #{n}"),
        };
        tf!(
            "Поставь №{}{stats} {dest}",
            "Move #{}{stats} {dest}",
            self.from
        )
    }

    #[cfg(test)]
    pub(crate) fn order(&self) -> Vec<u32> {
        let mut order: Vec<_> = (1..=self.count).collect();
        let card = order.remove(self.from as usize - 1);
        order.insert(self.to as usize - 1, card);
        order
    }
}

fn valid_row(board: &[RecruitCard]) -> bool {
    (2..=7).contains(&board.len())
        && board
            .iter()
            .enumerate()
            .all(|(i, c)| c.slot as usize == i + 1 && !c.spell && c.card_id.is_some())
}

pub(crate) fn arrange<'a>(
    board: &'a [RecruitCard],
    focus: &Focus,
    enemy: Option<&'a crate::recruit::OpponentBoard>,
    text: impl Fn(&'a RecruitCard) -> &'a str,
) -> Option<Tip> {
    if !valid_row(board) {
        return None;
    }
    // Moving a single piece can destroy positional combos. Abstain if any
    // friendly effect explicitly depends on its current neighbours.
    if board.iter().any(|c| {
        let t = text(c).to_ascii_lowercase();
        [
            "to the left",
            "to the right",
            "adjacent friendly",
            "adjacent minions permanently",
            "adjacent dragons",
            "adjacent minions +",
            "left-most",
            "right-most",
        ]
        .iter()
        .any(|v| t.contains(v))
    }) {
        return None;
    }
    let end = board.len() as u32;
    let value =
        |c: &RecruitCard| i64::from(c.attack.unwrap_or(0)) + i64::from(c.health.unwrap_or(0));
    let important =
        |c: &RecruitCard| focus.role(c) >= Role::Core || c.combat.venomous || summons::backline(c);
    let active = |c: &RecruitCard| {
        c.attack.is_some_and(|n| n > 0) && !c.combat.taunt && !summons::backline(c)
    };
    let min_cost = |c: &&RecruitCard| {
        (
            important(c),
            !c.combat.divine_shield && !c.combat.reborn,
            value(c),
        )
    };
    let cleave = |c: &'a RecruitCard| {
        let t = text(c).to_ascii_lowercase();
        t.contains("also damages")
            || t.contains("target and an adjacent")
            || matches!(
                c.card_id.as_deref(),
                Some("BG26_817" | "BG_LOOT_078" | "BG_GVG_113" | "BG27_017")
            )
    };
    let taunt = board.iter().find(|c| c.combat.taunt);
    if let Some(o) = enemy
        && o.cards.iter().any(&cleave)
        && let Some(t) = taunt
        && board.iter().filter(|c| c.combat.taunt).count() == 1
    {
        if t.slot > 1 && t.slot < end {
            let edge = if !summons::backline(t)
                && min_cost(&&board[0]) <= min_cost(&&board[end as usize - 1])
            {
                1
            } else {
                end
            };
            return Some(Tip::new(
                board,
                t.slot,
                edge,
                tf!(
                    "Ход {} · враг бил по соседям",
                    "Turn {} · enemy had cleave",
                    o.turn
                ),
            ));
        }
        let near = if t.slot == 1 { 2 } else { end - 1 };
        let adjacent = &board[near as usize - 1];
        if let Some(safe) = board
            .iter()
            .filter(|c| c.slot != t.slot && !summons::backline(c))
            .min_by_key(min_cost)
            && safe.slot != near
            && min_cost(&safe) < min_cost(&adjacent)
        {
            return Some(Tip::new(
                board,
                safe.slot,
                near,
                tf!(
                    "Ход {} · защити №{} от удара по соседям",
                    "Turn {} · protect #{} from cleave",
                    o.turn,
                    near
                ),
            ));
        }
        return None;
    }
    let first = &board[0];
    // Let Deflect-o-Bot attack and lose its shield before a Microbot
    // can refresh it. Do not reverse this order just to lead with a summon.
    let deflect =
        |c: &RecruitCard| matches!(c.card_id.as_deref(), Some("BGS_071" | "TB_BaconUps_123"));
    let puller = |c: &RecruitCard| matches!(c.card_id.as_deref(), Some("BG29_611" | "BG29_611_G"));
    let reset = board
        .iter()
        .find(|c| puller(c))
        .zip(board.iter().find(|c| deflect(c) && active(c)));
    if let Some((summoner, bot)) = reset
        && bot.slot > summoner.slot
    {
        return Some(Tip::new(
            board,
            bot.slot,
            summoner.slot,
            tr!("Микробот вернёт сбитый щит", "Microbot restores the shield").into(),
        ));
    }
    if let Some(o) = enemy {
        let mut forced = o.cards.iter().filter(|c| c.combat.taunt);
        if let Some(target) = forced.next()
            && forced.next().is_none()
        {
            if (target.combat.divine_shield || target.combat.reborn || target.combat.venomous)
                && let Some(tech) = board
                    .iter()
                    .find(|c| direction::base(c) == "BG25_016" && active(c))
            {
                return (tech.slot != 1).then(|| {
                    Tip::new(
                        board,
                        tech.slot,
                        1,
                        tf!(
                            "Ход {} · сними эффекты единственной провокации до разменов",
                            "Turn {} · strip the lone Taunt before trades",
                            o.turn
                        ),
                    )
                });
            }
            if target.combat.divine_shield
                && !cleave(first)
                && let Some(pop) = board
                    .iter()
                    .filter(|c| {
                        active(c) && !important(c) && !cleave(c) && !(reset.is_some() && puller(c))
                    })
                    .min_by_key(min_cost)
                && pop.slot != 1
                && (important(first) || value(pop) < value(first))
            {
                return Some(Tip::new(
                    board,
                    pop.slot,
                    1,
                    tf!(
                        "Ход {} · сбей щит у провокации",
                        "Turn {} · break the Taunt’s shield",
                        o.turn
                    ),
                ));
            }
            if !target.combat.divine_shield
                && target.health? > first.attack?
                && !first.combat.venomous
                && let Some(poison) = board.iter().find(|c| active(c) && c.combat.venomous)
            {
                return Some(Tip::new(
                    board,
                    poison.slot,
                    1,
                    tf!(
                        "Ход {} · яд против {} ОЗ",
                        "Turn {} · Venomous against {} HP",
                        o.turn,
                        target.health?
                    ),
                ));
            }
        }
        if o.cards.len() >= 3
            && !cleave(first)
            && let Some(c) = board.iter().find(|c| cleave(c) && active(c))
        {
            return Some(Tip::new(
                board,
                c.slot,
                1,
                tf!(
                    "Ход {} · удар по соседям до разменов",
                    "Turn {} · cleave before trades",
                    o.turn
                ),
            ));
        }
    }
    if let Some(tip) = summons::order(board) {
        return Some(tip);
    }
    let summon = |c: &'a RecruitCard| {
        c.combat.deathrattle && text(c).to_ascii_lowercase().contains("summon")
    };
    if board.len() == 7
        && !summons::wants_overflow(board)
        && summon(first)
        && let Some(bait) = board
            .iter()
            .skip(1)
            .filter(|c| {
                active(c)
                    && !summon(c)
                    && !important(c)
                    && !c.combat.reborn
                    && !c.combat.divine_shield
            })
            .min_by_key(|c| value(c))
    {
        return Some(Tip::new(
            board,
            bait.slot,
            1,
            tr!(
                "Полный стол · освободи место для хрипа",
                "Full board · make space for Deathrattle"
            )
            .into(),
        ));
    }
    if reset.is_some() {
        return None;
    }
    if board.len() < 7
        && !summon(first)
        && let Some(c) = board.iter().find(|c| active(c) && summon(c))
    {
        return Some(Tip::new(
            board,
            c.slot,
            1,
            tr!(
                "Хрип призовёт подмогу раньше",
                "Deathrattle summons earlier"
            )
            .into(),
        ));
    }
    if important(first)
        && !first.combat.venomous
        && !first.combat.taunt
        && !first.combat.deathrattle
        && !first.combat.divine_shield
        && !cleave(first)
        && !text(first).contains("Rally")
        && let Some(c) = board
            .iter()
            .find(|c| active(c) && !important(c) && (c.combat.divine_shield || c.combat.reborn))
    {
        return Some(Tip::new(
            board,
            c.slot,
            1,
            tr!("Пусть основа атакует позже", "Let your core attack later").into(),
        ));
    }
    // Avoid undoing the attack priority on the next log snapshot.
    if summon(first) || cleave(first) {
        return None;
    }
    generic_position(board)
}

pub(crate) fn position(board: &[RecruitCard]) -> Option<Tip> {
    if !valid_row(board) {
        return None;
    }
    summons::order(board).or_else(|| generic_position(board))
}

fn generic_position(board: &[RecruitCard]) -> Option<Tip> {
    // Keeping an early summon on a packed board is deliberate.
    if summons::wants_overflow(board) {
        return None;
    }
    let last = board.len() - 1;
    let mut taunts = board.iter().filter(|c| c.combat.taunt);
    if let Some(t) = taunts.next()
        && taunts.next().is_none()
        && t.slot > 1
        && t.slot < board.len() as u32
    {
        // Move to an edge next to the less valuable of the two outer units.
        let value =
            |c: &RecruitCard| i64::from(c.attack.unwrap_or(0)) + i64::from(c.health.unwrap_or(0));
        let edge = if !summons::backline(t) && value(&board[0]) < value(&board[last]) {
            1
        } else {
            last + 1
        };
        return Some(Tip::new(
            board,
            t.slot,
            edge as u32,
            tr!(
                "На краю под ударом один сосед",
                "At the edge only one neighbor is exposed"
            )
            .into(),
        ));
    }
    let first = &board[0];
    let atk = first.attack?;
    if atk <= 0
        || first.combat.divine_shield
        || first.combat.reborn
        || first.combat.venomous
        || first.combat.taunt
    {
        return None;
    }
    let attacker = board
        .iter()
        .skip(1)
        .filter(|c| {
            !summons::backline(c)
                && c.combat.divine_shield
                && !c.combat.taunt
                && c.attack.is_some_and(|a| a > atk)
        })
        .max_by_key(|c| c.attack)?;
    Some(Tip::new(
        board,
        attacker.slot,
        1,
        tf!(
            "Атака {} вместо {} · есть щит",
            "Attack {} instead of {} · shielded",
            attacker.attack?,
            atk
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn build(title: &str, keys: &[&str]) -> Build {
        Build {
            guide: None,
            description: None,
            title: title.into(),
            core: keys.iter().map(|k| k.to_string()).collect(),
            card_ids: keys
                .iter()
                .map(|k| (k.to_string(), k.to_string()))
                .collect(),
            commit: vec![],
            synergy: vec![],
            tier: None,
            race: None,
            difficulty: None,
        }
    }
    fn card(slot: u32, id: &str) -> RecruitCard {
        RecruitCard {
            slot,
            card_id: Some(id.into()),
            attack: Some(slot as i32),
            buy_cost: Some(3),
            ..Default::default()
        }
    }
    fn snapshot() -> RecruitSnapshot {
        RecruitSnapshot {
            turn: 7,
            tier: Some(4),
            gold: Some(3),
            effective_health: Some(35),
            upgrade: None,
            roll_cost: Some(1),
            hero_power: None,
            excavation_ready: false,
            actions: Default::default(),
            hand_triples: vec![],
            board: vec![card(1, "AA"), card(2, "AA_G")],
            shop: vec![card(1, "BB")],
        }
    }
    #[test]
    fn catalogue_counts_distinct_owned_and_jointly_affordable_core() {
        let b = build("Test", &["AA", "BB", "CC", "DD"]);
        let mut s = snapshot();
        s.actions.hand_minions.push(card(1, "DD"));
        s.shop.push(card(2, "CC"));
        assert_eq!(
            build_fit(&s, &b, |_| ""),
            Fit {
                owned: 2,
                affordable: 1
            }
        );
        s.gold = Some(6);
        assert_eq!(build_fit(&s, &b, |_| "").affordable, 2);
        s.actions.hand_size = 10;
        assert_eq!(build_fit(&s, &b, |_| "").affordable, 0);
        s.actions.hand_size = 1;
        s.gold = None;
        assert_eq!(build_fit(&s, &b, |_| "").affordable, 0);
    }

    #[test]
    fn browsing_counts_known_core_spells_without_changing_minion_plans() {
        let b = build("Test", &["AA", "Spell"]);
        let mut s = snapshot();
        let before = evaluate(&s, &[&b], None, |_| "").pivot;
        let spell = RecruitCard {
            spell: true,
            ..card(2, "Spell")
        };
        s.shop.push(spell.clone());
        assert_eq!(
            build_fit(&s, &b, |_| ""),
            Fit {
                owned: 1,
                affordable: 1
            }
        );
        assert_eq!(evaluate(&s, &[&b], None, |_| "").pivot, before);
        s.shop.clear();
        s.actions.playable.push(spell);
        assert_eq!(
            build_fit(&s, &b, |_| ""),
            Fit {
                owned: 2,
                affordable: 0
            }
        );
        assert_eq!(
            evaluate(&s, &[&b], Some("Test"), |_| "")
                .pinned
                .unwrap()
                .owned(),
            1
        );
    }

    #[test]
    fn preselected_build_survives_replay_but_expires_after_one_match() {
        let mut pin = BuildPin::default();
        assert_eq!(pin.pending_title(), None);
        pin.toggle("Plan".into(), None);
        pin.sync(11, false);
        pin.sync(12, false);
        assert_eq!(pin.pending_title(), Some("Plan"));
        pin.sync(13, true);
        assert_eq!(pin.pending_title(), None);
        assert_eq!(pin.title(), Some("Plan"));
        pin.sync(13, false);
        pin.sync(14, true);
        assert_eq!(pin.title(), None);
        pin.toggle("Next".into(), Some(14));
        pin.toggle("Next".into(), Some(14));
        assert_eq!(pin.title(), None);
    }
    #[test]
    fn hand_ownership_is_not_playability_or_board_strength() {
        let mut s = snapshot();
        let b = build("Mechs", &["BG37_173", "BG35_883", "BG37_182"]);
        s.board = vec![card(1, "BG37_Giant_171_G"), card(2, "BG37_182")];
        s.actions.hand_minions.push(card(1, "BG35_883"));
        s.shop = vec![card(1, "BG35_883")];
        let check = |s: &RecruitSnapshot| evaluate(s, &[&b], Some("Mechs"), |_| "").pinned.unwrap();
        let p = check(&s);
        assert_eq!(p.count(), 2);
        assert_eq!(p.pieces[0].state, State::Substitute);
        assert_eq!(p.pieces[1].state, State::Hand);
        assert!(p.target().contains("В руке"));
        assert!(!b.matches_card("BG37_173", Some("BG37_Giant_171_G"), ""));
        s.actions.hand_minions.push(card(2, "BG37_173"));
        assert_eq!(check(&s).count(), 2);
        assert_eq!(check(&s).owned(), 3);
        assert_eq!(check(&s).pieces[0].state, State::Substitute);
        s.actions.hand_minions.clear();
        assert_eq!(check(&s).pieces[1].state, State::Shop(1));
        s.board.push(card(3, "BG35_883_G"));
        s.board.push(card(4, "BG37_173"));
        let p = check(&s);
        assert_eq!(p.count(), 3);
        assert_eq!(p.pieces[0].state, State::Board);
    }
    #[test]
    #[ignore = "requires Kurtrus turn 13 with Timewarped Sanctifier and Balinda in hand"]
    fn replay_pinned_mechs_hand_and_sanctifier() {
        use std::io::{BufRead, BufReader};
        let file = std::fs::File::open(std::env::var_os("HS_BG_TEST_POWER_LOG").unwrap()).unwrap();
        let mut g = crate::hero_log::MatchLog::default();
        let mut checks = 0;
        let b = build(
            "Mechs - Divine Shield",
            &["BG37_173", "BG35_883", "BG37_182", "BGS_071", "BG37_178"],
        );
        for row in BufReader::new(file).lines() {
            let line = row.unwrap();
            g.line(&line);
            if !line.contains("GameState.DebugPrintOptions() - id=")
                || !g.started.starts_with("10:09:40")
            {
                continue;
            }
            if let Some(crate::recruit::RecruitView::Tavern(s)) = g.recruit_view()
                && s.turn == 13
            {
                let p = evaluate(s, &[&b], Some(&b.title), |c| g.recruit.card_name(c))
                    .pinned
                    .unwrap();
                assert_eq!(p.pieces[0].state, State::Substitute);
                assert_eq!(p.pieces[1].state, State::Hand);
                assert_eq!(p.pieces[2].state, State::Board);
                assert_eq!(p.count(), 2);
                checks += 1;
            }
        }
        assert!(checks > 0);
        println!("Verified pinned Mechs on {checks} decisions");
    }
    #[test]
    fn pinned_shop_targets_follow_slot_order_and_do_not_count_as_played() {
        let mut p = Progress {
            held_behind_substitute: 0,
            title: "Test".into(),
            pieces: vec![],
        };
        assert!(!p.complete());
        assert!(!p.target().contains("собрана"));
        for (name, state) in [
            ("AA", State::Shop(4)),
            ("BB", State::Shop(1)),
            ("CC", State::Hand),
        ] {
            p.pieces.push(Piece {
                name: name.into(),
                id: None,
                state,
            });
        }
        assert_eq!(p.count(), 0);
        assert_eq!(p.owned(), 1);
        p.pieces[2].state = State::Board;
        assert_eq!(p.owned(), 1);
        p.pieces[2].state = State::Hand;
        let target = p.target();
        assert!(target.find("№1").unwrap() < target.find("№4").unwrap());
        assert!(target.contains("AA") && target.contains("BB") && !target.contains("CC"));
        assert_eq!(p.shop_target(&[1]).as_deref(), Some("В магазине №4 · AA"));
        assert_eq!(p.shop_target(&[1, 4]), None);
        assert!(p.ribbon_detail().ends_with("1 в руке"));
        p.pieces[0].state = State::Substitute;
        assert_eq!(p.owned(), 1);
        assert_eq!(
            p.ribbon_detail(),
            "В магазине №1 · BB   /   1 в руке   /   Замены: 1"
        );
        for piece in &mut p.pieces {
            piece.state = State::Board;
        }
        p.pieces[0].state = State::Substitute;
        assert!(p.complete());
        assert!(p.target().contains("заменой"));
    }

    #[test]
    fn progress_counts_distinct_board_cards_and_marks_shop_separately() {
        let mut s = snapshot();
        let b = build("Plan", &["AA", "BB", "CC"]);
        let p = evaluate(&s, &[&b], Some("Plan"), |_| "").pinned.unwrap();
        assert_eq!(p.count(), 1);
        assert_eq!(p.pieces[1].state, State::Shop(1));
        assert_eq!(p.pieces[2].state, State::Missing);
        assert!(p.target().contains("BB"));
        s.board.remove(0);
        assert_eq!(
            evaluate(&s, &[&b], Some("Plan"), |_| "")
                .pinned
                .unwrap()
                .count(),
            1
        );
    }
    #[test]
    fn menagerie_ignores_incidental_dragons_and_magnets_but_keeps_real_upgrades() {
        use crate::purchase::{PurchaseHint, offer_fit, recommend_action};
        let mut s = snapshot();
        s.tier = Some(6);
        s.gold = Some(7);
        s.board = [
            ("TB_BaconUps_123", "MECHANICAL"),
            ("BG34_Giant_591_G", "MURLOC"),
            ("BG37_051", "ABERRATION"),
            ("BG22_402", ""),
            ("BG32_821", "DRAGON"),
            ("BG32_821", "DRAGON"),
            ("BG36_640", "ALL"),
        ]
        .iter()
        .enumerate()
        .map(|(i, (id, r))| RecruitCard {
            race: (!r.is_empty()).then(|| r.to_string()),
            triple_id: (*id == "BG32_821").then_some(456),
            ..card(i as u32 + 1, id)
        })
        .collect();
        s.shop = ["BG26_963", "BG35_341", "BGS_041"]
            .into_iter()
            .enumerate()
            .map(|(i, id)| RecruitCard {
                entity_id: 100 + i as u32,
                race: Some(if i == 1 { "MECHANICAL" } else { "DRAGON" }.into()),
                tavern_tier: Some([2, 4, 5][i]),
                health: Some(12),
                ..card(i as u32 + 1, id)
            })
            .collect();
        s.shop[1].combat.magnetic = true;
        let mut dragons = build("Dragons", &["BG32_821", "BGS_041", "BG26_963"]);
        dragons.race = Some("DRAGON");
        let p = evaluate(&s, &[&dragons], None, |_| "");
        assert_eq!(p.focus.title.as_deref(), Some("Солянка"));
        assert!(p.pivot.is_none() && p.direction.as_ref().unwrap().reason.contains("№7"));
        for c in &s.shop {
            assert_eq!(p.focus.role(c), Role::Other);
            assert_eq!(offer_fit(c, &s, None, &p.focus), None);
        }
        assert!(matches!(
            recommend_action(&s, None, None, &p.focus),
            PurchaseHint::Roll { .. }
        ));
        let pin = evaluate(&s, &[&dragons], Some("Dragons"), |_| "");
        assert!(!pin.focus.menagerie);
        assert_eq!(pin.focus.role(&s.shop[2]), Role::MissingCore);
        s.shop.push(RecruitCard {
            spell: true,
            buy_cost: Some(1),
            entity_id: 103,
            ..card(4, "BG28_897")
        });
        assert!(
            matches!(recommend_action(&s,None,None,&p.focus),PurchaseHint::BuySpell{card,reason,..} if card.slot==4 && reason.contains("№7"))
        );
        s.shop.push(RecruitCard {
            triple_id: Some(456),
            entity_id: 104,
            ..card(5, "BG32_821")
        });
        assert_eq!(offer_fit(&s.shop[4], &s, None, &p.focus), Some("Triple"));
        assert!(
            matches!(recommend_action(&s,None,None,&p.focus),PurchaseHint::Buy{card,..} if card.slot==5)
        );
    }

    #[test]
    fn menagerie_needs_distinct_types_and_payoffs() {
        let mut s = snapshot();
        s.board = ["DRAGON", "DRAGON", "DRAGON", "MECHANICAL", "ALL"]
            .iter()
            .enumerate()
            .map(|(i, r)| RecruitCard {
                race: Some(r.to_string()),
                ..card(i as u32 + 1, "X")
            })
            .collect();
        s.board.push(card(6, "BG22_402"));
        let p = evaluate(&s, &[], None, |_| "");
        assert!(!p.focus.menagerie && p.focus.matches_race("DRAGON"));
        s.board[1].race = Some("BEAST".into());
        s.board.push(card(7, "BG22_402_G"));
        assert!(!menagerie::detected(&s.board));
        s.board[6] = card(7, "BG37_318");
        assert!(menagerie::detected(&s.board));
        s.board[5] = card(6, "X");
        s.board[6] = card(7, "X");
        s.board[1].race = Some("MECHANICAL".into());
        s.board[0].race = Some("MECHANICAL".into());
        let p = evaluate(&s, &[], None, |_| "");
        let mut magnet = card(1, "BG35_341");
        magnet.combat.magnetic = true;
        assert_eq!(
            crate::purchase::offer_fit(&magnet, &s, None, &p.focus),
            Some("Magnetic")
        );
    }

    #[test]
    fn golden_engines_skip_absent_targets() {
        let mut s = snapshot();
        s.board = vec![RecruitCard {
            tavern_tier: Some(6),
            ..card(1, "TB_BaconUps_085")
        }];
        let p = evaluate_offers(&s, &[], None, None, |id| id == "BG35_604", |_| "");
        let d = p.direction.unwrap();
        assert!(d.title.contains("Goldrinn") && d.reason.contains("Sewer Lord"));
        assert!(!d.reason.contains("Titus"));
    }

    #[test]
    fn counts_only_recent_known_competing_boards() {
        let f = Focus {
            race: Some("DRAGON".into()),
            ..Default::default()
        };
        let seen = |turn, race: &str| crate::recruit::OpponentBoard {
            undead_bonus: 0,
            turn,
            player: turn,
            cards: vec![
                RecruitCard {
                    race: Some(race.into()),
                    ..Default::default()
                };
                3
            ],
        };
        let boards = [
            seen(6, "DRAGON"),
            seen(5, "MECHANICAL"),
            seen(4, "ALL"),
            seen(3, "DRAGON"),
        ];
        assert!(f.competition(7, boards.iter()).unwrap().contains("1 из 2"));
        assert!(f.competition(10, boards.iter()).is_none());
        assert!(Focus::default().competition(7, boards.iter()).is_none());
    }

    #[test]
    fn compare_distinct_cores_and_preserve_manual_focus() {
        let mut s = snapshot();
        let old = build("old", &["AA", "DD", "XX"]);
        let new = build("new", &["AA", "CC", "BB"]);
        s.board.push(card(3, "CC"));
        let plan = evaluate(&s, &[&old, &new], Some("old"), |_| "");
        assert!(
            plan.transition
                .iter()
                .any(|(l, c)| *l == "Сохранить" && c.id.as_deref() == Some("AA"))
        );
        assert!(
            plan.transition
                .iter()
                .any(|(_, c)| c.state == State::Shop(1))
        );
        let info = plan.comparison.unwrap();
        assert!(info.title.contains("переход"));
        assert!(info.reason.contains("№1 BB") && info.reason.contains("Общих на столе 1"));
        assert_eq!(plan.focus.title.as_deref(), Some("old"));
        assert_eq!(plan.focus.role(&s.board[0]), Role::Core);
        s.board.push(card(4, "DD"));
        s.board.push(card(5, "XX"));
        let plan = evaluate(&s, &[&old, &new], Some("old"), |_| "");
        assert!(plan.comparison.unwrap().title.contains("Сохрани"));
        assert!(plan.pivot.is_none());
    }

    #[test]
    fn pivot_preserves_an_expensive_core_even_when_more_new_pieces_are_present() {
        let mut s = snapshot();
        let old = build("old", &["AA", "DD", "XX"]);
        let new = build("new", &["CC", "BB", "YY"]);
        s.board = ["AA", "CC", "other", "other", "other", "other", "other"]
            .iter()
            .enumerate()
            .map(|(i, id)| RecruitCard {
                attack: Some(2),
                health: Some(2),
                ..card(i as u32 + 1, id)
            })
            .collect();
        s.board[0].attack = Some(60);
        s.board[0].health = Some(60);
        let p = evaluate(&s, &[&old, &new], Some("old"), |_| "");
        let summary = p.comparison.unwrap();
        assert!(summary.reason.contains("83%") && summary.title.contains("Сохрани"));
        assert!(p.pivot.is_none());
        s.board[0].attack = Some(1);
        s.board[0].health = Some(1);
        assert!(
            evaluate(&s, &[&old, &new], Some("old"), |_| "")
                .comparison
                .unwrap()
                .title
                .contains("переход")
        );
    }
    #[test]
    fn discovery_ranks_core_then_triple_and_ignores_unknown_choices() {
        let mut s = snapshot();
        let mut offers = vec![card(1, "OTHER"), card(2, "KEY")];
        let b = build("Plan", &["AA", "KEY"]);
        for c in &mut offers {
            c.health = Some(3);
            c.tavern_tier = Some(5);
        }
        offers[0].attack = Some(99);
        let pick = |s: &RecruitSnapshot, options: &[RecruitCard]| {
            let plan = evaluate_offers(s, &[&b], Some("Plan"), Some(options), |_| true, |_| "");
            crate::purchase::discover(options, s, &plan.focus, None, None).map(|(c, _)| c.slot)
        };
        assert_eq!(pick(&s, &offers), Some(2));
        offers[0].triple_id = Some(47);
        s.hand_triples = vec![47, 47];
        assert_eq!(pick(&s, &offers), Some(1));
        for c in &mut offers {
            c.tavern_tier = None;
        }
        assert_eq!(pick(&s, &offers), None);
    }

    #[test]
    fn counters_use_recent_boards_and_avoid_friendly_damage() {
        let mut s = snapshot();
        let mut o = crate::recruit::OpponentBoard {
            undead_bonus: 0,
            player: 6,
            turn: s.turn - 1,
            cards: vec![card(1, "A"), card(2, "B")],
        };
        for c in &mut o.cards {
            c.combat.divine_shield = true;
        }
        s.shop = vec![card(1, "BG36_620"), card(2, "BG25_016")];
        for c in &mut s.shop {
            c.entity_id = c.slot;
        }
        for c in &mut s.board {
            c.health = Some(10);
        }
        assert!(counter::suggest(&s, None, |_| true).is_none());
        assert_eq!(
            counter::suggest(&s, Some(&o), |_| true).unwrap().slot,
            Some(1)
        );
        s.board[0].combat.divine_shield = true;
        let f = Focus {
            counter: counter::suggest(&s, Some(&o), |_| true),
            ..Default::default()
        };
        assert!(f.counters_enemy(&s.shop[1]));
        assert_eq!(
            crate::purchase::offer_fit(&s.shop[1], &s, None, &f),
            Some("Counter")
        );
        o.turn = s.turn - 4;
        assert!(counter::suggest(&s, Some(&o), |_| true).is_none());
    }

    #[test]
    fn engines_use_tiers_core_and_commit_without_replacing_a_pin() {
        let mut s = snapshot();
        s.board.truncate(1);
        let mut b = build("Plan", &["BB", "CC"]);
        b.commit.push("AA".into());
        b.card_ids.insert("AA".into(), "AA".into());
        let other = build("Manual", &["XX", "YY"]);
        for tier in 4..=7 {
            s.board[0].tavern_tier = Some(tier);
            let p = evaluate(&s, &[&b], None, |_| "");
            if tier == 4 {
                assert!(p.direction.is_none());
                continue;
            }
            assert!(p.direction.unwrap().reason.contains("№1 BB"));
            assert_eq!(p.focus.role(&s.shop[0]), Role::Support);
            let pinned = evaluate(&s, &[&b, &other], Some("Manual"), |_| "");
            assert!(pinned.direction.is_none());
            assert_eq!(pinned.focus.role(&s.shop[0]), Role::Other);
        }
        s.board[0].spell = true;
        assert!(evaluate(&s, &[&b], None, |_| "").direction.is_none());
        s.board.clear();
        s.shop[0].tavern_tier = Some(6);
        assert!(evaluate(&s, &[&b], None, |_| "").direction.is_none());
    }

    #[test]
    fn suggests_from_one_core_without_pinning_or_assuming_a_playable_hand() {
        let mut s = snapshot();
        let b = build("Plan", &["AA", "BB", "CC"]);
        let manual = build("Manual", &["DD"]);
        s.shop.clear();
        let plan = evaluate(&s, &[&b], None, |_| "");
        let next = plan.pivot.unwrap();
        assert_eq!(next.title, "Plan");
        assert!(next.reason.contains("На столе · AA") && next.reason.contains("1/3"));
        assert!(!plan.focus.active() && plan.pinned.is_none());

        s.board.clear();
        s.actions.hand_minions.push(card(1, "CC_G"));
        let next = evaluate(&s, &[&b], None, |_| "").pivot.unwrap();
        assert!(next.reason.contains("В руке · CC") && next.reason.contains("1/3"));
        let plan = evaluate(&s, &[&b, &manual], Some("Manual"), |_| "");
        assert_eq!(plan.pinned.unwrap().title, "Manual");
        assert!(plan.pivot.is_none());
        s.actions.hand_minions.clear();
        assert!(evaluate(&s, &[&b], None, |_| "").pivot.is_none());
    }

    #[test]
    fn a_single_shop_card_respects_the_hero_tribe_and_manual_pin() {
        let mut s = snapshot();
        s.board.clear();
        let mut other = build("Other", &["BB"]);
        other.race = Some("MURLOC");
        let mut pirates = build("Pirates", &["CC"]);
        pirates.race = Some("PIRATE");
        let plan = |s: &RecruitSnapshot, pin| {
            evaluate_for_hero(
                s,
                &[&other, &pirates],
                pin,
                Some("PIRATE"),
                None,
                |_| true,
                |_| "",
            )
        };
        assert!(plan(&s, None).pivot.is_none());
        s.shop.push(card(2, "CC"));
        assert_eq!(plan(&s, None).pivot.unwrap().title, "Pirates");
        assert_eq!(plan(&s, Some("Other")).pinned.unwrap().title, "Other");
    }

    #[test]
    fn shop_only_suggestion_requires_a_current_affordable_minion() {
        let mut s = snapshot();
        s.board.clear();
        let b = build("Plan", &["BB", "CC"]);
        let suggest = |s: &RecruitSnapshot| evaluate(s, &[&b], None, |_| "").pivot;
        let next = suggest(&s).unwrap();
        assert_eq!(next.title, "Plan");
        assert!(next.reason.contains("Лавка №1 · BB"));
        assert!(
            evaluate_offers(&s, &[&b], None, Some(&[]), |_| true, |_| "")
                .pivot
                .is_none()
        );
        s.actions.hand_size = 10;
        assert!(suggest(&s).is_none());
        s.actions.hand_size = 0;
        s.gold = None;
        assert!(suggest(&s).is_none());
        s.gold = Some(2);
        assert!(suggest(&s).is_none());
        s.gold = Some(3);
        s.shop[0].spell = true;
        assert!(suggest(&s).is_none());
        s.shop[0].spell = false;
        s.shop[0].health_cost = Some(1);
        assert!(suggest(&s).is_none());
        s.shop[0].health_cost = None;
        s.shop[0].buy_cost = None;
        assert!(suggest(&s).is_none());
        s.shop = vec![card(1, "DD")];
        assert!(suggest(&s).is_none());
    }

    #[test]
    fn suggestion_ranks_distinct_owned_cards_then_jointly_affordable_offers() {
        let mut s = snapshot();
        s.board.clear();
        s.shop.extend([card(2, "CC"), card(3, "DD"), card(4, "BB")]);
        let a = build("First", &["BB", "XX"]);
        let b = build("Second", &["CC", "DD"]);
        let suggest = |s: &RecruitSnapshot| evaluate(s, &[&a, &b], None, |_| "").pivot.unwrap();
        assert_eq!(suggest(&s).title, "First");
        s.gold = Some(6);
        assert_eq!(suggest(&s).title, "Second");
        s.actions.hand_minions.push(card(1, "BB"));
        let next = suggest(&s);
        assert_eq!(next.title, "First");
        assert!(!next.reason.contains("Лавка"));
        s.board.push(card(1, "CC"));
        assert_eq!(suggest(&s).title, "Second");
    }

    #[test]
    fn pivot_needs_evidence_and_respects_cost_active_build_and_hero_order() {
        let mut s = snapshot();
        let a = build("first", &["AA", "BB", "CC"]);
        let b = build("second", &["AA", "BB", "DD"]);
        let c = build("target", &["DD", "EE"]);
        let rows = [&a, &b, &c];
        assert_eq!(
            evaluate(&s, &rows, Some("target"), |_| "")
                .pivot
                .unwrap()
                .title,
            "first"
        );
        assert!(evaluate(&s, &rows, Some("second"), |_| "").pivot.is_none());
        s.shop[0].buy_cost = None;
        let suggestion = evaluate(&s, &rows, None, |_| "").pivot.unwrap();
        assert_eq!(suggestion.title, "first");
        assert!(suggestion.reason.contains("AA") && !suggestion.reason.contains("BB"));
        assert!(evaluate(&s, &rows, Some("target"), |_| "").pivot.is_none());
        s.board.push(card(3, "BB"));
        assert!(evaluate(&s, &rows, None, |_| "").pivot.is_some());
        s.board.push(card(4, "DD"));
        s.board.push(card(5, "EE"));
        assert!(evaluate(&s, &rows, Some("target"), |_| "").pivot.is_none());
    }
    #[test]
    fn shop_and_hero_order_do_not_decide_what_the_player_is_building() {
        let mut s = snapshot();
        let a = build("A", &["AA", "BB", "CC"]);
        let mut b = build("B", &["AA", "DD", "EE"]);
        b.commit.push("ENABLER".into());
        b.synergy.push("SUPPORT".into());
        // AA + golden AA is one distinct card, BB is only in the shop.
        assert!(!evaluate(&s, &[&a, &b], None, |_| "").focus.active());
        s.board.push(card(3, "DD"));
        s.shop.push(card(2, "EE"));
        s.shop.push(card(3, "SUPPORT"));
        for rows in [[&a, &b], [&b, &a]] {
            let auto = evaluate(&s, &rows, None, |c| c.card_id.as_deref().unwrap());
            assert_eq!(auto.focus.title.as_deref(), Some("B"));
            assert_eq!(auto.focus.role(&s.shop[1]), Role::MissingCore);
            assert_eq!(auto.focus.role(&s.shop[2]), Role::Support);
            assert_eq!(auto.focus.role(&s.shop[0]), Role::Other);
            let pinned = evaluate(&s, &rows, Some("A"), |_| "");
            assert_eq!(pinned.focus.role(&s.shop[0]), Role::MissingCore);
            assert_eq!(pinned.focus.role(&s.shop[1]), Role::Other);
        }
        s.board.push(card(4, "BB"));
        let tied = evaluate(&s, &[&a, &b], None, |_| "");
        assert_eq!(tied.focus.role(&s.shop[1]), Role::Other);
        s.board.truncate(1);
        s.board.push(card(2, "ENABLER"));
        assert_eq!(
            evaluate(&s, &[&a, &b], None, |c| c.card_id.as_deref().unwrap())
                .focus
                .title
                .as_deref(),
            Some("B")
        );
    }
    #[test]
    fn tribe_fallback_requires_a_clear_lead_and_resets_on_transition() {
        let mut s = snapshot();
        let creature = |race: &str| RecruitCard {
            race: Some(race.into()),
            ..card(1, "TEST")
        };
        s.board = vec![creature("BEAST"); 2];
        s.board.push(creature("ALL"));
        assert!(!evaluate(&s, &[], None, |_| "").focus.active());
        s.board.push(creature("BEAST"));
        let f = evaluate(&s, &[], None, |_| "").focus;
        assert_eq!(f.role(&creature("BEAST")), Role::Tribe);
        assert_eq!(f.role(&creature("DEMON")), Role::Other);
        s.board.extend(vec![creature("DEMON"); 3]);
        assert!(!evaluate(&s, &[], None, |_| "").focus.active());
    }
    #[test]
    fn move_explains_source_and_original_gap_in_both_directions() {
        let b: Vec<_> = (1..=5).map(|slot| card(slot, "A")).collect();
        for (from, to, words, order) in [
            (2, 1, "Поставь №2 в начало", [2, 1, 3, 4, 5]),
            (1, 2, "Поставь №1 после №2", [2, 1, 3, 4, 5]),
            (5, 2, "Поставь №5 перед №2", [1, 5, 2, 3, 4]),
            (2, 4, "Поставь №2 после №4", [1, 3, 4, 2, 5]),
            (2, 5, "Поставь №2 в конец", [1, 3, 4, 5, 2]),
        ] {
            let t = Tip::new(&b, from, to, String::new());
            assert_eq!(t.instruction(), words);
            assert_eq!(t.order(), order);
        }
    }

    #[test]
    fn deflect_attacks_before_cord_puller_and_stays_there() {
        for (bot, puller) in [("BGS_071", "BG29_611"), ("TB_BaconUps_123", "BG29_611_G")] {
            let mut b = vec![
                card(1, bot),
                card(2, puller),
                card(3, "BG36_354"),
                card(4, "BG37_001"),
            ];
            b[0].combat.divine_shield = true;
            b[0].attack = Some(3);
            b[0].health = Some(2);
            b[1].combat.divine_shield = true;
            b[1].combat.deathrattle = true;
            let check = |row: &[RecruitCard]| {
                arrange(row, &Focus::default(), None, |c| {
                    if c.combat.deathrattle {
                        "Deathrattle: Summon a 1/1 Microbot."
                    } else {
                        ""
                    }
                })
            };
            assert_eq!(check(&b), None);
            b.swap(0, 1);
            b[0].slot = 1;
            b[1].slot = 2;
            let tip = check(&b).unwrap();
            assert_eq!(tip.instruction(), "Поставь №2 (3/2) в начало");
            assert_eq!(tip.order(), [2, 1, 3, 4]);
        }
    }

    #[test]
    fn positioning_respects_next_taunt_shield_poison_cleave_and_space() {
        let mut b = vec![card(1, "A"), card(2, "B"), card(3, "C")];
        b[0].combat.venomous = true;
        let mut enemy = crate::recruit::OpponentBoard {
            undead_bonus: 0,
            player: 3,
            turn: 8,
            cards: vec![card(1, "D")],
        };
        enemy.cards[0].combat.taunt = true;
        enemy.cards[0].combat.divine_shield = true;
        let focus = Focus::default();
        let tip = arrange(&b, &focus, Some(&enemy), |_| "").unwrap();
        assert_ne!(tip.order()[0], 1);
        b[0].combat.venomous = false;
        b[2].combat.venomous = true;
        enemy.cards[0].combat.divine_shield = false;
        enemy.cards[0].health = Some(100);
        assert_eq!(
            arrange(&b, &focus, Some(&enemy), |_| "").unwrap().order(),
            [3, 1, 2]
        );
        enemy.cards[0].card_id = Some("BG26_817".into());
        b[1].combat.taunt = true;
        assert_eq!(
            arrange(&b, &focus, Some(&enemy), |_| "").unwrap().order(),
            [2, 1, 3]
        );
        assert!(
            arrange(
                &b,
                &focus,
                Some(&enemy),
                |_| "Destroy the minion to the left"
            )
            .is_none()
        );
        b[1].combat.taunt = false;
        b[1].combat.deathrattle = true;
        assert_eq!(
            arrange(&b, &focus, None, |_| "Deathrattle: Summon")
                .unwrap()
                .order(),
            [2, 1, 3]
        );
    }

    #[test]
    fn positioning_rejects_ambiguous_slots_and_protects_taunt() {
        let mut b = vec![card(1, "AA"), card(2, "BB"), card(3, "CC")];
        assert!(position(&b).is_none());
        b[1].combat.divine_shield = true;
        assert!(position(&b).unwrap().instruction().contains("№2"));
        b[1].combat.taunt = true;
        assert!(position(&b).unwrap().instruction().contains("в начало"));
        b[1].slot = 3;
        assert!(position(&b).is_none());
    }

    #[test]
    fn actual_core_is_separate_from_the_pin_and_duplicates_do_not_count() {
        let current = build("Current", &["AA", "BB", "CC"]);
        let pin = build("Goal", &["FF", "GG"]);
        let mut s = snapshot();
        let rows = [&current, &pin];
        let log = crate::recruit::RecruitLog::default();
        for n in [1, 2] {
            if n == 2 {
                s.board.push(card(3, "BB"));
            }
            let mut p = evaluate(&s, &rows, Some("Goal"), |_| "");
            p.strategize(&s, &rows, &log, |_| "");
            assert_eq!(p.focus.title.as_deref(), Some("Goal"));
            assert_eq!(
                p.focus.outlook.unwrap().evidence.contains("Current"),
                n == 2
            );
        }
    }

    #[test]
    fn growth_competes_with_tempo_and_contested_rolls() {
        use crate::purchase::PurchaseHint::*;
        let mut s = snapshot();
        s.shop = vec![card(1, "BG32_844")];
        let buy = Buy {
            card: &s.shop[0],
            cost: 3,
            gold_left: 0,
            needs_slot: false,
            reason: String::new(),
            meta_signal: None,
        };
        let mut p = evaluate(&s, &[], None, |_| "");
        p.strategize(&s, &[], &Default::default(), |_| "");
        assert!(p.focus.long_term_value(&s, &buy) > 0.);
        let o = p.focus.outlook.as_mut().unwrap();
        o.tempo = true;
        o.rivals = 2;
        assert!(
            p.focus.long_term_value(
                &s,
                &Upgrade {
                    tier: 5,
                    cost: 3,
                    gold_left: 0,
                    reason: ""
                }
            ) < 0.
        );
        assert!(
            p.focus.long_term_value(
                &s,
                &Roll {
                    cost: 1,
                    gold_left: 2,
                    reason: ""
                }
            ) < 0.
        );
        assert_eq!(
            p.focus.long_term_value(
                &s,
                &Roll {
                    cost: 0,
                    gold_left: 3,
                    reason: ""
                }
            ),
            0.
        );
    }

    #[test]
    fn tech_attacks_only_a_forced_keyword_target() {
        let our = vec![card(1, "AA"), card(2, "BG25_016")];
        let mut target = card(1, "X");
        target.combat.taunt = true;
        target.combat.venomous = true;
        let mut o = crate::recruit::OpponentBoard {
            player: 2,
            turn: 8,
            undead_bonus: 0,
            cards: vec![target.clone()],
        };
        let tip = arrange(&our, &Focus::default(), Some(&o), |_| "").unwrap();
        assert_eq!((tip.from, tip.to), (2, 1));
        o.cards.push(target);
        assert!(
            !arrange(&our, &Focus::default(), Some(&o), |_| "")
                .is_some_and(|t| t.reason.contains("единственной"))
        );
    }
}
