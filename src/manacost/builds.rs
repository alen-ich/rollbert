use super::{
    API, Arc, CLOCK_TOLERANCE, Client, Deserialize, Failure, LivePatch, MAX_AGE, OffsetDateTime,
    Rfc3339, Stamp, get_json, source, summaries,
};
use crate::{
    compositions::{Build, Builds, grade},
    hero_stats::Aliases,
    tavern_compass::guides::Info,
    tribes::TRIBES,
};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Strategy {
    comp_id: String,
    name: String,
    patch_number: Value,
    power_level: Option<String>,
    difficulty: Option<String>,
    #[serde(default)]
    forced_tribes: Vec<String>,
    cards: Vec<Card>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Card {
    card_id: String,
    status: String,
}

#[derive(Clone)]
pub(crate) struct Rating {
    pub(crate) title: String,
    pub(crate) tier: Option<&'static str>,
    pub(crate) average: f64,
    pub(crate) games: u32,
    pub(crate) day: time::Date,
    pub(crate) required: Vec<&'static str>,
    pub(crate) anchors: Option<&'static [&'static str]>,
}

fn tribe(key: &str) -> Option<&'static str> {
    let key = if key.eq_ignore_ascii_case("mech") {
        "MECHANICAL"
    } else {
        key
    };
    TRIBES.iter().find_map(|&(id, label)| {
        (id.eq_ignore_ascii_case(key) || label.eq_ignore_ascii_case(key)).then_some(id)
    })
}

impl Strategy {
    // These four old definitions still have matching final boards in the 37.2
    // Solo snapshot. Require their defining cards and a fresh summary on every load.
    fn legacy_anchors(&self, current: (u32, u32)) -> Option<&'static [&'static str]> {
        if current != (37, 2) || self.patch_number.as_u64() != Some(251952) {
            return None;
        }
        match self.comp_id.as_str() {
            "elemental_azerite" => Some(&["BG28_707"]),
            "neutral_tea_set" => Some(&["BG36_640", "BG35_883"]),
            "neutral_eclectic_musician" => Some(&["BG37_318", "BG26_ICC_901"]),
            "murloc_apm" => Some(&["BG37_022", "BG37_864"]),
            _ => None,
        }
    }

    fn build(
        self,
        aliases: &Aliases,
        current: (u32, u32),
        average: f64,
        games: u32,
        baseline: f64,
        day: time::Date,
    ) -> Option<Build> {
        let anchors = if self.patch_number.as_str().and_then(season) == Some(current) {
            None
        } else {
            Some(self.legacy_anchors(current)?)
        };
        let race = match self.comp_id.split_once('_')?.0 {
            "neutral" => None,
            key => Some(tribe(key)?),
        };
        let mut races: Vec<_> = race.into_iter().collect();
        for key in self.forced_tribes {
            let id = tribe(&key)?;
            if !races.contains(&id) {
                races.push(id);
            }
        }
        let required = races.clone();
        let mut card_ids = BTreeMap::new();
        let mut core = Vec::new();
        let mut synergy = Vec::new();
        let mut warp = Vec::new();
        for card in self.cards {
            let id = card.card_id;
            let pool = aliases.pool.iter().find(|m| m.id == id);
            // Only keep shop cards from old definitions. Leyline Surfacer
            // occurs in example boards but is outside the current shop pool.
            if anchors.is_some()
                && pool.is_none()
                && (card.status != "CORE"
                    || (self.comp_id == "elemental_azerite" && id == "BG35_881"))
            {
                continue;
            }
            let target = match card.status.as_str() {
                "CORE" => {
                    let minion = pool?;
                    // Single-tribe core cards can require a second tribe (e.g. Pirate + Undead).
                    if let [other] = minion.races.as_slice()
                        && let Some(other) = tribe(other)
                        && !races.contains(&other)
                    {
                        races.push(other);
                    }
                    &mut core
                }
                "ADDON" | "RECOMMENDED" | "CYCLE" => &mut synergy,
                "TIMEWARP" => &mut warp,
                _ => continue,
            };
            let Some(name) = aliases.names.get(&id) else {
                if card.status == "CORE" {
                    return None;
                }
                continue;
            };
            if !target.contains(name) {
                target.push(name.clone());
                card_ids.insert(name.clone(), id);
            }
        }
        if core.len() < 2 || self.name.trim().is_empty() {
            return None;
        }
        synergy.retain(|name| !core.contains(name));
        let tier = if let Some(keys) = anchors {
            if !keys
                .iter()
                .all(|key| core.iter().any(|name| card_ids[name] == *key))
            {
                return None;
            }
            // The old powerLevel has no independent update date. Use current
            // placements, shrunk by the same 40 neutral games as the other feed.
            let n = f64::from(games);
            Some(crate::tavern_compass::guides::tier(
                (average - baseline) * n / (n + 40.),
            ))
        } else {
            self.power_level.as_deref().and_then(grade)
        };
        let title = self.name.trim().replace('_', " ");
        Some(Build {
            title: title.clone(),
            race,
            core,
            synergy,
            card_ids,
            commit: vec![],
            tier: tier.map(str::to_owned),
            description: None,
            difficulty: if anchors.is_some() {
                None
            } else {
                self.difficulty
            },
            guide: Some(Info {
                races,
                warp,
                manacost: Some(Rating {
                    title,
                    tier,
                    average,
                    games,
                    day,
                    required,
                    anchors,
                }),
                ..Default::default()
            }),
        })
    }
}

