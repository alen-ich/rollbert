//! Solo, all ratings. Requests are identical for every player and contain no match data.
mod builds;
use crate::compositions::Builds;
use crate::{
    hero_stats::Aliases,
    minion_meta::{ByTurn, Delta, MinionMeta},
    stats_http::{CLOCK_TOLERANCE, Failure, LivePatch, agent, get_json},
    tavern_compass::{Report, Results},
    timewarp::TimewarpMeta,
};
pub(crate) use builds::Rating;
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use ureq::Agent;

const API: &str = "https://api.kolodahearthstone.com";
const HEROES: &str = "bg_heroes_solo_mmr_100_last_patch";
const CARDS: &str = "bg_cards_mmr_100_last_patch";

#[derive(Deserialize)]
struct Catalogue {
    data: Vec<Source>,
}

#[derive(Deserialize)]
struct Source {
    id: String,
    site: String,
    category: String,
}

impl Catalogue {
    // Only accept a single path segment. Never follow URLs from the catalogue.
    fn provider(&self) -> Result<&str, Failure> {
        let mut candidates = self.data.iter().filter(|s| {
            s.category == "battlegrounds"
                && !s.site.is_empty()
                && s.site.len() <= 64
                && s.site
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                && s.id == format!("{}_{HEROES}", s.site)
        });
        let site = &candidates
            .next()
            .ok_or("Missing Manacost Solo source")?
            .site;
        if candidates.next().is_some() {
            return Err("Ambiguous Manacost Solo sources".into());
        }
        Ok(site)
    }
}

struct Client {
    http: Agent,
    provider: String,
}

impl Client {
    fn connect() -> Result<Self, Failure> {
        let http = agent();
        let catalogue: Catalogue = get_json(&http, &format!("{API}/v1/sources"))?;
        Ok(Self {
            http,
            provider: catalogue.provider()?.to_owned(),
        })
    }

    fn route(&self, feed: &str) -> String {
        format!("{API}/v1/battlegrounds/{}/{feed}", self.provider)
    }
}

const MAX_AGE: time::Duration = time::Duration::days(2);

#[derive(Deserialize)]
struct Page<T> {
    meta: Meta,
    data: Vec<T>,
}
#[derive(Deserialize)]
struct Meta {
    source_id: String,
    provider: String,
    feed: String,
    mode: String,
    period: String,
    mmr_percentile: u32,
    fetched_at: String,
    updated_at: String,
    count: usize,
    offset: usize,
    stale: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    fetched: OffsetDateTime,
    updated: OffsetDateTime,
    count: usize,
}
impl Meta {
    fn check(
        &self,
        provider: &str,
        feed: &str,
        offset: usize,
        patch: &LivePatch,
        now: OffsetDateTime,
    ) -> Result<Stamp, Failure> {
        let fetched = OffsetDateTime::parse(&self.fetched_at, &Rfc3339)?;
        let updated = OffsetDateTime::parse(&self.updated_at, &Rfc3339)?;
        if self.stale
            || self.provider != provider
            || self.feed != feed
            || self.source_id != source(provider, feed)
            || self.mode != "solo"
            || self.period != "last-patch"
            || self.mmr_percentile != 100
            || self.offset != offset
            || !(1..=5000).contains(&self.count)
            || updated < patch.start(now)?
            || now - updated > MAX_AGE
            || updated > fetched + CLOCK_TOLERANCE
            || fetched > now + CLOCK_TOLERANCE
            || updated > now + CLOCK_TOLERANCE
        {
            return Err(format!("Unusable Manacost {feed} snapshot").into());
        }
        Ok(Stamp {
            fetched,
            updated,
            count: self.count,
        })
    }
}
fn source(provider: &str, feed: &str) -> String {
    let suffix = match feed {
        "heroes" => HEROES,
        "compositions" => "bg_compositions_last_patch",
        "composition-strategies" => "bg_composition_strategies",
        "cards" | "timewarped-cards" => CARDS,
        _ => unreachable!(),
    };
    format!("{provider}_{suffix}")
}

#[derive(Deserialize)]
struct Dataset<T> {
    source_id: String,
    fetched_at: String,
    publication: Publication,
    data: Data<T>,
}
#[derive(Deserialize)]
struct Publication {
    channel: String,
}
#[derive(Deserialize)]
struct Data<T> {
    structured: Structured<T>,
}
#[derive(Deserialize)]
struct Structured<T> {
    source_id: String,
    feed: String,
    filters: Filters,
    payload: Payload<T>,
}
#[derive(Deserialize)]
struct Filters {
    mode: String,
    time_period: String,
    mmr_percentile: u32,
}
#[derive(Deserialize)]
struct Payload<T> {
    #[serde(rename = "lastUpdateDate")]
    updated: String,
    #[serde(flatten)]
    rows: T,
}

