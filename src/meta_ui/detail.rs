use super::*;
use crate::{
    planner::State,
    recruit::{RecruitCard, RecruitLog, RecruitSnapshot},
};

type Tavern<'a> = Option<(&'a RecruitSnapshot, &'a RecruitLog)>;

#[derive(Default, Debug, PartialEq)]
pub(super) struct Presence {
    owned: Option<State>,
    offer: Option<u32>,
}

pub(super) fn presence(tavern: Tavern<'_>, b: &Build, key: &str, copy: usize) -> Presence {
    let Some((s, log)) = tavern else {
        return Presence::default();
    };
    locate(s, copy, |card| {
        b.matches_card(key, card.card_id.as_deref(), log.card_name(card))
    })
}

pub(crate) fn guide_state(s: &RecruitSnapshot, matches: impl Fn(&RecruitCard) -> bool) -> State {
    locate(s, 0, matches).primary().unwrap_or(State::Missing)
}

// An example board can require two copies. Consume the board copies first,
// then hand copies, then offers. One golden minion still occupies one slot.
fn locate(s: &RecruitSnapshot, copy: usize, matches: impl Fn(&RecruitCard) -> bool) -> Presence {
    let matches = |card: &&RecruitCard| matches(card);
    let board = s.board.iter().filter(matches).count();
    let hand = s
        .actions
        .hand_minions
        .iter()
        .chain(s.actions.playable.iter().filter(|c| c.spell))
        .filter(matches)
        .count();
    let owned = if copy < board {
        Some(State::Board)
    } else if copy < board + hand {
        Some(State::Hand)
    } else {
        None
    };
    let offer = s
        .shop
        .iter()
        .filter(matches)
        .nth(copy.saturating_sub(board + hand))
        .map(|c| c.slot);
    Presence { owned, offer }
}

fn color(state: State) -> Color32 {
    match state {
        State::Board => hud::GREEN,
        State::Hand => hud::BLUE,
        State::Shop(_) => GOLD,
        _ => MUTED,
    }
}

impl Presence {
    fn primary(&self) -> Option<State> {
        self.owned.or_else(|| self.offer.map(State::Shop))
    }

    pub(super) fn note(&self) -> Option<(Color32, String)> {
        let state = self.primary()?;
        let mut label = state.label();
        if self.owned.is_some()
            && let Some(slot) = self.offer
        {
            label.push_str(" · ");
            label.push_str(&State::Shop(slot).label());
        }
        Some((color(state), label))
    }

    pub(super) fn paint(&self, ui: &Ui, r: Rect) {
        if let Some(state) = self.primary() {
            status_badge(ui, r, state);
        }
        if self.owned.is_some()
            && let Some(slot) = self.offer
        {
            status_badge(ui, r.with_max_y(r.top() + 15.), State::Shop(slot));
        }
    }
}

pub(crate) fn status_badge(ui: &Ui, r: Rect, state: State) {
    let tag = match state {
        State::Shop(slot) => format!("№{slot}"),
        State::Hand => tr!("Р", "H").to_owned(),
        State::Board => String::new(),
        _ => return,
    };
    let p = ui.painter();
    let size = vec2(24., 15.);
    let band = Rect::from_min_size(r.right_bottom() - size, size);
    p.rect_filled(band, 4, color(state));
    let c = band.center();
    if state == State::Board {
        p.add(egui::Shape::line(
            vec![c + vec2(-5., 0.), c + vec2(-1.5, 3.5), c + vec2(5., -3.5)],
            Stroke::new(2.2_f32, BACKGROUND),
        ));
    } else {
        p.text(c, Align2::CENTER_CENTER, tag, semibold(11.), BACKGROUND);
    }
}