fn season(version: &str) -> Option<(u32, u32)> {
    let mut parts = version.split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

pub(super) fn load(
    client: &Client,
    patch: &LivePatch,
    aliases: &Aliases,
) -> Result<(Stamp, Arc<Builds>), Failure> {
    let (stamp, stats) = summaries(client, patch, "compositions")?;
    let feed = "composition-strategies";
    let strategies_id = source(&client.provider, feed);
    let summary: Value = get_json(&client.http, &format!("{}?limit=1", client.route(feed)))?;
    let meta = &summary["meta"];
    let now = OffsetDateTime::now_utc();
    let fetched = OffsetDateTime::parse(
        meta["fetched_at"]
            .as_str()
            .ok_or("Missing Manacost strategy date")?,
        &Rfc3339,
    )?;
    if meta["source_id"] != strategies_id
        || meta["provider"] != client.provider
        || meta["feed"] != feed
        || meta["stale"] != false
        || fetched < patch.start(now)?
        || fetched > now + CLOCK_TOLERANCE
        || now - fetched > MAX_AGE
    {
        return Err("Unusable Manacost strategies".into());
    }
    let mut raw: Value = get_json(&client.http, &format!("{API}/datasets/{strategies_id}"))?;
    if raw["source_id"] != strategies_id
        || raw["publication"]["channel"] != "stable"
        || raw["fetched_at"] != meta["fetched_at"]
        || raw["data"]["structured"]["source_id"] != strategies_id
    {
        return Err("Mismatched Manacost strategies".into());
    }
    let strategies: Vec<Strategy> =
        serde_json::from_value(raw["data"]["structured"]["payload"].take())?;
    let current = season(&patch.patch_version).ok_or("Unknown patch season")?;
    let baseline = super::weighted_average(&stats);
    let mut rows = Vec::new();
    for s in strategies {
        let Some(&(average, games)) = stats.get(&s.comp_id) else {
            continue;
        };
        if let Some(row) = s.build(
            aliases,
            current,
            average,
            games,
            baseline,
            stamp.updated.date(),
        ) {
            rows.push(row);
        }
    }
    if rows.is_empty() {
        return Err("No compatible Manacost builds".into());
    }
    // Expire the joint snapshot when either input expires.
    let stamp = Stamp {
        updated: stamp.updated.min(fetched),
        ..stamp
    };
    Ok((
        stamp,
        Arc::new(Builds {
            patch: patch.clone(),
            fetched_at: stamp.fetched,
            rows,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_definition_uses_current_placements_only_for_a_verified_core_and_patch() {
        let aliases = serde_json::from_value(serde_json::json!({
            "skins":{}, "names":{"BG36_640":"Amalgam", "BG35_883":"Balinda","X":"Other"},
            "pool":[{"id":"BG36_640","races":["ALL"]},{"id":"BG35_883","races":[]},{"id":"X","races":[]}]
        })).unwrap();
        let data = serde_json::json!({
            "compId":"neutral_tea_set","name":"Neutral Tea Set","patchNumber":251952,
            "powerLevel":"S","difficulty":"Easy","cards":[
                {"cardId":"BG36_640","status":"CORE"},{"cardId":"BG35_883","status":"CORE"},
                {"cardId":"old","status":"ADDON"}]
        });
        let parse = |data, season| {
            serde_json::from_value::<Strategy>(data).unwrap().build(
                &aliases,
                season,
                3.86,
                50000,
                3.5,
                OffsetDateTime::UNIX_EPOCH.date(),
            )
        };
        let row = parse(data.clone(), (37, 2)).unwrap();
        assert_eq!(row.tier.as_deref(), Some("C"));
        assert!(row.race.is_none() && row.synergy.is_empty() && row.difficulty.is_none());
        assert!(row.guide.unwrap().manacost.unwrap().anchors.is_some());
        assert!(parse(data.clone(), (37, 4)).is_none());
        for bad in [
            serde_json::json!(123),
            serde_json::json!("37.1.0"),
            Value::Null,
        ] {
            let mut changed = data.clone();
            changed["patchNumber"] = bad;
            assert!(parse(changed, (37, 2)).is_none());
        }
        let mut changed = data.clone();
        changed["compId"] = "neutral_unknown".into();
        assert!(parse(changed, (37, 2)).is_none());
        let mut changed = data;
        changed["cards"][1]["cardId"] = "X".into();
        assert!(parse(changed, (37, 2)).is_none());
    }

    #[test]
    fn strategy_requires_current_core_and_tracks_secondary_tribes() {
        let aliases = serde_json::from_value(serde_json::json!({
            "skins":{}, "names":{"a":"A","b":"B","c":"C","w":"Warp"},
            "pool":[{"id":"a","races":["MECHANICAL"]},{"id":"b","races":["PIRATE"]}]
        }))
        .unwrap();
        let data = serde_json::json!({"compId":"mech_example","name":"Mech_Example","patchNumber":"37.2.0","powerLevel":"A","cards":[
            {"cardId":"a","status":"ADDON"},{"cardId":"a","status":"CORE"},
            {"cardId":"b","status":"CORE"},{"cardId":"c","status":"CYCLE"},
            {"cardId":"w","status":"TIMEWARP"}]});
        let parse = |data| {
            serde_json::from_value::<Strategy>(data).unwrap().build(
                &aliases,
                (37, 2),
                3.5,
                100,
                3.5,
                OffsetDateTime::UNIX_EPOCH.date(),
            )
        };
        let b = parse(data.clone()).unwrap();
        assert_eq!(b.title, "Mech Example");
        assert_eq!(b.tier.as_deref(), Some("A"));
        assert_eq!(b.core, ["A", "B"]);
        assert_eq!(b.synergy, ["C"]);
        assert!(!b.allowed(&[("PIRATE".into(), false)].into()));
        assert_eq!(b.guide.unwrap().warp, ["Warp"]);
        let mut invalid = data;
        invalid["cards"][2]["cardId"] = "c".into();
        assert!(parse(invalid).is_none());
        assert_ne!(season("37.2.0"), season("37.20.1"));
        assert_eq!(season("251952"), None);
    }
}
