//! Read-only TavernCompass v4 streams. Only contact the configured node,
//! never peers or URLs supplied in the response.
mod details;
pub(crate) mod guides;
mod translate;
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    path::Path,
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use time::{Date, OffsetDateTime, format_description::well_known::Rfc3339};
use ureq::Agent;

use crate::{
    compositions::Builds,
    hero_advice::HeroAdvice,
    hero_stats::{Aliases, cache_folder, persist_cache, read_cache},
    minion_meta::{Delta, MinionMeta},
    stats_http::{Failure, LivePatch, agent, get_json},
    timewarp::TimewarpStats,
};

const ROOT: &str = "https://bg.lihan3238.com/api/v4";
const TILE: usize = 256;
const MAX_TILES: usize = 8;
pub(crate) const SAMPLE: u32 = 20;
const MAX_AGE: time::Duration = time::Duration::days(2);

#[derive(Deserialize)]
struct Node {
    software: String,
    key: String,
    logs: Vec<Log>,
}

#[derive(Deserialize)]
struct Log {
    key: String,
    game: Vec<serde_json::Value>,
    #[serde(default)]
    post: Vec<serde_json::Value>,
    #[serde(default)]
    trace: Vec<serde_json::Value>,
}

#[derive(Deserialize, Serialize)]
struct Game {
    build: String,
    day: String,
    mode: String,
    lobby: String,
    hero: String,
    place: Option<u8>,
    lobby_heroes: Vec<Opponent>,
    #[serde(default)]
    picks: Vec<Pick>,
    #[serde(default)]
    turn_log: Vec<Turn>,
    #[serde(default)]
    my_boards: HashMap<u8, Vec<String>>,
}

#[derive(Deserialize, Serialize)]
struct Opponent {
    hero: String,
    place: Option<u8>,
    #[serde(default)]
    boards: HashMap<u8, Vec<String>>,
}

#[derive(Deserialize, Serialize)]
struct Pick {
    category: String,
    picked: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct Turn {
    turn: u32,
    tier: i32,
}

fn decode_rows<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    expected: usize,
    max: usize,
) -> Result<Vec<T>, Failure> {
    use std::io::{BufRead, BufReader};
    let reader = lzma_rust2::Lzma2Reader::new(bytes, 1 << 23, None);
    let mut input = BufReader::new(reader);
    let mut result = Vec::new();
    let mut line = Vec::new();
    for i in 0..expected {
        line.clear();
        input
            .by_ref()
            .take(max as u64 + 2)
            .read_until(b'\n', &mut line)?;
        let newline = line.last() == Some(&b'\n');
        if newline {
            line.pop();
        }
        if line.is_empty() || line.len() > max || newline != (i + 1 < expected) {
            return Err("Invalid TavernCompass packet size".into());
        }
        if line.len() == 64 && line.iter().all(u8::is_ascii_hexdigit) {
            continue;
        }
        result.push(serde_json::from_slice(&line)?);
    }
    Ok(result)
}