pub(super) fn expanded_cards(
    ui: &mut Ui,
    art: &Art,
    b: &Build,
    items: &[String],
    shop: Tavern<'_>,
) {
    const SIDE: f32 = 44.;
    let gap = ui.spacing().item_spacing.x;
    let em = egui::TextStyle::Body.resolve(ui.style()).size;
    let compact = ui.available_width() < 450.;
    let name_size = if compact { (em - 2.).max(13.) } else { em };
    let width = SIDE + gap + name_size * if compact { 8. } else { 9. };
    let capacity = ((ui.available_width() + gap) / (width + gap))
        .floor()
        .max(1.) as usize;
    // Keep the rows balanced, e.g. 3 + 2 instead of 4 + 1.
    let rows = items.len().div_ceil(capacity).max(1);
    let columns = items.len().div_ceil(rows).max(1);
    for row in items.chunks(columns) {
        ui.columns(columns, |cells| {
            for (cell, key) in cells.iter_mut().zip(row) {
                let id = b.id(key);
                let name = crate::i18n::card(id.unwrap_or_default(), key);
                let status = presence(shop, b, key, 0);
                let note = status.note();
                let hit = cell
                    .horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(SIDE, SIDE), Sense::hover());
                        build_portrait(ui, art, id, &name, r);
                        status.paint(ui, r);
                        ui.vertical(|ui| {
                            // Leave room for glyph rounding at fractional font scales.
                            ui.set_max_width((ui.available_width().floor() - 2.).max(1.));
                            ui.spacing_mut().item_spacing.y = 1.;
                            ui.add(egui::Label::new(RichText::new(&name).size(name_size)).wrap());
                            if let Some((color, label)) = &note {
                                ui.add(
                                    egui::Label::new(RichText::new(label).small().color(*color))
                                        .wrap(),
                                );
                            }
                        });
                    })
                    .response;
                card_preview(
                    &hit,
                    hit.rect,
                    art,
                    id,
                    &name,
                    note.as_ref().map(|(c, s)| (*c, s.as_str())),
                );
            }
        });
    }
}

fn section(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).font(semibold(14.)).color(MUTED));
}

fn lineup(ui: &mut Ui, v: &View<'_>, b: &Build, keys: &[String]) {
    section(ui, tr!("Пример стола", "Example board"));
    let gap = 3.;
    let side = ((ui.available_width() + gap) / keys.len() as f32 - gap)
        .floor()
        .clamp(32., 58.);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (i, key) in keys.iter().enumerate() {
            let id = b.id(key);
            let name = crate::i18n::card(id.unwrap_or_default(), key);
            let (rect, hit) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
            build_portrait(ui, v.art, id, &name, rect);
            let copy = keys[..i].iter().filter(|k| *k == key).count();
            let mut status = presence(v.shop, b, key, copy);
            if status.owned.is_some() {
                status.offer = None;
            }
            status.paint(ui, rect);
            let note = status.note();
            card_preview(
                &hit,
                rect,
                v.art,
                id,
                &name,
                note.as_ref().map(|(c, s)| (*c, s.as_str())),
            );
        }
    });
}

fn step(ui: &mut Ui, title: &str, text: &str, accent: Color32) {
    egui::Frame::new()
        .fill(tint(BACKGROUND, accent, 6))
        .stroke(Stroke::new(1_f32, tint(SURFACE, accent, 26)))
        .corner_radius(7)
        .inner_margin(9)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.;
                ui.label(RichText::new(title).font(semibold(14.)).color(accent));
                ui.add(egui::Label::new(text).wrap());
            });
        });
}