impl<T> Dataset<T> {
    fn verified(self, provider: &str, feed: &str, stamp: Stamp) -> Result<T, Failure> {
        let data = self.data.structured;
        let f = data.filters;
        if self.source_id != source(provider, feed)
            || data.source_id != self.source_id
            || self.publication.channel != "stable"
            || data.feed != feed
            || f.mode != "solo"
            || f.time_period != "last-patch"
            || f.mmr_percentile != 100
            || OffsetDateTime::parse(&self.fetched_at, &Rfc3339)? != stamp.fetched
            || OffsetDateTime::parse(&data.payload.updated, &Rfc3339)? != stamp.updated
        {
            return Err("Manacost snapshot changed during refresh".into());
        }
        Ok(data.payload.rows)
    }
}

fn page<T: DeserializeOwned>(
    client: &Client,
    feed: &str,
    offset: usize,
    patch: &LivePatch,
) -> Result<(Stamp, Vec<T>), Failure> {
    let limit = if matches!(feed, "timewarped-cards" | "compositions") {
        200
    } else {
        1
    };
    let url = format!(
        "{}?period=last-patch&mmr=100&limit={limit}&offset={offset}",
        client.route(feed)
    );
    let page: Page<T> = get_json(&client.http, &url)?;
    let stamp = page.meta.check(
        &client.provider,
        feed,
        offset,
        patch,
        OffsetDateTime::now_utc(),
    )?;
    if page.data.len() != stamp.count.saturating_sub(offset).min(limit) {
        return Err("Incomplete Manacost page".into());
    }
    Ok((stamp, page.data))
}

// The list endpoints omit placement distributions and turn splits. Fetch the
// corresponding public snapshot once per revision instead of one GET per ID.
fn dataset<T: DeserializeOwned>(
    client: &Client,
    feed: &str,
    patch: &LivePatch,
    previous: Option<Stamp>,
) -> Result<Option<(Stamp, T)>, Failure> {
    let (stamp, _) = page::<serde::de::IgnoredAny>(client, feed, 0, patch)?;
    if previous == Some(stamp) {
        return Ok(None);
    }
    let raw: Dataset<T> = get_json(
        &client.http,
        &format!("{API}/datasets/{}", source(&client.provider, feed)),
    )?;
    Ok(Some((stamp, raw.verified(&client.provider, feed, stamp)?)))
}