struct Source<'a> {
    http: &'a Agent,
    cache: Option<&'a Path>,
    key: String,
    log: Log,
}
impl<'a> Source<'a> {
    fn connect(http: &'a Agent, cache: Option<&'a Path>) -> Result<Self, Failure> {
        let node: Node = get_json(http, &format!("{ROOT}/node.bin"))?;
        let key = node.key;
        if node.software != "TavernCompass/4"
            || key.len() != 64
            || !key.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("Unexpected TavernCompass node".into());
        }
        let log = node
            .logs
            .into_iter()
            .find(|l| l.key == key)
            .ok_or("Missing TavernCompass log")?;
        Ok(Self {
            http,
            cache,
            key,
            log,
        })
    }
    fn stream<T: serde::de::DeserializeOwned + Serialize>(
        &self,
        kind: &str,
        decode: impl Fn(&[u8], usize) -> Result<Vec<T>, Failure>,
    ) -> Result<Vec<T>, Failure> {
        let (info, tile_size, max_tiles) = match kind {
            "game" => (&self.log.game, TILE, MAX_TILES),
            "trace" => (&self.log.trace, 64, 32),
            "post" => (&self.log.post, TILE, 16),
            _ => unreachable!(),
        };
        let total = info
            .first()
            .and_then(|v| v.as_u64())
            .filter(|&n| n <= u32::MAX as u64)
            .ok_or("Invalid TavernCompass count")? as usize;
        let end = total.div_ceil(tile_size);
        let mut result = vec![];
        for tile in end.saturating_sub(max_tiles)..end {
            let count = tile_size.min(total - tile * tile_size);
            let path = self.cache.map(|p| {
                p.join(format!(
                    "tc-v4-{}-{}-{tile}.json",
                    if kind == "trace" { "trace2" } else { kind },
                    self.key
                ))
            });
            if let Some((_, rows)) = read_cache::<(usize, Vec<T>)>(path.as_deref())
                .filter(|(n, rows)| *n == count && rows.len() <= count)
            {
                result.extend(rows);
                continue;
            }
            let url = format!("{ROOT}/items/{}/{kind}/{tile}/0-{count}.bin", self.key);
            let bytes = self
                .http
                .get(&url)
                .call()?
                .body_mut()
                .with_config()
                .limit(8 * 1024 * 1024)
                .read_to_vec()?;
            let rows = decode(&bytes, count)?;
            if let Some(path) = path
                && let Err(e) = persist_cache(&path, &(count, &rows))
            {
                log_error!("TavernCompass cache: {e}");
            }
            result.extend(rows);
        }
        Ok(result)
    }
    fn games(&self) -> Result<Vec<Game>, Failure> {
        self.stream("game", |b, n| decode_rows(b, n, 32768))
    }
    fn posts(&self) -> Result<Vec<guides::Post>, Failure> {
        self.stream("post", |b, n| decode_rows(b, n, 10240))
    }
    fn traces(&self) -> Result<Vec<details::Usage>, Failure> {
        self.stream("trace", |b, n| {
            Ok(decode_rows::<details::Record>(b, n, 1 << 20)?
                .into_iter()
                .filter_map(details::Record::compact)
                .collect())
        })
    }
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Results {
    pub(crate) games: u32,
    sum: u32,
    top4: u32,
    first: u32,
}

impl Results {
    pub(crate) fn from_places(counts: [u32; 8]) -> Option<Self> {
        let games = counts.iter().try_fold(0u32, |n, &v| n.checked_add(v))?;
        if !(SAMPLE..=u32::MAX / 8).contains(&games) {
            return None;
        }
        Some(Self {
            games,
            sum: counts.iter().zip(1..=8).map(|(n, rank)| n * rank).sum(),
            top4: counts[..4].iter().sum(),
            first: counts[0],
        })
    }
    fn add(&mut self, place: u8) {
        self.games += 1;
        self.sum += u32::from(place);
        self.top4 += u32::from(place <= 4);
        self.first += u32::from(place == 1);
    }
    pub(crate) fn avg(self) -> f64 {
        self.sum as f64 / self.games as f64
    }
    pub(crate) fn tier(self) -> Option<&'static str> {
        if self.games < 50 {
            return None;
        }
        Some(guides::tier(self.relative(4.5)))
    }
    pub(crate) fn relative(self, baseline: f64) -> f64 {
        let n = f64::from(self.games);
        (self.avg() - baseline) * n / (n + 40.)
    }
    pub(crate) fn top4(self) -> f64 {
        100. * self.top4 as f64 / self.games as f64
    }
    pub(crate) fn first(self) -> f64 {
        100. * self.first as f64 / self.games as f64
    }
}

pub(crate) struct Report {
    pub(crate) builds: Arc<Builds>,
    pub(crate) details: HashMap<String, HeroAdvice>,
    pub(crate) through: Date,
    pub(crate) heroes: HashMap<String, Results>,
    pub(crate) timewarp: HashMap<String, TimewarpStats>,
    pub(crate) minions: MinionMeta,
}