pub(super) fn show(
    ui: &mut Ui,
    v: &View<'_>,
    b: &Build,
    patch: &str,
    pin: &mut Option<String>,
) -> Rect {
    ui.set_width(ui.available_width());
    let info = b.guide.as_ref();
    let plan = info.and_then(|g| g.plan.as_ref()).map(|p| p.steps());
    let translated = info.and_then(|g| g.prose.as_ref()?.steps(crate::i18n::english()));
    let entry = plan
        .map(|p| p[0].as_str())
        .or_else(|| translated.map(|(timing, _)| timing))
        .filter(|s| !s.is_empty());
    let wide = ui.available_width() >= 640.;
    let size = vec2(31., 31.);
    ui.horizontal_wrapped(|ui| {
        let (r, _) = ui.allocate_exact_size(size, Sense::hover());
        hud::tier_badge(ui, r, b.tier.as_deref());
        let title = ui.add(
            egui::Label::new(RichText::new(crate::i18n::build(&b.title)).font(semibold(18.)))
                .wrap(),
        );
        if let Some(credit) = info.and_then(|g| g.credit.as_deref()) {
            title.on_hover_text(credit);
        }
        let pinned = v.pin == Some(&b.title);
        let text = if pinned {
            tr!("Закреплено", "Pinned")
        } else if v.pin.is_some() {
            tr!("Заменить закреплённую", "Replace pinned build")
        } else {
            tr!("Закрепить", "Pin build")
        };
        let button = egui::Button::new(RichText::new(text).font(semibold(14.)).color(if pinned {
            GOLD
        } else {
            BACKGROUND
        }))
        .fill(if pinned { RAISED } else { GOLD })
        .min_size(vec2(86., 27.));
        if ui
            .add(button)
            .on_hover_text(if pinned {
                tr!("Снять закрепление", "Unpin build")
            } else {
                tr!("Отмечать основу в магазине", "Mark core cards in the shop")
            })
            .clicked()
        {
            *pin = Some(b.title.clone());
        }
    });
    if let Some(info) = info.filter(|g| g.races.len() > 1) {
        ui.small(
            info.races
                .iter()
                .map(|r| hud::tribe(r))
                .collect::<Vec<_>>()
                .join(" + "),
        );
    }
    let board = info.map(|g| g.lineup.as_slice()).filter(|l| !l.is_empty());
    let when = tr!("Когда переходить", "When to commit");
    if wide && let (Some(keys), Some(entry)) = (board, entry) {
        ui.columns(2, |cols| {
            lineup(&mut cols[0], v, b, keys);
            step(&mut cols[1], when, entry, GOLD);
        });
    } else {
        if let Some(entry) = entry {
            step(ui, when, entry, GOLD);
        }
        if let Some(keys) = board {
            lineup(ui, v, b, keys);
        }
    }
    if let Some(reason) = v.hero.as_ref().and_then(|h| h.build_reason(b)) {
        ui.colored_label(GOLD, reason);
    }
    let top = ui.next_widget_position().y;
    if !b.core.is_empty() {
        ui.horizontal_wrapped(|ui| {
            section(ui, tr!("Ключевые карты", "Core cards"));
            if v.shop.is_some() {
                let owned = b
                    .core
                    .iter()
                    .filter(|k| presence(v.shop, b, k, 0).owned.is_some())
                    .count();
                let total = b.core.len();
                ui.colored_label(
                    hud::GREEN,
                    tf!("Есть {owned}/{total}", "Owned {owned}/{total}"),
                );
            }
        });
        expanded_cards(ui, v.art, b, &b.core, v.shop);
    }
    let mut focus = ui.min_rect();
    if entry.is_none() {
        focus.min.y = top;
    }
    if let Some([_, middle, finish]) = plan {
        let develop = tr!("Как развивать", "How to build");
        let end = tr!("В конце игры", "Late game");
        if wide {
            ui.columns(2, |cols| {
                step(&mut cols[0], develop, middle, hud::BLUE);
                step(&mut cols[1], end, finish, hud::GREEN);
            });
        } else {
            step(ui, develop, middle, hud::BLUE);
            step(ui, end, finish, hud::GREEN);
        }
    }
    let tip = translated
        .map(|(_, tips)| tips)
        .or_else(|| strategy(b, patch));
    if let Some(tip) = tip.filter(|s| !s.is_empty()) {
        if plan.is_some() {
            egui::CollapsingHeader::new(tr!("Подробная тактика", "Detailed strategy"))
                .id_salt(("strategy", &b.title))
                .show(ui, |ui| {
                    ui.label(tip);
                });
        } else {
            ui.label(tip);
        }
    }
    for (title, items) in [
        (tr!("В начале игры", "Early game"), b.commit.as_slice()),
        (
            tr!("Дополнительные карты", "Support cards"),
            b.synergy.as_slice(),
        ),
        (
            tr!("Рекомендации Timewarp", "Timewarp picks"),
            info.map_or(&[][..], |g| g.warp.as_slice()),
        ),
    ] {
        if !items.is_empty() {
            ui.separator();
            section(ui, title);
            expanded_cards(ui, v.art, b, items, v.shop);
        }
    }
    if let Some(info) = info {
        if let Some(tier) = info.compass_tier {
            if info.sample >= 50 {
                ui.small(format!("TavernCompass · {tier} · n={}", info.sample));
            } else {
                ui.small(tf!(
                    "TavernCompass · {} · оценка автора",
                    "TavernCompass · {} · author rating",
                    tier
                ));
            }
        } else if info.manacost.is_none() {
            ui.small(tf!(
                "TavernCompass · для оценки нужно 50 игр · n={}",
                "TavernCompass · 50 effective games needed · n={}",
                info.sample
            ));
        }
        if let Some(mc) = &info.manacost {
            let label = if mc.anchors.is_some() {
                tf!(
                    "Manacost · расчёт по местам · {}",
                    "Manacost · placement estimate · {}",
                    crate::i18n::build(&mc.title)
                )
            } else {
                "Manacost".into()
            };
            ui.small(tf!(
                "{} · {} · ср. {:.2} · n={} · {}",
                "{} · {} · avg. {:.2} · n={} · {}",
                label,
                mc.tier.unwrap_or("—"),
                mc.average,
                mc.games,
                mc.day
            ));
        }
        if info
            .prose
            .as_ref()
            .is_some_and(|p| p.machine(crate::i18n::english()))
        {
            ui.small(tr!(
                "Машинный перевод · MyMemory",
                "Machine translation · MyMemory"
            ));
        }
    }
    focus
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: &str, slot: u32) -> RecruitCard {
        RecruitCard {
            slot,
            card_id: Some(id.into()),
            ..Default::default()
        }
    }

    fn snapshot() -> RecruitSnapshot {
        RecruitSnapshot {
            turn: 8,
            tier: Some(5),
            gold: Some(0),
            effective_health: Some(30),
            upgrade: None,
            roll_cost: Some(1),
            hero_power: None,
            board: vec![card("A_G", 1)],
            shop: vec![card("A", 3), card("A", 5)],
            excavation_ready: false,
            hand_triples: vec![],
            actions: Default::default(),
        }
    }

    #[test]
    fn lineup_uses_each_copy_once_and_shop_does_not_imply_ownership() {
        let mut b = super::super::tests::sample_build();
        b.card_ids.insert("Core".into(), "A".into());
        let log = RecruitLog::default();
        let mut s = snapshot();
        s.actions.hand_minions.push(card("A", 2));
        let location = |s: &RecruitSnapshot, n| presence(Some((s, &log)), &b, "Core", n);
        assert_eq!(location(&s, 0).owned, Some(State::Board));
        assert_eq!(location(&s, 0).offer, Some(3));
        assert_eq!(location(&s, 1).primary(), Some(State::Hand));
        assert_eq!(location(&s, 2).primary(), Some(State::Shop(3)));
        assert_eq!(location(&s, 3).primary(), Some(State::Shop(5)));
        assert_eq!(location(&s, 4).primary(), None);
        s.board.clear();
        s.actions.hand_minions.clear();
        assert_eq!(location(&s, 0).owned, None);
        assert_eq!(location(&s, 0).primary(), Some(State::Shop(3)));
        s.shop.clear();
        assert_eq!(location(&s, 0).note(), None);
        assert_eq!(presence(None, &b, "Core", 0).note(), None);
    }

    #[test]
    fn expanded_plan_wraps_in_both_languages_with_live_cards() {
        let ids = ["BG33_809", "BG37_178", "BGS_071", "BG37_180", "BG_DEEP_015"];
        let db = serde_json::from_value(serde_json::json!({
            "skins": {},
            "names": ids.map(|id| (id, format!("Long card name {id}"))).into_iter().collect::<BTreeMap<_,_>>(),
            "pool": ids.map(|id| serde_json::json!({"id":id,"races":[]}))
        })).unwrap();
        let mut b = crate::tavern_compass::guides::bundled(&db, "37.2")
            .into_iter()
            .find(|b| b.title == "Shield Mechs")
            .unwrap();
        b.card_ids.clear();
        let log = RecruitLog::default();
        let mut s = snapshot();
        s.board = vec![card(&b.core[0], 1)];
        s.shop = vec![card(&b.core[1], 3)];
        let feed = BuildsFeed::sample(vec![b.clone()]);
        let art = Art::new(None);
        let v = View {
            art: &art,
            feed: &feed,
            hero: None,
            lobby: None,
            shop: Some((&s, &log)),
            pin: None,
            grid: true,
        };
        let ctx = egui::Context::default();
        hud::install(&ctx);
        for lang in [
            crate::i18n::Language::English,
            crate::i18n::Language::Russian,
        ] {
            crate::i18n::set(lang);
            for width in [290., 410., 850.] {
                let out = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 2000.))),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            hud::style(ui, &Default::default(), 1.3);
                            let max = ui.available_width();
                            show(ui, &v, &b, "37.2", &mut None);
                            assert!(ui.min_rect().width() <= max + 1.);
                        });
                    },
                );
                let has = |label: &str| {
                    out.shapes.iter().any(|s| matches!(&s.shape,egui::Shape::Text(t)
                    if t.galley.text() == label && !t.galley.elided && s.clip_rect.contains_rect(t.visual_bounding_rect())))
                };
                for step in b.guide.as_ref().unwrap().plan.as_ref().unwrap().steps() {
                    assert!(has(step), "{width} {step}");
                }
                assert!(has(&State::Board.label()));
                assert!(has(&State::Shop(3).label()));
            }
        }
    }

    #[test]
    fn known_spells_and_non_core_cards_get_live_locations() {
        let mut b = super::super::tests::sample_build();
        b.card_ids.insert("Upgrade".into(), "SPELL".into());
        let log = RecruitLog::default();
        let mut s = snapshot();
        let spell = RecruitCard {
            spell: true,
            ..card("SPELL", 4)
        };
        s.shop.push(spell.clone());
        let state = |s: &RecruitSnapshot| presence(Some((s, &log)), &b, "Upgrade", 0).primary();
        assert_eq!(state(&s), Some(State::Shop(4)));
        s.shop.clear();
        s.actions.playable.push(spell);
        assert_eq!(state(&s), Some(State::Hand));
    }
}