#[derive(Deserialize)]
struct Heroes {
    #[serde(rename = "heroStats")]
    rows: Vec<Hero>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Hero {
    hero_card_id: String,
    placement_distribution: Vec<Place>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Place {
    rank: usize,
    total_matches: u32,
}

fn distribution(places: Vec<Place>) -> Option<Results> {
    let mut counts = [None; 8];
    for place in places {
        let slot = counts.get_mut(place.rank.checked_sub(1)?)?;
        if slot.replace(place.total_matches).is_some() {
            return None;
        }
    }
    if counts.contains(&None) {
        return None;
    }
    Results::from_places(counts.map(Option::unwrap))
}

pub(crate) struct HeroTable {
    pub(crate) rows: HashMap<String, Results>,
    pub(crate) baseline: f64,
}
impl Heroes {
    fn parse(self, stamp: Stamp) -> Result<HeroTable, Failure> {
        let mut rows = HashMap::new();
        let mut seen = HashSet::new();
        for hero in self.rows {
            if hero.hero_card_id.is_empty() || !seen.insert(hero.hero_card_id.clone()) {
                return Err("Invalid Manacost hero ID".into());
            }
            if let Some(r) = distribution(hero.placement_distribution) {
                rows.insert(hero.hero_card_id, r);
            }
        }
        if seen.len() != stamp.count || rows.is_empty() {
            return Err("Incomplete Manacost heroes".into());
        }
        let games = rows.values().map(|r| f64::from(r.games)).sum::<f64>();
        let baseline = rows
            .values()
            .map(|r| r.avg() * f64::from(r.games))
            .sum::<f64>()
            / games;
        Ok(HeroTable { rows, baseline })
    }
}

#[derive(Deserialize)]
struct Cards {
    #[serde(rename = "cardStats")]
    rows: Vec<Card>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Card {
    card_id: String,
    turn_stats: Vec<Turn>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Turn {
    turn: Option<u32>,
    total_played: u32,
    total_other: u32,
    average_placement: Option<f64>,
    average_placement_other: Option<f64>,
}
fn placement(v: Option<f64>) -> Option<f64> {
    v.filter(|x| (1.0..=8.).contains(x))
}
impl Cards {
    fn parse(self, stamp: Stamp, aliases: &Aliases) -> Result<Arc<ByTurn>, Failure> {
        let pool: HashSet<_> = aliases.pool.iter().map(|p| p.id.as_str()).collect();
        let mut seen = HashSet::new();
        let mut rows = HashMap::new();
        for card in self.rows {
            let id = card.card_id;
            if id.is_empty() || !seen.insert(id.clone()) {
                return Err("Invalid Manacost card ID".into());
            }
            if !pool.contains(id.as_str()) {
                continue;
            }
            let Some(face) = aliases.faces.get(&id) else {
                continue;
            };
            let mut turns = HashMap::new();
            for t in card.turn_stats {
                let Some(turn) = t.turn.filter(|&n| n > 0) else {
                    continue;
                };
                if t.total_played < 100 || t.total_other < 100 {
                    continue;
                }
                let Some((avg, other)) =
                    placement(t.average_placement).zip(placement(t.average_placement_other))
                else {
                    continue;
                };
                if turns
                    .insert(turn, Delta::new(other - avg, t.total_played, t.total_other))
                    .is_some()
                {
                    return Err("Duplicate Manacost card turn".into());
                }
            }
            if !turns.is_empty() {
                rows.insert(id, (face.tier, turns));
            }
        }
        if seen.len() != stamp.count || rows.is_empty() {
            return Err("Incomplete Manacost cards".into());
        }
        Ok(Arc::new(rows))
    }
}

#[derive(Deserialize)]
struct Summary {
    id: String,
    average_placement: Option<f64>,
    sample_size: Option<u32>,
}
type Averages = HashMap<String, (f64, u32)>;
struct Warps {
    rows: Averages,
    baseline: f64,
}
fn summaries(client: &Client, patch: &LivePatch, feed: &str) -> Result<(Stamp, Averages), Failure> {
    let (stamp, mut cards) = page::<Summary>(client, feed, 0, patch)?;
    while cards.len() < stamp.count {
        let (next, chunk) = page(client, feed, cards.len(), patch)?;
        if next != stamp {
            return Err("Manacost snapshot changed between pages".into());
        }
        cards.extend(chunk);
    }
    let mut seen = HashSet::new();
    let mut rows = HashMap::new();
    for card in cards {
        if card.id.is_empty() || !seen.insert(card.id.clone()) {
            return Err("Invalid Manacost summary ID".into());
        }
        if let Some((avg, n)) =
            placement(card.average_placement).zip(card.sample_size.filter(|&n| n >= 100))
        {
            rows.insert(card.id, (avg, n));
        }
    }
    if rows.is_empty() {
        return Err("Empty Manacost summary".into());
    }
    Ok((stamp, rows))
}
fn weighted_average(rows: &Averages) -> f64 {
    let n = rows.values().map(|&(_, n)| f64::from(n)).sum::<f64>();
    rows.values()
        .map(|&(avg, n)| avg * f64::from(n))
        .sum::<f64>()
        / n
}

fn warps(client: &Client, patch: &LivePatch) -> Result<(Stamp, Warps), Failure> {
    let (stamp, rows) = summaries(client, patch, "timewarped-cards")?;
    let baseline = weighted_average(&rows);
    Ok((stamp, Warps { rows, baseline }))
}

type Snapshot<T> = Option<(Stamp, T)>;
enum Update {
    Unavailable,
    Heroes(Result<Snapshot<HeroTable>, Failure>),
    Minions(Result<Snapshot<Arc<ByTurn>>, Failure>),
    Timewarp(Result<Snapshot<Warps>, Failure>),
    Builds(Result<Snapshot<Arc<Builds>>, Failure>),
}

#[derive(Default)]
pub(crate) struct Feed {
    request: Option<(u32, LivePatch, Instant)>,
    pending: Option<Receiver<Update>>,
    heroes: Snapshot<HeroTable>,
    cards: Snapshot<Arc<ByTurn>>,
    warp: Snapshot<Warps>,
    builds: Snapshot<Arc<Builds>>,
    community: Option<OffsetDateTime>,
    pub(crate) minions: Option<MinionMeta>,
    pub(crate) timewarp: Option<TimewarpMeta>,
}

fn receive<T>(target: &mut Snapshot<T>, result: Result<Snapshot<T>, Failure>) -> bool {
    match result {
        Ok(None) => false,
        Ok(Some(new)) => {
            *target = Some(new);
            true
        }
        Err(e) => {
            log_error!("Manacost: {e}");
            target.take().is_some()
        }
    }
}

impl Feed {
    pub(crate) fn builds(&self) -> Option<Arc<Builds>> {
        self.builds.as_ref().map(|(_, a)| a.clone())
    }
    pub(crate) fn heroes(&self) -> Option<(time::Date, &HeroTable)> {
        self.heroes
            .as_ref()
            .map(|(stamp, h)| (stamp.updated.date(), h))
    }
    pub(crate) fn loading(&self) -> bool {
        self.pending.is_some() && self.heroes.is_none()
    }

    pub(crate) fn status(&self) -> Option<String> {
        if self.heroes.is_none()
            && self.cards.is_none()
            && self.warp.is_none()
            && self.builds.is_none()
        {
            return self
                .request
                .as_ref()
                .filter(|_| self.pending.is_none())
                .map(|_| tr!("Manacost · нет свежих данных", "Manacost · no fresh data").into());
        }
        let count = |v: Option<(Stamp, usize)>| {
            v.map_or_else(
                || "—".into(),
                |(s, n)| format!("{n} ({})", s.updated.date()),
            )
        };
        let heroes = count(self.heroes.as_ref().map(|(s, h)| (*s, h.rows.len())));
        let minions = count(self.cards.as_ref().map(|(s, m)| (*s, m.len())));
        let warp = count(self.warp.as_ref().map(|(s, w)| (*s, w.rows.len())));
        let builds = count(self.builds.as_ref().map(|(s, b)| (*s, b.rows.len())));
        Some(tf!(
            "Manacost · Героев — {heroes} · Существ — {minions} · Timewarp — {warp} · Сборок — {builds}",
            "Manacost · {heroes} heroes · {minions} minions · {warp} Timewarp cards · {builds} builds"
        ))
    }

    fn merge(&mut self, tc: Option<&Report>) {
        self.community = tc.map(|r| r.builds.fetched_at);
        let mut minions = tc.map(|r| r.minions.clone()).unwrap_or_default();
        minions.manacost = self
            .cards
            .as_ref()
            .map(|(s, rows)| (s.updated.date(), rows.clone()));
        self.minions =
            (minions.manacost.is_some() || !minions.by_card.is_empty()).then_some(minions);
        let mut timewarp = tc.map(|r| r.timewarp.clone()).unwrap_or_default();
        if let Some((_, w)) = &self.warp {
            for (id, &(avg, n)) in &w.rows {
                timewarp
                    .entry(id.clone())
                    .or_default()
                    .add_manacost(avg, n, w.baseline);
            }
        }
        self.timewarp = (!timewarp.is_empty()).then_some(timewarp);
    }

    pub(crate) fn poll(
        &mut self,
        build: Option<u32>,
        patch: Option<&LivePatch>,
        aliases: Option<&Arc<Aliases>>,
        tc: Option<&Report>,
    ) {
        let (Some(build), Some(patch)) = (build.filter(|b| *b != 0), patch) else {
            *self = Self::default();
            return;
        };
        if self
            .request
            .as_ref()
            .is_some_and(|(b, p, _)| *b != build || p != patch)
        {
            *self = Self::default();
        }
        let mut changed = self.community != tc.map(|r| r.builds.fetched_at);
        while let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Update::Unavailable) => {
                    self.heroes = None;
                    self.cards = None;
                    self.warp = None;
                    self.builds = None;
                    changed = true;
                }
                Ok(Update::Heroes(r)) => {
                    receive(&mut self.heroes, r);
                }
                Ok(Update::Minions(r)) => changed |= receive(&mut self.cards, r),
                Ok(Update::Timewarp(r)) => changed |= receive(&mut self.warp, r),
                Ok(Update::Builds(r)) => {
                    receive(&mut self.builds, r);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.pending = None,
            }
        }
        let now = OffsetDateTime::now_utc();
        self.heroes.take_if(|(s, _)| now - s.updated > MAX_AGE);
        self.builds.take_if(|(s, _)| now - s.updated > MAX_AGE);
        changed |= self
            .cards
            .take_if(|(s, _)| now - s.updated > MAX_AGE)
            .is_some();
        changed |= self
            .warp
            .take_if(|(s, _)| now - s.updated > MAX_AGE)
            .is_some();
        if changed {
            self.merge(tc);
        }
        if self.pending.is_some()
            || self
                .request
                .as_ref()
                .is_some_and(|(_, _, t)| t.elapsed() < Duration::from_secs(600))
        {
            return;
        }
        let Some(aliases) = aliases.filter(|a| !a.pool.is_empty()).cloned() else {
            return;
        };
        self.request = Some((build, patch.clone(), Instant::now()));
        let heroes = self.heroes.as_ref().map(|(stamp, _)| *stamp);
        let cards = self.cards.as_ref().map(|(stamp, _)| *stamp);
        let patch = patch.clone();
        let (tx, rx) = mpsc::channel();
        if thread::Builder::new()
            .name("manacost".into())
            .spawn(move || {
                let client = match Client::connect() {
                    Ok(c) => c,
                    Err(e) => {
                        log_error!("Manacost catalogue: {e}");
                        let _ = tx.send(Update::Unavailable);
                        return;
                    }
                };
                let h = dataset::<Heroes>(&client, "heroes", &patch, heroes)
                    .and_then(|v| v.map(|(s, h)| h.parse(s).map(|h| (s, h))).transpose());
                if tx.send(Update::Heroes(h)).is_err() {
                    return;
                }
                let m = dataset::<Cards>(&client, "cards", &patch, cards).and_then(|v| {
                    v.map(|(s, m)| m.parse(s, &aliases).map(|m| (s, m)))
                        .transpose()
                });
                if tx.send(Update::Minions(m)).is_err() {
                    return;
                }
                if tx
                    .send(Update::Timewarp(warps(&client, &patch).map(Some)))
                    .is_err()
                {
                    return;
                }
                let _ = tx.send(Update::Builds(
                    builds::load(&client, &patch, &aliases).map(Some),
                ));
            })
            .is_ok()
        {
            self.pending = Some(rx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hero_stats::read_cache, recruit::RecruitCard};
    use serde_json::json;
    use std::path::Path;

    fn patch() -> LivePatch {
        LivePatch {
            period_start: 1_000,
            patch_version: "37.2.2".into(),
        }
    }
    fn stamp() -> Stamp {
        let updated = OffsetDateTime::from_unix_timestamp(10).unwrap();
        Stamp {
            updated,
            fetched: updated,
            count: 1,
        }
    }

    #[test]
    fn catalogue_requires_one_unambiguous_safe_solo_route() {
        let row = |site: &str| Source {
            id: format!("{site}_{HEROES}"),
            site: site.into(),
            category: "battlegrounds".into(),
        };
        let mut catalogue = Catalogue {
            data: vec![row("../unexpected")],
        };
        assert!(catalogue.provider().is_err());
        catalogue.data.push(row("sample"));
        assert_eq!(catalogue.provider().unwrap(), "sample");
        catalogue.data.push(row("another"));
        assert!(catalogue.provider().is_err());
    }

    #[test]
    fn rejects_stale_wrong_slice_or_previous_patch_and_mixed_revisions() {
        let mut meta:Meta=serde_json::from_value(json!({
            "source_id":"sample_bg_heroes_solo_mmr_100_last_patch","feed":"heroes","provider":"sample","mode":"solo","period":"last-patch",
            "mmr_percentile":100,"offset":0,"count":1,"fetched_at":"1970-01-01T00:00:10Z",
            "updated_at":"1970-01-01T00:00:10Z","stale":false
        })).unwrap();
        let check = |m: &Meta| m.check("sample", "heroes", 0, &patch(), stamp().updated);
        assert!(check(&meta).is_ok());
        assert!(
            meta.check("other", "heroes", 0, &patch(), stamp().updated)
                .is_err()
        );
        meta.stale = true;
        assert!(check(&meta).is_err());
        meta.stale = false;
        meta.mode = "duos".into();
        assert!(check(&meta).is_err());
        meta.mode = "solo".into();
        assert!(
            meta.check(
                "sample",
                "heroes",
                0,
                &patch(),
                stamp().updated + time::Duration::days(3)
            )
            .is_err()
        );
        meta.updated_at = "1970-01-01T00:00:00Z".into();
        assert!(check(&meta).is_err());
        let raw:Dataset<Heroes> = serde_json::from_value(json!({
            "source_id":"sample_bg_heroes_solo_mmr_100_last_patch","fetched_at":"1970-01-01T00:00:11Z","publication":{"channel":"stable"},
            "data":{"structured":{"source_id":"sample_bg_heroes_solo_mmr_100_last_patch","feed":"heroes",
              "filters":{"mode":"solo","time_period":"last-patch","mmr_percentile":100},
              "payload":{"heroStats":[],"lastUpdateDate":"1970-01-01T00:00:10Z"}}}
        })).unwrap();
        assert!(raw.verified("sample", "heroes", stamp()).is_err());
    }

    #[test]
    fn percentages_use_histogram_counts_and_reject_duplicate_ranks() {
        let places = || {
            (1..=8)
                .rev()
                .map(|rank| Place {
                    rank,
                    total_matches: 10,
                })
                .collect::<Vec<_>>()
        };
        let r = distribution(places()).unwrap();
        assert_eq!(
            (r.games, r.avg(), r.top4(), r.first()),
            (80, 4.5, 50., 12.5)
        );
        let mut duplicate = places();
        duplicate[0].rank = 1;
        assert!(distribution(duplicate).is_none());
        assert!(Results::from_places([u32::MAX; 8]).is_none());
    }

    #[test]
    fn shop_combines_only_the_matching_turn_and_keeps_samples_separate() {
        let aliases: Aliases = serde_json::from_value(json!({
            "skins":{}, "names":{}, "pool":[{"id":"M","races":[]}],
            "faces":{"M":{"name":"Minion","tier":2,"text":"","tribe":"","health_price":false}}
        }))
        .unwrap();
        let cards: Cards = serde_json::from_value(json!({"cardStats":[{"cardId":"M","turnStats":[
            {"turn":null,"totalPlayed":500,"totalOther":500,"averagePlacement":2.0,"averagePlacementOther":4.0},
            {"turn":3,"totalPlayed":500,"totalOther":500,"averagePlacement":4.5,"averagePlacementOther":4.0},
            {"turn":4,"totalPlayed":500,"totalOther":99,"averagePlacement":4.5,"averagePlacementOther":4.0}
        ]}]})).unwrap();
        let mut feed = Feed {
            cards: Some((stamp(), cards.parse(stamp(), &aliases).unwrap())),
            ..Default::default()
        };
        feed.merge(None);
        let meta = feed.minions.as_mut().unwrap();
        let mut card = RecruitCard {
            card_id: Some("M".into()),
            tavern_tier: Some(2),
            ..Default::default()
        };
        assert!(meta.signal(&card, 3).unwrap().weight() < 0.);
        assert!(meta.signal(&card, 4).is_none());
        meta.by_card
            .insert("M".into(), (2, Delta::new(0.5, 500, 500)));
        assert_eq!(meta.signal(&card, 3).unwrap().weight(), 0.);
        assert!(meta.signal(&card, 4).unwrap().weight() > 0.);
        card.tavern_tier = Some(1);
        assert!(meta.signal(&card, 3).is_none());
        feed.poll(None, None, None, None);
        assert!(feed.cards.is_none() && feed.minions.is_none());
    }

    #[test]
    #[ignore = "requires Manacost, live patch and the local card catalogue"]
    fn live_manacost() -> Result<(), Failure> {
        let client = Client::connect()?;
        let patch = LivePatch::fetch(&client.http)?;
        let aliases: Aliases = read_cache(Some(Path::new("target/release/bg-names-258741.json")))
            .ok_or("missing catalogue")?;
        let (stamp, h) = dataset::<Heroes>(&client, "heroes", &patch, None)?.unwrap();
        let h = h.parse(stamp)?;
        println!("{} heroes, mean {:.2}", h.rows.len(), h.baseline);
        let (stamp, m) = dataset::<Cards>(&client, "cards", &patch, None)?.unwrap();
        let m = m.parse(stamp, &aliases)?;
        println!("{} minions with turn data", m.len());
        let (_, w) = warps(&client, &patch)?;
        println!("{} Timewarp, mean {:.2}", w.rows.len(), w.baseline);
        let (_, builds) = builds::load(&client, &patch, &aliases)?;
        println!("{} compatible Manacost builds", builds.rows.len());
        assert!(builds.rows.iter().any(|b| b.tier.is_some()));
        assert!(h.rows.len() > 50 && m.len() > 100 && w.rows.len() > 50);
        Ok(())
    }
}