impl Game {
    fn complete(&self) -> bool {
        let places = std::iter::once(self.place).chain(self.lobby_heroes.iter().map(|h| h.place));
        self.lobby_heroes.len() == 7
            && places
                .flatten()
                .filter(|p| (1..=8).contains(p))
                .collect::<HashSet<_>>()
                .len()
                == 8
    }

    fn date(&self) -> Option<Date> {
        Some(
            OffsetDateTime::parse(&format!("{}T00:00:00Z", self.day), &Rfc3339)
                .ok()?
                .date(),
        )
    }
}

fn aggregate(
    mut rows: Vec<Game>,
    build: u32,
    patch: &LivePatch,
    aliases: &Aliases,
    now: OffsetDateTime,
    mut builds: Vec<crate::compositions::Build>,
) -> Result<(Report, Vec<Game>), Failure> {
    let start = patch.start(now)?.date();
    let build = build.to_string();
    let mut through = start;
    let mut seen = HashSet::new();
    rows.retain(|row| {
        if row.build != build || row.mode != "solo" || row.lobby.len() != 16 || !row.complete() {
            return false;
        }
        let Some(day) = row.date() else { return false };
        if day <= start || day > now.date() || !seen.insert(row.lobby.clone()) {
            return false;
        }
        through = through.max(day);
        true
    });
    if now.date() - through > MAX_AGE || rows.is_empty() {
        return Err("No recent TavernCompass Solo data".into());
    }
    rows.retain(|g| (through - g.date().unwrap()).whole_days() < 28);
    let mut heroes = HashMap::<String, Results>::new();
    let mut picks = HashMap::<String, Results>::new();
    let mut boards = Boards::default();
    for row in &rows {
        let place = row.place.unwrap();
        let players = std::iter::once((&row.hero, place, &row.my_boards, true)).chain(
            row.lobby_heroes
                .iter()
                .map(|h| (&h.hero, h.place.unwrap(), &h.boards, false)),
        );
        for (hero, place, observations, own) in players {
            heroes
                .entry(aliases.base_hero(hero).to_owned())
                .or_default()
                .add(place);
            boards.add(observations, place, own);
        }
        let cards: HashSet<_> = row
            .picks
            .iter()
            .filter(|p| p.category == "timewarp")
            .flat_map(|p| &p.picked)
            .collect();
        for id in cards {
            picks.entry(id.clone()).or_default().add(place);
        }
    }
    heroes.retain(|_, r| r.games >= SAMPLE);

    guides::rate(&mut builds, &rows, aliases, through);
    let report = Report {
        through,
        heroes,
        builds: Arc::new(Builds {
            rows: builds,
            patch: patch.clone(),
            fetched_at: now,
        }),
        details: details::aggregate(&rows, &[], aliases),
        timewarp: picks
            .into_iter()
            .filter(|(_, r)| r.games >= SAMPLE)
            .map(|(id, r)| (id, TimewarpStats::community(r.avg(), r.games)))
            .collect(),
        minions: MinionMeta {
            through: Some(through),
            by_card: boards.signals(aliases),
            ..Default::default()
        },
    };
    Ok((report, rows))
}

// Opponents are only observed during encounters. Compare them separately
// from uploaders, whose boards are recorded on every turn.
type Cohort = (u8, bool);

#[derive(Default)]
struct Exposure {
    first: Results,
    present: Results,
}

#[derive(Default)]
struct Boards {
    totals: HashMap<Cohort, Results>,
    present: HashMap<String, HashMap<Cohort, Exposure>>,
}

impl Boards {
    fn add(&mut self, boards: &HashMap<u8, Vec<String>>, place: u8, own: bool) {
        let mut ordered: Vec<_> = boards.iter().collect();
        ordered.sort_unstable_by_key(|(turn, _)| **turn);
        let mut seen = HashSet::new();
        for (&turn, cards) in ordered {
            let cohort = (turn, own);
            self.totals.entry(cohort).or_default().add(place);
            for id in cards.iter().collect::<HashSet<_>>() {
                let first = seen.insert(id);
                let exposure = self
                    .present
                    .entry(id.clone())
                    .or_default()
                    .entry(cohort)
                    .or_default();
                exposure.present.add(place);
                if first {
                    exposure.first.add(place);
                }
            }
        }
    }

    fn signals(&self, aliases: &Aliases) -> HashMap<String, (u8, Delta)> {
        let mut out = HashMap::new();
        for card in &aliases.pool {
            let Some(turns) = self.present.get(&card.id) else {
                continue;
            };
            let mut delta = 0.;
            let mut games = 0;
            let mut min_controls = u32::MAX;
            for (turn, exposure) in turns {
                let total = self.totals[turn];
                let others = total.games - exposure.present.games;
                let with = exposure.first;
                if others >= 100 && with.games > 0 {
                    min_controls = min_controls.min(others);
                    let baseline = (total.sum - exposure.present.sum) as f64 / others as f64;
                    delta += (baseline - with.avg()) * with.games as f64;
                    games += with.games;
                }
            }
            if games >= 100
                && let Some(face) = aliases.faces.get(&card.id)
            {
                out.insert(
                    card.id.clone(),
                    (
                        face.tier,
                        Delta::new(delta / games as f64, games, min_controls),
                    ),
                );
            }
        }
        out
    }
}

#[derive(Default)]
pub(crate) struct Feed {
    request: Option<(u32, LivePatch, Instant)>,
    translation: Option<Arc<()>>,
    pending: Option<Receiver<Result<Update, Failure>>>,
    pub(crate) error: Option<String>,
    pub(crate) builds: Option<Arc<Builds>>,
    pub(crate) current: Option<Report>,
}

enum Update {
    Guides(Arc<Builds>),
    Games(Report),
    Details(HashMap<String, HeroAdvice>),
}
impl Feed {
    pub(crate) fn loading(&self) -> bool {
        self.pending.is_some() && self.current.is_none()
    }

    pub(crate) fn poll(
        &mut self,
        needed: bool,
        build: Option<u32>,
        patch: Option<&LivePatch>,
        catalogue: Option<&Arc<Aliases>>,
        auto_translate: bool,
    ) {
        let (true, Some(build), Some(patch)) = (needed, build.filter(|v| *v != 0), patch) else {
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
        if !auto_translate {
            self.translation = None;
        } else if self.translation.is_none() {
            self.request = None;
        }
        while let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Ok(Update::Games(data))) => {
                    self.builds = Some(data.builds.clone());
                    self.current = Some(data);
                    self.error = None;
                }
                Ok(Ok(Update::Details(data))) => {
                    if let Some(r) = &mut self.current {
                        r.details = data;
                    }
                }
                Ok(Ok(Update::Guides(g))) => {
                    if self.current.is_none() {
                        self.builds = Some(g);
                    }
                }
                Ok(Err(e)) => {
                    log_error!("TavernCompass: {e}");
                    self.error = Some(e.to_string());
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.pending = None,
            }
        }
        if self
            .current
            .as_ref()
            .is_some_and(|r| OffsetDateTime::now_utc().date() - r.through > MAX_AGE)
        {
            self.current = None;
            self.builds = None;
            self.request = None;
        }
        if self
            .request
            .as_ref()
            .is_some_and(|(_, _, t)| t.elapsed() < Duration::from_secs(600))
        {
            return;
        }
        let Some(aliases) = catalogue.filter(|a| !a.pool.is_empty()).cloned() else {
            return;
        };
        self.request = Some((build, patch.clone(), Instant::now()));
        self.translation = auto_translate.then(|| Arc::new(()));
        let permission = self
            .translation
            .as_ref()
            .map(Arc::downgrade)
            .unwrap_or_default();
        let patch = patch.clone();
        let (tx, rx) = mpsc::channel();
        if thread::Builder::new()
            .name("tavern-compass".into())
            .spawn(move || {
                let http = agent();
                let cache = cache_folder();
                let publish = |rows| {
                    let _ = tx.send(Ok(Update::Guides(Arc::new(Builds {
                        rows,
                        patch: patch.clone(),
                        fetched_at: OffsetDateTime::now_utc(),
                    }))));
                };
                let empty = HashMap::new();
                publish(guides::catalogue(
                    None,
                    &aliases,
                    &patch.patch_version,
                    &empty,
                ));
                let load = || -> Result<(), Failure> {
                    let source = Source::connect(&http, cache.as_deref())?;
                    let posts = source
                        .posts()
                        .map_err(|e| log_error!("TavernCompass guides: {e}"))
                        .ok();
                    let zh = if posts.as_deref().is_some_and(guides::needs_chinese) {
                        crate::hero_stats::chinese_names(build).unwrap_or_default()
                    } else {
                        HashMap::new()
                    };
                    let builds =
                        guides::catalogue(posts.as_deref(), &aliases, &patch.patch_version, &zh);
                    if posts.is_some() {
                        publish(builds.clone());
                        translate::start(&builds, aliases.clone(), zh, cache.clone(), permission);
                    }
                    let (data, rows) = aggregate(
                        source.games()?,
                        build,
                        &patch,
                        &aliases,
                        OffsetDateTime::now_utc(),
                        builds,
                    )?;
                    if tx.send(Ok(Update::Games(data))).is_ok() {
                        match source.traces() {
                            Ok(traces) => {
                                let _ = tx.send(Ok(Update::Details(details::aggregate(
                                    &rows, &traces, &aliases,
                                ))));
                            }
                            Err(e) => log_error!("TavernCompass traces: {e}"),
                        }
                    }
                    Ok(())
                };
                if let Err(e) = load() {
                    let _ = tx.send(Err(e));
                }
            })
            .is_ok()
        {
            self.pending = Some(rx);
        } else {
            self.error = Some("TavernCompass worker unavailable".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn game(id: usize) -> Game {
        serde_json::from_value(json!({
            "build":"42", "day":"2026-12-30", "mode":"solo", "lobby": format!("{id:016x}"),
            "hero":"skin", "place":1,
            "lobby_heroes": (2..=8).map(|p| json!({"hero":format!("H{p}"), "place":p})).collect::<Vec<_>>(),
            "picks":[{"category":"timewarp","picked":["T","T"]},{"category":"discover","picked":["D"]}]
        })).unwrap()
    }

    fn patch() -> LivePatch {
        LivePatch {
            patch_version: "test".into(),
            period_start: OffsetDateTime::parse("2026-12-20T14:00:00Z", &Rfc3339)
                .unwrap()
                .unix_timestamp()
                * 1000,
        }
    }

    fn sample(rows: Vec<Game>) -> Result<Report, Failure> {
        let aliases = serde_json::from_value(json!({"skins":{"skin":"base"},"names":{}}))?;
        aggregate(
            rows,
            42,
            &patch(),
            &aliases,
            OffsetDateTime::parse("2026-12-31T02:00:00Z", &Rfc3339)?,
            vec![],
        )
        .map(|r| r.0)
    }

    #[test]
    fn only_unique_complete_current_solo_games_count() {
        let mut rows: Vec<_> = (0..26).map(game).collect();
        rows[20].build = "43".into();
        rows[21].mode = "duos".into();
        rows[22].lobby_heroes[0].place = Some(1);
        rows[23].day = "2026-12-20".into();
        rows[24].day = "2027-01-01".into();
        rows[25].place = None;
        rows.push(game(0));
        let first = &mut rows[0];
        std::mem::swap(&mut first.hero, &mut first.lobby_heroes[6].hero);
        let report = sample(rows).unwrap();
        let r = report.heroes["base"];
        assert_eq!(
            (r.games, r.avg(), r.top4(), r.first()),
            (20, 1.35, 95., 95.)
        );
        assert_eq!(report.heroes["H4"].top4(), 100.);
        assert_eq!(report.heroes["H5"].top4(), 0.);
        assert_eq!(report.timewarp.len(), 1);
        assert!(report.timewarp["T"].label().contains("n=20"));
        assert!(
            sample((0..19).map(game).collect())
                .unwrap()
                .heroes
                .is_empty()
        );
        let mut old: Vec<_> = (0..20).map(game).collect();
        for g in &mut old {
            g.day = "2026-12-28".into();
        }
        assert!(sample(old).is_err());
    }

    #[test]
    fn actions_join_only_qualified_games_and_do_not_repeat_a_power_use() {
        let aliases: Aliases = serde_json::from_value(
            json!({"skins":{"skin":"base"},"names":{},"powers":{"base":{"id":"P"}}}),
        )
        .unwrap();
        let mut rows = vec![];
        let mut traces = vec![];
        for i in 0..=20 {
            let mut g = game(i);
            g.turn_log = vec![Turn { turn: 3, tier: 2 }, Turn { turn: 3, tier: 2 }];
            let mut value = json!({"lobby":g.lobby,"trace":{
            "v":24,"hero":"base","build":"42","place":1,"lacks":[],
            "decisions":[
                {"s":{"turn":3,"me":{"tier":2,"powers":["P"]}},"a":{"k":"buy"}},
                {"s":{},"a":{"k":"power","card":"P"}},
                {"s":{},"a":{"k":"power","card":"P"}},
                {"s":{"me":{"tier":3,"powers":["Q"]}},"a":{"k":"power","card":"Q"}}
            ]}});
            if i % 2 == 0 {
                value["trace"]["decisions"][1]["a"]["k"] = json!("sell");
                value["trace"]["decisions"][2]["a"]["k"] = json!("end");
            }
            let record = |v| {
                serde_json::from_value::<details::Record>(v)
                    .unwrap()
                    .compact()
            };
            traces.push(record(value.clone()).unwrap());
            traces.push(record(value.clone()).unwrap());
            value["trace"]["lacks"] = json!(["plays"]);
            assert!(record(value).is_none());
            if i < 20 {
                rows.push(g);
            }
        }
        let d = details::aggregate(&rows, &traces, &aliases);
        let hero = &d["base"];
        assert_eq!(hero.curve(3).unwrap().num_games, 20);
        let p = hero.power(3, 2).unwrap();
        assert_eq!((p.invoked_rate, p.total_data_points), (50., 20));
        assert!(hero.power(3, 3).is_none());
        let thin = details::aggregate(&rows[..19], &traces, &aliases);
        assert!(thin["base"].power(3, 2).is_none());
        assert!(thin["base"].observed_power(3, 2).is_some());
        assert!(thin["base"].curve(3).is_none());
    }

    #[test]
    fn tier_requires_a_larger_sample_than_placement() {
        let mut r = Results::default();
        for _ in 0..49 {
            r.add(1);
        }
        assert_eq!(r.tier(), None);
        r.add(1);
        assert_eq!(r.tier(), Some("S"));
    }

    #[test]
    fn guide_ratings_count_each_player_once_even_with_golden_duplicates() {
        let aliases:Aliases=serde_json::from_value(json!({"names":{"A":"A","B":"B"},"skins":{},"pool":[{"id":"A","golden":"G","races":[]},{"id":"B","races":[]}]})).unwrap();
        let posts=serde_json::from_value::<Vec<guides::Post>>(json!([{
            "kind":"guide","author":"a","body":"Author: A\nLicense: CC0 1.0\nComp: Test\nCore: A, B\nTribes: Pirates, Undead"
        }])).unwrap();
        let mut builds = guides::catalogue(Some(&posts), &aliases, "37.2.2", &HashMap::new());
        assert_eq!(builds.len(), 1);
        assert!(!builds[0].allowed(&std::collections::BTreeMap::from([(
            "UNDEAD".into(),
            false
        )])));
        let rows: Vec<_> = (0..50)
            .map(|i| {
                let mut g = game(i);
                for turn in [6, 8, 10, 12] {
                    g.my_boards
                        .insert(turn, vec!["G".into(), "G".into(), "B".into()]);
                }
                g
            })
            .collect();
        let through = rows[0].date().unwrap();
        guides::rate(&mut builds, &rows[..49], &aliases, through);
        assert_eq!(builds[0].guide.as_ref().unwrap().sample, 49);
        assert_eq!(builds[0].tier, None);
        guides::rate(&mut builds, &rows, &aliases, through);
        assert_eq!(builds[0].tier.as_deref(), Some("B"));
    }

    #[test]
    fn packet_must_be_complete() {
        let decode = |b: &[u8], n| decode_rows::<Game>(b, n, 32768);
        let line = serde_json::to_vec(&game(0)).unwrap();
        // Uncompressed LZMA2 chunk with dictionary reset, then end of stream.
        let mut data = vec![1];
        data.extend(((line.len() - 1) as u16).to_be_bytes());
        data.extend(line);
        data.push(0);
        assert_eq!(decode(&data, 1).unwrap().len(), 1);
        assert!(decode(&data, 2).is_err());
        assert!(decode(&data[..10], 1).is_err());
    }

    #[test]
    fn disabled_or_build_change_immediately_drops_report() {
        for (needed, build) in [(false, 42), (true, 43)] {
            let mut feed = Feed {
                current: Some(sample((0..20).map(game).collect()).unwrap()),
                request: Some((42, patch(), Instant::now())),
                ..Default::default()
            };
            feed.poll(needed, Some(build), Some(&patch()), None, false);
            assert!(feed.current.is_none() && feed.request.is_none());
        }
    }

    #[test]
    fn minion_copies_and_later_boards_do_not_inflate_sample() {
        let aliases: Aliases = serde_json::from_value(json!({
            "skins":{}, "names":{}, "pool":[{"id":"M","races":[]}],
            "faces":{"M":{"name":"Minion","tier":1,"text":"","tribe":"","health_price":false}}
        }))
        .unwrap();
        let mut boards = Boards::default();
        for _ in 0..100 {
            boards.add(
                &HashMap::from([(1, vec!["M".into(), "M".into()]), (2, vec!["M".into()])]),
                3,
                true,
            );
            boards.add(&HashMap::from([(1, vec!["OTHER".into()])]), 5, true);
            boards.add(&HashMap::from([(1, vec!["OTHER".into()])]), 8, false);
        }
        let (_, signal) = boards.signals(&aliases)["M"];
        assert_eq!((signal.games, signal.impact), (100, 2.));
    }

    #[test]
    #[ignore = "requires the public TavernCompass and Manacost feeds and local catalogue"]
    fn live_combined_solo() -> Result<(), Failure> {
        let http = agent();
        let patch = LivePatch::fetch(&http)?;
        let aliases: Arc<Aliases> = Arc::new(
            read_cache(Some(Path::new("target/release/bg-names-258741.json")))
                .ok_or("missing catalogue")?,
        );
        let source = Source::connect(&http, Some(Path::new("target/tc-test-cache")))?;
        let (tc, _) = aggregate(
            source.games()?,
            258741,
            &patch,
            &aliases,
            OffsetDateTime::now_utc(),
            guides::catalogue(
                Some(&source.posts()?),
                &aliases,
                &patch.patch_version,
                &HashMap::new(),
            ),
        )?;
        let mut feed = crate::manacost::Feed::default();
        let start = Instant::now();
        loop {
            feed.poll(Some(258741), Some(&patch), Some(&aliases), Some(&tc));
            if feed.builds().is_some() {
                break;
            }
            if start.elapsed() > Duration::from_secs(45) {
                return Err("Timed out waiting for Manacost".into());
            }
            thread::sleep(Duration::from_millis(100));
        }
        let mc_builds = feed.builds().unwrap();
        let mut combined = crate::compositions::BuildsFeed::default();
        combined.update(Some(tc.builds.clone()), Some(mc_builds.clone()));
        let rows = &combined.snapshot().unwrap().rows;
        println!(
            "{} TC + {} MC -> {} builds",
            tc.builds.rows.len(),
            mc_builds.rows.len(),
            rows.len()
        );
        for b in rows {
            let guide = b.guide.as_ref().unwrap();
            println!(
                "{} · TC {} / MC {} -> {}",
                b.title,
                guide.compass_tier.unwrap_or("-"),
                guide.manacost.as_ref().and_then(|m| m.tier).unwrap_or("-"),
                b.tier.as_deref().unwrap_or("-")
            );
            assert!(
                b.tier
                    .as_deref()
                    .is_none_or(|t| crate::compositions::TIERS.contains(&t))
            );
        }
        assert!(rows.iter().any(|b| {
            b.guide
                .as_ref()
                .is_some_and(|g| g.manacost.is_some() && g.compass_tier.is_some())
        }));
        let (_, mc) = feed.heroes().ok_or("missing heroes")?;
        let heroes = tc
            .heroes
            .keys()
            .filter(|id| mc.rows.contains_key(*id))
            .count();
        let meta = feed.minions.as_ref().ok_or("missing minions")?;
        let (_, turns) = meta.manacost.as_ref().ok_or("missing turn stats")?;
        let minions = tc
            .minions
            .by_card
            .keys()
            .filter(|id| turns.contains_key(*id))
            .count();
        let warp = feed.timewarp.as_ref().ok_or("missing Timewarp")?;
        let both = warp
            .values()
            .filter(|s| s.label().contains("TC") && s.label().contains("MC"))
            .count();
        println!("TC + MC: {heroes} heroes, {minions} minions, {both} Timewarp cards in common");
        assert!(heroes > 0 && minions > 0 && both > 0);
        feed.poll(Some(258742), Some(&patch), None, None);
        assert!(
            feed.heroes().is_none()
                && feed.minions.is_none()
                && feed.timewarp.is_none()
                && feed.builds().is_none()
        );
        Ok(())
    }

    #[test]
    #[ignore = "needs the public TavernCompass node, live patch and local catalogue"]
    fn live_compass() -> Result<(), Failure> {
        let http = agent();
        let patch = LivePatch::fetch(&http)?;
        let mut aliases: Aliases =
            read_cache(Some(Path::new("target/release/bg-names-258741.json")))
                .ok_or("missing catalogue")?;
        aliases.powers = serde_json::from_str(include_str!("tavern_compass/powers-258741.json"))?;
        let source = Source::connect(&http, Some(Path::new("target/tc-test-cache")))?;
        let rows = source.games()?;
        let posts = source.posts()?;
        println!("{} records", rows.len());
        let (report, qualified) = aggregate(
            rows,
            258741,
            &patch,
            &aliases,
            OffsetDateTime::now_utc(),
            guides::catalogue(
                Some(&posts),
                &aliases,
                &patch.patch_version,
                &HashMap::new(),
            ),
        )?;
        let traces = source.traces()?;
        assert!(
            report
                .builds
                .rows
                .iter()
                .filter_map(|b| b.guide.as_ref())
                .all(|g| (g.prose.is_some() || !g.tip.is_empty()) && g.lineup.len() <= 7)
        );
        let details = details::aggregate(&qualified, &traces, &aliases);
        println!(
            "{} guides, {} rated, {} usable traces, {} heroes with curves, {} with power data, {} with race data",
            report.builds.rows.len(),
            report
                .builds
                .rows
                .iter()
                .filter(|b| b.guide.as_ref().is_some_and(|g| g.sample >= 50))
                .count(),
            traces.len(),
            details.values().filter(|d| !d.curves.is_empty()).count(),
            details.values().filter(|d| !d.powers.is_empty()).count(),
            details.values().filter(|d| !d.races.is_empty()).count()
        );
        assert!(!report.builds.rows.is_empty() && !traces.is_empty());
        println!(
            "{} heroes, {} minions, {} Timewarp through {}",
            report.heroes.len(),
            report.minions.by_card.len(),
            report.timewarp.len(),
            report.through
        );
        for id in [
            "TB_BaconShop_HERO_15",
            "BG20_HERO_242_SKIN_C",
            "BG34_HERO_001",
            "BG22_HERO_004",
        ] {
            let r = report.heroes[aliases.base_hero(id)];
            println!(
                "{id} n={} avg={:.2} top4={:.1} first={:.1}",
                r.games,
                r.avg(),
                r.top4(),
                r.first()
            );
        }
        Ok(())
    }
}
