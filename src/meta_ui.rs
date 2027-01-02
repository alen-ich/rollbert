use crate::{
    art::Art,
    companion,
    compositions::{Build, BuildsFeed, ranked_builds},
    hero_advice::HeroContext,
    hud::{
        self, BACKGROUND, BORDER, GOLD, MUTED, RAISED, SURFACE, TEXT, semibold, tier_color, tint,
    },
    planner::{Fit, build_fit},
};
use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, vec2,
};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Browser {
    scope: Scope,
    query: String,
    tier: Option<String>,
    expanded: Option<String>,
    reveal_expanded: bool,
}
pub(crate) struct View<'a> {
    pub shop: Option<(
        &'a crate::recruit::RecruitSnapshot,
        &'a crate::recruit::RecruitLog,
    )>,
    pub feed: &'a BuildsFeed,
    pub hero: Option<HeroContext<'a>>,
    pub lobby: Option<&'a BTreeMap<String, bool>>,
    pub art: &'a Art,
    pub pin: Option<&'a str>,
    pub grid: bool,
}
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Scope {
    #[default]
    Lobby,
    Mine,
    All,
}

// Limit correction to a single edit in a card name. Never rewrite a user's query silently.
fn near_word(query: &str, word: &str) -> bool {
    let mut a = query.chars();
    let mut b = word.chars();
    let order = a.clone().count().cmp(&b.clone().count());
    loop {
        let (x, y) = (a.next(), b.next());
        if x != y {
            return match order {
                std::cmp::Ordering::Equal => a.eq(b),
                std::cmp::Ordering::Less => x.into_iter().chain(a).eq(b),
                std::cmp::Ordering::Greater => a.eq(y.into_iter().chain(b)),
            };
        }
        if x.is_none() {
            return false;
        }
    }
}

fn correction(rows: &[&Build], art: &Art, q: &str) -> Option<String> {
    if !(4..=32).contains(&q.chars().count()) || q.contains(char::is_whitespace) {
        return None;
    }
    let mut best = None;
    for b in rows {
        for key in b.core.iter().chain(&b.synergy).chain(&b.commit) {
            let ru = b.id(key).and_then(|id| art.catalogue.as_ref()?.ru.get(id));
            for name in std::iter::once(key.as_str()).chain(ru.map(|f| f.name.as_str())) {
                for word in name.split_whitespace() {
                    let lower = word.to_lowercase();
                    if lower == q {
                        return None;
                    }
                    if near_word(q, &lower) && (best.is_none() || lower.starts_with(q)) {
                        best = Some(word.to_owned());
                    }
                }
            }
        }
    }
    best
}

fn matches(b: &Build, q: &str, tier: Option<&str>) -> bool {
    if tier.is_some() && tier != b.tier.as_deref() {
        return false;
    }
    let alias = match q {
        "мехи" | "мех" => Some("MECHANICAL"),
        "мурлы" => Some("MURLOC"),
        "элемы" => Some("ELEMENTAL"),
        "драки" => Some("DRAGON"),
        _ => None,
    };
    let contains = |s: &str| s.to_lowercase().contains(q);
    q.is_empty()
        || alias.is_some_and(|race| b.has_race(race))
        || contains(&b.title)
        || contains(&crate::i18n::build_ru(&b.title))
        || b.guide.as_ref().is_some_and(|g| {
            g.prose
                .as_ref()
                .and_then(|p| p.title(true))
                .is_some_and(contains)
                || g.races.iter().any(|k| {
                    contains(hud::tribe_ru(k)) || crate::tribes::name(k).is_some_and(contains)
                })
                || g.warp
                    .iter()
                    .any(|n| contains(n) || contains(&crate::i18n::name(n)))
        })
        || b.race.is_some_and(|k| {
            contains(hud::tribe_ru(k)) || crate::tribes::name(k).is_some_and(contains)
        })
        || b.core
            .iter()
            .chain(&b.synergy)
            .chain(&b.commit)
            .any(|n| contains(n))
}
pub(crate) fn guide(b: &Build, patch: &str) -> (String, Option<&'static str>) {
    let (title, id, core, tip) = match b.title.as_str() {
        "Murlocs - APM" => (
            tr!("Мурлоки · боевые кличи", "Murlocs · Battlecries"),
            "BG_LOE_077",
            "Young Murk-Eye|Choral Mrrrglr|Brann Bronzebeard|Gorloc Gardener|Sewer Rat",
            tr!(
                "Бранн повторяет боевые кличи.",
                "Brann repeats Battlecries."
            ),
        ),
        "Quilboar - Keywords" => (
            tr!("Свинобразы · самоцветы", "Quilboar · Blood Gems"),
            "BG28_583",
            "Sanguine Champion|Redtusk Thornraiser|Geomagus Roogug|Tusked Camper",
            tr!(
                "Руугуг передаёт самоцвет союзнику.",
                "Roogug passes a Gem to a friendly minion."
            ),
        ),
        "Demons - Damage" => (
            tr!("Демоны · урон герою", "Demons · hero damage"),
            "BG26_523",
            "Tichondrius|Wrath Weaver|Hardy Felhound|Ashen Corruptor",
            tr!("Урон герою усиливает демонов.", "Hero damage buffs Demons."),
        ),
        "Mechs - Magnetic" => (
            tr!("Механизмы · магнетизм", "Mechs · Magnetic"),
            "BGS_071",
            "Deflect-o-Bot|Cord Puller|Light Generator|Defense Mechanism",
            tr!(
                "Призыв механизма обновляет щит.",
                "Summoning a Mech refreshes the shield."
            ),
        ),
        _ => return (crate::i18n::build(&b.title), None),
    };
    let checked = patch == "37.2.2"
        && core.split('|').count() == b.core.len()
        && core.split('|').all(|name| b.core.iter().any(|n| n == name))
        && b.core.iter().any(|n| b.id(n) == Some(id));
    if checked {
        (title.into(), Some(tip))
    } else {
        (crate::i18n::build(&b.title), None)
    }
}
pub(crate) fn strategy<'a>(b: &'a Build, patch: &str) -> Option<&'a str> {
    if let Some(prose) = b.guide.as_ref().and_then(|g| g.prose.as_ref()) {
        return prose.advice(crate::i18n::english());
    }
    if !crate::i18n::english()
        && let Some(info) = &b.guide
    {
        return (!info.tip.is_empty()).then_some(&info.tip);
    }
    let Some(text) = b.description.as_deref().map(str::trim) else {
        return guide(b, patch).1;
    };
    if crate::i18n::english() {
        return Some(text);
    }
    // Match the feed's wording, not a title that can change meaning across patches.
    Some(match text.trim_end_matches('.') {
        "Cast spells to consume buffed shop" => {
            "Усиливай существ в лавке и разыгрывай заклинания, чтобы демоны их поглощали."
        }
        "Cast tavern 3 spells to scale Murlocs" => {
            "Усиливай мурлоков заклинаниями таверны третьего уровня."
        }
        "Play gems end of turn" => "Собирай эффекты, которые разыгрывают самоцветы в конце хода.",
        "Use self-damage to scale" => "Усиливай стол за счёт урона своему герою.",
        "Scale undead attack with infinite gold" => {
            "Возвращай золото за розыгрыши и наращивай атаку нежити."
        }
        "Scale elementals using deathrattles" => {
            "Повторяй предсмертные хрипы, чтобы усиливать элементалей."
        }
        "Buff Elementals in shop" => "Усиливай элементалей прямо в лавке.",
        "Discard oozes to buff abberation" => "Сбрасывай слизней, чтобы усиливать аберрации.",
        "Overflow your board to scale" => {
            "Заполни стол и вызывай существ сверх лимита для усиления."
        }
        "Cast targetted spells to scale all tribes" => {
            "Собери разные расы и разыгрывай направленные заклинания."
        }
        "Cycle battlecries to scale dragons" => {
            "Разыгрывай боевые кличи, чтобы усиливать драконов."
        }
        "Cast Dragonstorm to buff dragons end of turn" => {
            "Разыгрывай «Драконий шторм» для усиления драконов в конце хода."
        }
        "Scale all tribes end of turn" => "Собери разные расы и повторяй усиления конца хода.",
        "Scale summoned beasts in combat" => "Усиливай зверей, которых призываешь во время боя.",
        "Add keywords to scale board" => "Давай существам ключевые эффекты, чтобы усилить стол.",
        "Target spells to scale beasts" => "Усиливай зверей направленными заклинаниями.",
        "Scale Dragons end of turn" => "Повторяй усиления драконов в конце хода.",
        "Put gems on all minions end of turn" => "Разыгрывай самоцветы на весь стол в конце хода.",
        "Buff a spell in hand to scale murlocs" => {
            "Усиливай заклинание в руке, чтобы растить мурлоков."
        }
        "Use infinite money to scale pirates" => {
            "Возвращай золото за розыгрыши и усиливай пиратов."
        }
        "Cast spells to scale dragons" => "Разыгрывай заклинания, чтобы усиливать драконов.",
        "Play spells to buff Divine Shields" => {
            "Разыгрывай заклинания для усиления существ с божественным щитом."
        }
        _ => text,
    })
}
fn difficulty(s: Option<&str>) -> &str {
    match s {
        Some("Easy") => tr!("Легко", "Easy"),
        Some("Medium" | "Moderate") => tr!("Средне", "Medium"),
        Some("Hard") => tr!("Сложно", "Hard"),
        Some(other) => other,
        None => "",
    }
}
pub(crate) fn clipped(ui: &Ui, r: Rect, text: &str, sz: f32, col: Color32) {
    text_line(ui, r, text, FontId::proportional(sz), col, false);
}
pub(crate) fn centered(ui: &Ui, r: Rect, text: &str, sz: f32, col: Color32) {
    text_line(ui, r, text, FontId::proportional(sz), col, true);
}
fn text_line(ui: &Ui, r: Rect, text: &str, font: FontId, col: Color32, center: bool) {
    let mut j = egui::text::LayoutJob::simple_singleline(text.into(), font, col);
    j.wrap = egui::text::TextWrapping::truncate_at_width(r.width().max(1.));
    let galley = ui.painter().layout_job(j);
    let left = if center {
        r.center().x - galley.size().x / 2.
    } else {
        r.left()
    };
    ui.painter().galley(
        egui::pos2(left, r.center().y - galley.size().y / 2.),
        galley,
        col,
    );
}

pub(crate) fn portrait(ui: &Ui, art: &Art, id: Option<&str>, label: &str, r: Rect) {
    if !ui.is_rect_visible(r) {
        return;
    }
    let p = ui.painter();
    p.rect_filled(r, 8, RAISED);
    if let Some(tex) = id.and_then(|id| art.texture(id)) {
        egui::Image::new((tex, r.size()))
            .corner_radius(7)
            .paint_at(ui, r);
    } else {
        let initials = label
            .split_whitespace()
            .filter_map(|s| s.chars().next())
            .take(2)
            .collect::<String>()
            .to_uppercase();
        p.text(
            r.center(),
            Align2::CENTER_CENTER,
            initials,
            FontId::proportional((r.height() * 0.38).min(18.)),
            MUTED,
        );
    }
    p.rect_stroke(
        r,
        7,
        Stroke::new(1_f32, Color32::from_white_alpha(36)),
        StrokeKind::Inside,
    );
}
pub(crate) fn build_portrait(ui: &Ui, art: &Art, id: Option<&str>, name: &str, r: Rect) {
    let Some(texture) = id.and_then(|k| art.texture(k)) else {
        return portrait(ui, art, id, name, r);
    };
    let tier = art.face(id).map(|c| c.tier);
    let edge = match tier {
        Some(1 | 2) => hud::GREEN,
        Some(3) => hud::BLUE,
        Some(4) => tier_color(Some("C")),
        Some(5..=7) => GOLD,
        _ => MUTED,
    };
    let points = [
        vec2(0., -1.),
        vec2(0.92, -0.52),
        vec2(0.92, 0.52),
        vec2(0., 1.),
        vec2(-0.92, 0.52),
        vec2(-0.92, -0.52),
    ];
    let mut mesh = egui::Mesh::with_texture(texture);
    let mut outline = Vec::with_capacity(6);
    for point in points {
        let pos = r.center() + point * (r.width() * 0.5 - 1.);
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv: egui::pos2(0.5, 0.5) + point * 0.49,
            color: Color32::WHITE,
        });
        outline.push(pos);
    }
    mesh.indices
        .extend_from_slice(&[0, 1, 2, 0, 2, 3, 0, 3, 4, 0, 4, 5]);
    ui.painter().add(egui::Shape::mesh(mesh));
    ui.painter().add(egui::Shape::closed_line(
        outline,
        Stroke::new(if r.width() < 32. { 1.2_f32 } else { 2_f32 }, edge),
    ));
}

mod detail;
pub(crate) use detail::{guide_state, status_badge};

pub(crate) fn card_preview(
    hit: &egui::Response,
    anchor: Rect,
    art: &Art,
    id: Option<&str>,
    name: &str,
    status: Option<(Color32, &str)>,
) {
    if !hit.hovered() {
        return;
    }
    let ctx = &hit.ctx;
    let Some((texture, face)) = art.preview_texture(ctx, id) else {
        hit.clone().on_hover_ui_at_pointer(|ui| {
            ui.set_width(224.);
            let (r, _) = ui.allocate_exact_size(vec2(224., 224.), Sense::hover());
            portrait(ui, art, id, name, r);
            ui.label(RichText::new(name).size(18.).strong().color(TEXT));
            if let Some((color, text)) = status {
                ui.colored_label(color, text);
            }
        });
        return;
    };
    let source = hit.id.with(id);
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, source));
    let area = ctx.screen_rect().shrink(5.);
    let mut width = 288.;
    let (layout, note, footer) = loop {
        let note = status.map(|(color, text)| {
            painter.layout(
                text.to_owned(),
                FontId::proportional(14.),
                color,
                width - 18.,
            )
        });
        let footer = note.as_ref().map_or(0., |g| g.size().y.ceil() + 10.);
        let Some(layout) = crate::card_hover::place(area, anchor, &[], Some(&face), footer) else {
            return;
        };
        if width <= layout.card.width()
            || note
                .as_ref()
                .is_none_or(|g| g.size().x <= layout.card.width() - 18.)
        {
            break (layout, note, footer);
        }
        width = layout.card.width();
    };
    let split = face.card_h as f32 / (face.card_h + face.effect_h) as f32;
    let card = layout.card.with_max_y(layout.card.bottom() - footer);
    if let Some(g) = note {
        painter.rect_filled(layout.card, 8, BACKGROUND);
        let at = egui::pos2(layout.card.center().x - g.size().x / 2., card.bottom() + 5.);
        painter.galley(at, g, TEXT);
    }
    let uv = |a, b| Rect::from_min_max(egui::pos2(0., a), egui::pos2(1., b));
    painter.image(texture, card, uv(0., split), Color32::WHITE);
    if let Some(r) = layout.effect {
        let alpha = crate::card_hover::opacity(ctx, source);
        if alpha > 0 {
            painter.image(texture, r, uv(split, 1.), Color32::from_white_alpha(alpha));
        }
    }
}
pub(crate) fn small_portrait(ui: &mut Ui, art: &Art, id: Option<&str>, label: &str, size: f32) {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    portrait(ui, art, id, label, rect);
    resp.on_hover_text(label);
}
pub(crate) fn draw_star(ui: &Ui, c: Pos2, selected: bool, hovered: bool) {
    let points: Vec<_> = (0..=10)
        .map(|i| {
            let a = (i as f32 * 0.2 - 0.5) * std::f32::consts::PI;
            c + vec2(a.cos(), a.sin()) * if i % 2 == 0 { 10. } else { 4.9 }
        })
        .collect();
    if selected {
        for e in points.windows(2) {
            ui.painter().add(egui::Shape::convex_polygon(
                vec![c, e[0], e[1]],
                GOLD,
                Stroke::NONE,
            ));
        }
    }
    ui.painter().add(egui::Shape::line(
        points,
        Stroke::new(1.5_f32, if selected || hovered { GOLD } else { MUTED }),
    ));
}
fn toggle(value: &mut Option<String>, title: &str) {
    *value = if value.as_deref() == Some(title) {
        None
    } else {
        Some(title.to_owned())
    };
}
impl Browser {
    pub(crate) fn show(&mut self, ui: &mut Ui, v: &mut View<'_>) -> Option<String> {
        let mut pin = None;
        if let Some(title) = v.pin {
            let label = tf!("Закреплено · {}", "Pinned · {}", crate::i18n::build(title));
            let (row, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), 42.), Sense::hover());
            ui.painter().rect_filled(row, 8, tint(SURFACE, GOLD, 8));
            draw_star(ui, row.left_center() + vec2(21., 0.), true, false);
            let button =
                Rect::from_center_size(row.right_center() - vec2(60., 0.), vec2(108., 32.));
            let text = Rect::from_min_max(row.min + vec2(42., 0.), row.max - vec2(120., 0.));
            text_line(ui, text, &label, semibold(15.), TEXT, false);
            response.on_hover_text(label);
            if ui
                .put(button, egui::Button::new(tr!("Открепить", "Unpin")))
                .clicked()
            {
                pin = Some(title.to_owned());
            }
        }
        let Some(data) = v.feed.snapshot() else {
            companion::heading(ui, tr!("Мета сборок", "Builds"));
            companion::surface().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if v.feed.failure().is_none() {
                        ui.spinner();
                    }
                    ui.label(v.feed.status());
                });
            });
            return pin;
        };
        if data.rows.is_empty() {
            hud::small(
                ui,
                tr!(
                    "Для этого патча пока нет совместимых сборок",
                    "No compatible builds for this patch yet"
                ),
            );
            return pin;
        }
        let hero = v.hero.as_ref();
        if self.scope == Scope::Mine && v.shop.is_none() {
            self.scope = Scope::Lobby;
        }
        let previous_scope = self.scope;
        if v.shop.is_some() || v.lobby.is_some_and(|l| !l.is_empty()) {
            ui.horizontal_wrapped(|ui| {
                if v.shop.is_some() {
                    ui.selectable_value(
                        &mut self.scope,
                        Scope::Mine,
                        tr!("Подходят мне", "Fits my board"),
                    );
                }
                ui.selectable_value(
                    &mut self.scope,
                    Scope::Lobby,
                    tr!("Доступны в лобби", "In lobby"),
                );
                ui.selectable_value(&mut self.scope, Scope::All, tr!("Все сборки", "All builds"));
            });
        }
        let lobby = if self.scope == Scope::All {
            None
        } else {
            v.lobby
        };
        let mut rows = ranked_builds(&data.rows, lobby, hero);
        let mut fits = BTreeMap::new();
        if let Some((shop, log)) = v.shop {
            for b in &rows {
                fits.insert(b.title.as_str(), build_fit(shop, b, |c| log.card_name(c)));
            }
            if self.scope == Scope::Mine {
                rows.retain(|b| fits[b.title.as_str()] != Fit::default());
                rows.sort_by_key(|b| std::cmp::Reverse(fits[b.title.as_str()]));
            }
        }
        let count = rows.len();
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr!("Мета сборок", "Builds")).font(semibold(27.)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::Frame::new()
                    .fill(SURFACE)
                    .corner_radius(8)
                    .inner_margin(egui::Margin::symmetric(10, 5))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(tf!("Патч {}", "Patch {}", data.patch.patch_version))
                                .font(semibold(13.))
                                .color(MUTED),
                        );
                        let (dot, _) = ui.allocate_exact_size(vec2(7., 7.), Sense::hover());
                        ui.painter().circle_filled(
                            dot.center(),
                            3.,
                            if v.feed.failure().is_none() {
                                hud::GREEN
                            } else {
                                GOLD
                            },
                        );
                    })
                    .response
                    .on_hover_text(format!("{}\n{}", v.feed.status(), data.fetched_at));
            });
        });
        if v.feed.failure().is_some() {
            ui.colored_label(GOLD, v.feed.status());
        }
        ui.add_space(4.);
        if self.tier.is_some() && !data.rows.iter().any(|b| b.tier == self.tier) {
            self.tier = None;
        }
        let before = (self.query.clone(), self.tier.clone(), v.grid);
        let wide = ui.available_width() > 640.;
        ui.horizontal(|ui| {
            let field = (ui.available_width() - if wide { 208. } else { 116. }).max(110.);
            let field_left = ui.cursor().left();
            let search = ui.add_sized(
                [field, 34.],
                egui::TextEdit::singleline(&mut self.query)
                    .background_color(RAISED)
                    .margin(egui::Margin {
                        left: 34,
                        right: 10,
                        top: 7,
                        bottom: 7,
                    })
                    .hint_text(
                        RichText::new(if field < 300. {
                            tr!("Поиск", "Search")
                        } else {
                            tr!(
                                "Поиск по сборке, расе или карте",
                                "Search by build, minion type or card"
                            )
                        })
                        .color(MUTED),
                    ),
            );
            let lens = egui::pos2(field_left + 15., search.rect.center().y - 1.);
            let ink = Stroke::new(1.6_f32, if search.has_focus() { GOLD } else { MUTED });
            ui.painter().circle_stroke(lens, 5., ink);
            ui.painter()
                .line_segment([lens + vec2(3.6, 3.6), lens + vec2(8., 8.)], ink);
            if !self.query.is_empty() {
                if ui
                    .add_sized([26., 32.], egui::Button::new("×"))
                    .on_hover_text(tr!("Очистить поиск", "Clear search"))
                    .clicked()
                {
                    self.query.clear();
                }
            } else {
                ui.allocate_space(vec2(26., 32.));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (grid, name) in [(true, tr!("Сетка", "Grid")), (false, tr!("Список", "List"))]
                {
                    let (r, resp) = ui.allocate_exact_size(
                        vec2(if wide { 76. } else { 30. }, 34.),
                        Sense::click(),
                    );
                    if resp.clicked() {
                        v.grid = grid;
                    }
                    let on = grid == v.grid;
                    let fg = if on { TEXT } else { MUTED };
                    ui.painter().rect_filled(
                        r,
                        7,
                        if on {
                            tint(RAISED, TEXT, 12)
                        } else if resp.hovered() {
                            RAISED
                        } else {
                            SURFACE
                        },
                    );
                    let c = r.left_center() + vec2(15., 0.);
                    if grid {
                        for x in [-3., 3.] {
                            for y in [-3., 3.] {
                                ui.painter().rect_filled(
                                    Rect::from_center_size(c + vec2(x, y), vec2(5., 5.)),
                                    1,
                                    fg,
                                );
                            }
                        }
                    } else {
                        for y in [-4., 0., 4.] {
                            ui.painter().line_segment(
                                [c + vec2(-6., y), c + vec2(6., y)],
                                Stroke::new(1.6_f32, fg),
                            );
                        }
                    }
                    if wide {
                        ui.painter().text(
                            c + vec2(11., 0.),
                            Align2::LEFT_CENTER,
                            name,
                            FontId::proportional(14.),
                            fg,
                        );
                    }
                    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(name);
                }
            });
        });
        let mut q = self.query.trim().to_lowercase();
        if let Some(word) = correction(&rows, v.art, &q)
            && ui
                .small_button(tf!("Искать «{word}»?", "Search for “{word}”?"))
                .clicked()
        {
            q = word.to_lowercase();
            self.query = word;
        }
        ui.horizontal_wrapped(|ui| {
            for t in std::iter::once(None).chain(crate::compositions::TIERS.map(Some)) {
                if t.is_some() && !data.rows.iter().any(|b| b.tier.as_deref() == t) {
                    continue;
                }
                let on = self.tier.as_deref() == t;
                let color = MUTED;
                let btn = egui::Button::new(
                    RichText::new(t.unwrap_or(tr!("Все", "All")))
                        .font(semibold(14.))
                        .color(if on { TEXT } else { color }),
                )
                .fill(if on { RAISED } else { SURFACE })
                .corner_radius(6)
                .stroke(Stroke::new(
                    1_f32,
                    if on {
                        tint(BACKGROUND, color, 60)
                    } else {
                        BORDER
                    },
                ));
                if ui
                    .add_sized([if t.is_none() { 56. } else { 36. }, 27.], btn)
                    .clicked()
                {
                    self.tier = t.map(str::to_owned);
                }
            }
            rows.retain(|b| {
                matches(b, &q, self.tier.as_deref())
                    || (matches(b, "", self.tier.as_deref())
                        && (guide(b, &data.patch.patch_version)
                            .0
                            .to_lowercase()
                            .contains(&q)
                            || b.core.iter().chain(&b.synergy).chain(&b.commit).any(|n| {
                                b.id(n)
                                    .and_then(|id| v.art.catalogue.as_ref()?.ru.get(id))
                                    .is_some_and(|f| f.name.to_lowercase().contains(&q))
                            })))
            });
            ui.add_space(4.);
            hud::small(
                ui,
                tf!("Сборки   {} / {count}", "Builds   {} / {count}", rows.len()),
            );
            if lobby.is_some_and(|l| data.rows.iter().any(|b| !b.allowed(l))) {
                hud::small(ui, tr!("С учётом рас лобби", "Filtered by lobby types"));
            }
            if hero.is_some() {
                ui.colored_label(GOLD, tr!("Учтён герой", "Hero considered"));
            }
        });
        ui.add_space(3.);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("build-rows")
            .auto_shrink([false, false]);
        if previous_scope != self.scope || before != (self.query.clone(), self.tier.clone(), v.grid)
        {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        // Measure on the frame after the click. An old panel above the
        // selection may still have occupied space on the click frame.
        let reveal = std::mem::take(&mut self.reveal_expanded);
        scroll.show(ui, |ui| {
            if rows.is_empty() {
                ui.label(tr!("Подходящих сборок нет", "No matching builds"));
                if ui
                    .button(tr!("Сбросить фильтры", "Reset filters"))
                    .clicked()
                {
                    self.tier = None;
                    self.scope = Scope::All;
                    self.query.clear();
                }
                return;
            }
            let width = ui.available_width().floor();
            let cols = if v.grid {
                ((width + 10.) / 248.).floor().clamp(1., 4.) as usize
            } else {
                1
            };
            let tile_w = ((width - 10. * (cols - 1) as f32) / cols as f32).floor();
            for group in rows.chunks(cols) {
                let (line, _) = ui.allocate_exact_size(
                    vec2(
                        width,
                        if v.grid {
                            149.
                        } else {
                            (ui.text_style_height(&egui::TextStyle::Body) * 2. + 26.).max(72.)
                        },
                    ),
                    Sense::hover(),
                );
                for (i, b) in group.iter().enumerate() {
                    let r = Rect::from_min_size(
                        line.min + vec2((tile_w + 10.) * i as f32, 0.),
                        vec2(tile_w, line.height()),
                    );
                    if ui.is_rect_visible(r) {
                        self.tile(ui, v, b, r, &mut pin, fits.get(b.title.as_str()));
                    }
                }
                if let Some(b) = group
                    .iter()
                    .find(|b| self.expanded.as_deref() == Some(&b.title))
                {
                    let panel = companion::surface().inner_margin(12).show(ui, |ui| {
                        detail::show(ui, v, b, &data.patch.patch_version, &mut pin)
                    });
                    if reveal {
                        let available = ui.clip_rect().height() - 2. * ui.spacing().item_spacing.y;
                        if panel.response.rect.height() <= available {
                            ui.scroll_to_rect(panel.response.rect, None);
                        } else if panel.inner.height() <= available {
                            ui.scroll_to_rect(panel.inner, Some(egui::Align::BOTTOM));
                        } else {
                            ui.scroll_to_rect(panel.inner, Some(egui::Align::TOP));
                        }
                    }
                }
            }
        });
        pin
    }
    fn tile(
        &mut self,
        ui: &mut Ui,
        v: &View<'_>,
        b: &Build,
        r: Rect,
        pin: &mut Option<String>,
        fit: Option<&Fit>,
    ) {
        let id = ui.id().with(&b.title);
        let favorite = v.pin == Some(&b.title);
        let open = self.expanded.as_deref() == Some(&b.title);

        let hit = ui
            .interact(r.with_max_x(r.right() - 46.), id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let star = ui
            .interact(
                Rect::from_center_size(
                    egui::pos2(
                        r.right() - 23.,
                        r.top() + if v.grid { 28. } else { r.height() / 2. },
                    ),
                    vec2(44., 44.),
                ),
                id.with("pin"),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if hit.clicked() {
            toggle(&mut self.expanded, &b.title);
            self.reveal_expanded = self.expanded.is_some();
            ui.ctx().request_repaint();
        }
        if star.clicked() {
            *pin = Some(b.title.clone());
        }
        let p = ui.painter();
        if favorite || hit.hovered() || open || v.grid {
            p.rect_filled(
                r,
                10,
                if favorite {
                    tint(SURFACE, GOLD, 8)
                } else if open || hit.hovered() {
                    RAISED
                } else {
                    SURFACE
                },
            );
        }
        if v.grid {
            p.rect_stroke(
                r,
                10,
                Stroke::new(1_f32, if favorite { GOLD } else { BORDER }),
                StrokeKind::Inside,
            );
        } else {
            p.line_segment(
                [r.left_bottom(), r.right_bottom()],
                Stroke::new(1_f32, BORDER),
            );
        }
        draw_star(ui, star.rect.center(), favorite, star.hovered());
        star.on_hover_text(if favorite {
            tr!("Снять метку сборки", "Unmark build")
        } else {
            tr!("Отмечать основу в магазине", "Mark core cards in the shop")
        });
        let badge = Rect::from_center_size(
            r.min
                + if v.grid {
                    vec2(28., 29.)
                } else {
                    vec2(33., r.height() / 2.)
                },
            vec2(34., 36.),
        );
        hud::tier_badge(ui, badge, b.tier.as_deref());
        let s = if v.grid {
            ((r.width() - 20.) / b.core.len().max(1) as f32 - 6.)
                .floor()
                .clamp(36., 48.)
        } else {
            56.
        };
        let capacity = if v.grid {
            ((r.width() - 20.) / (s + 6.)).floor()
        } else {
            ((r.width() - 315.) / (s + 6.)).floor()
        };
        let n = (capacity.max(0.) as usize).min(b.core.len());
        let start = if v.grid {
            r.left() + 12.
        } else {
            r.right() - 46. - (s + 6.) * n as f32
        };
        let end = if v.grid { r.right() - 46. } else { start - 6. };
        let x = badge.right() + 10.;
        let y = badge.center().y;
        let label_rect =
            |cy: f32| Rect::from_min_max(egui::pos2(x, cy - 11.), egui::pos2(end, cy + 11.));
        text_line(
            ui,
            label_rect(y - 10.),
            &guide(
                b,
                v.feed
                    .snapshot()
                    .map_or("", |d| d.patch.patch_version.as_str()),
            )
            .0,
            semibold(if v.grid { 15. } else { 17. }),
            TEXT,
            false,
        );
        let sub = [
            if favorite {
                tr!("Закреплено", "Pinned")
            } else {
                b.race.map(hud::tribe).unwrap_or_default()
            },
            difficulty(b.difficulty.as_deref()),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("  ·  ");
        if let Some(fit) = fit.filter(|_| !b.core.is_empty()) {
            let (n, total, buy) = (fit.owned, b.core.len(), fit.affordable);
            let status = tf!(
                "Ядро {n}/{total} · Доступно {buy}",
                "Core {n}/{total} · Can buy {buy}"
            );
            clipped(
                ui,
                label_rect(y + 13.),
                &status,
                13.,
                if n > 0 { hud::GREEN } else { MUTED },
            );
            if ui.rect_contains_pointer(label_rect(y + 13.)) {
                hit.clone().on_hover_text(&sub);
            }
        } else {
            clipped(ui, label_rect(y + 13.), &sub, 13., MUTED);
        }
        let mut hover = None;
        for (i, name) in b.core.iter().take(n).enumerate() {
            let rect = Rect::from_min_size(
                egui::pos2(
                    start + i as f32 * (s + 6.),
                    if v.grid {
                        r.top() + 62.
                    } else {
                        r.center().y - s / 2.
                    },
                ),
                vec2(s, s),
            );
            if i + 1 == n && n > 1 && n < b.core.len() {
                p.rect_filled(rect, 7, BORDER);
                p.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    format!("+{}", b.core.len() - n + 1),
                    FontId::proportional(15.),
                    TEXT,
                );
            } else {
                build_portrait(ui, v.art, b.id(name), name, rect);
                let status = detail::presence(v.shop, b, name, 0);
                status.paint(ui, rect);
                if ui.rect_contains_pointer(rect) {
                    hover = Some((name, rect, status));
                }
            }
        }
        if v.grid {
            clipped(
                ui,
                Rect::from_min_max(
                    r.left_bottom() + vec2(12., -28.),
                    r.right_bottom() - vec2(12., 4.),
                ),
                &b.core
                    .iter()
                    .map(|n| {
                        v.art
                            .display(b.id(n))
                            .map_or(n.as_str(), |f| f.name.as_str())
                    })
                    .collect::<Vec<_>>()
                    .join(" · "),
                12.,
                MUTED,
            );
        }
        if let Some((name, rect, status)) = hover {
            let note = status.note();
            card_preview(
                &hit,
                rect,
                v.art,
                b.id(name),
                name,
                note.as_ref().map(|(c, s)| (*c, s.as_str())),
            );
        } else if ui.fonts(|f| {
            f.layout_no_wrap(
                crate::i18n::build(&b.title),
                semibold(if v.grid { 15. } else { 17. }),
                TEXT,
            )
            .size()
            .x
        }) > end - x
            || n < b.core.len()
        {
            hit.on_hover_ui(|ui| {
                ui.strong(crate::i18n::build(&b.title));
                ui.label(
                    b.core
                        .iter()
                        .map(|n| {
                            v.art
                                .display(b.id(n))
                                .map_or(n.as_str(), |f| f.name.as_str())
                        })
                        .collect::<Vec<_>>()
                        .join(" · "),
                );
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn sample_build() -> Build {
        Build {
            guide: None,
            description: None,
            title: "Magnetic engine".into(),
            tier: Some("A".into()),
            difficulty: Some("Medium".into()),
            race: Some("MECHANICAL"),
            core: vec!["Core".into(), "Support".into(), "Third".into()],
            synergy: vec!["Upgrade".into()],
            commit: vec!["Deflect".into()],
            card_ids: Default::default(),
        }
    }
    #[test]
    fn correction_accepts_only_one_edit() {
        assert!(near_word("бран", "бранн"));
        assert!(near_word("браннн", "бранн"));
        assert!(near_word("бронн", "бранн"));
        assert!(!near_word("бранн", "бранн"));
        assert!(!near_word("бран", "бронн"));
    }

    #[test]
    fn finds_cards_and_russian_tribes_inside_the_selected_tier() {
        let b = sample_build();
        for q in [
            "magnetic",
            "third",
            "мехи",
            "механизм",
            "upgrade",
            "deflect",
            "",
        ] {
            assert!(matches(&b, q, Some("A")));
            assert!(!matches(&b, q, Some("S")));
        }
        crate::i18n::set(crate::i18n::Language::English);
        assert!(matches(&b, "механизм", Some("A")));
        let mut magnetic = sample_build();
        magnetic.title = "Mechs - Magnetic".into();
        assert!(matches(&magnetic, "магнетизм", Some("A")));
        crate::i18n::set(crate::i18n::Language::Russian);
        assert!(!matches(&b, "murloc", None));
        let mut selected = None;
        toggle(&mut selected, &b.title);
        assert_eq!(selected.as_ref(), Some(&b.title));
        toggle(&mut selected, &b.title);
        assert!(selected.is_none());
    }

    #[test]
    fn expanded_card_reveals_text_only_after_continuous_hover() {
        let mut art = Art::new(None);
        let mut db: crate::hero_stats::Aliases =
            serde_json::from_str(r#"{"names":{},"skins":{}}"#).unwrap();
        db.faces.insert(
            "TEST CARD".into(),
            crate::hero_stats::CardFace {
                name: "Core".into(),
                tier: 2,
                text: "Taunt. Battlecry: Draw a card.".into(),
                tribe: "Beast".into(),
                stats: Some((2, 3)),
                price: None,
                health_price: false,
            },
        );
        art.catalogue = Some(std::sync::Arc::new(db));
        let mut build = sample_build();
        build.card_ids.insert("Core".into(), "TEST CARD".into());
        let ctx = egui::Context::default();
        let frame = |time: f64, x: f32| {
            let output = ctx.run(
                egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000., 640.))),
                    events: vec![egui::Event::PointerMoved(egui::pos2(x, 25.))],
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        detail::expanded_cards(ui, &art, &build, &build.core, None)
                    });
                },
            );
            output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Mesh(m) if m.texture_id != egui::TextureId::default() => {
                        Some(m.vertices[0].color.a())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        frame(0., 800.);
        assert_eq!(frame(0.1, 25.), [255]);
        assert_eq!(frame(0.39, 26.), [255]);
        let fading = frame(0.46, 25.);
        assert_eq!(fading.len(), 2);
        assert!((1..255).contains(&fading[1]));
        assert_eq!(frame(0.6, 25.), [255, 255]);
        assert!(frame(0.7, 800.).is_empty());
        assert_eq!(frame(0.8, 25.), [255]);
    }

    #[test]
    fn expanded_names_wrap_without_clipping_or_overlapping() {
        let art = Art::new(None);
        let mut build = sample_build();
        build.core = vec![
            "Тит Ривендер".into(),
            "Безудержный танцор".into(),
            "Земляной боронильщик".into(),
            "Добрый джинн".into(),
            "Сверхдлинноеназваниебезпробелов".into(),
            "Timewarped Sanctifier".into(),
            "Very Hungry Winterfinner".into(),
        ];
        let ctx = egui::Context::default();
        hud::install(&ctx);
        for (width, scale) in [(240., 1.), (490., 1.3), (810., 1.), (810., 1.3)] {
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1200.))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        hud::style(ui, &Default::default(), scale);
                        let max = ui.available_width();
                        detail::expanded_cards(ui, &art, &build, &build.core, None);
                        assert!(
                            ui.min_rect().width() <= max + 1.,
                            "width {width} scale {scale}: {} > {max}",
                            ui.min_rect().width()
                        );
                    });
                },
            );
            let mut labels = Vec::new();
            for shape in output.shapes {
                if let egui::Shape::Text(text) = shape.shape
                    && build.core.iter().any(|n| n == text.galley.text())
                {
                    let bounds = text.visual_bounding_rect();
                    assert!(!text.galley.elided);
                    assert!(shape.clip_rect.contains_rect(bounds));
                    assert!(labels.iter().all(|r| !bounds.intersects(*r)));
                    labels.push(bounds);
                }
            }
            assert_eq!(labels.len(), build.core.len());
        }
    }

    #[test]
    fn sidebar_and_expanded_comps_fit_both_window_sizes() {
        let art = Art::new(None);
        let feed = BuildsFeed::sample(vec![sample_build()]);
        for (width, height) in [(520., 420.), (1080., 740.)] {
            for grid in [true, false] {
                let ctx = egui::Context::default();
                hud::install(&ctx);
                let mut v = View {
                    feed: &feed,
                    hero: None,
                    shop: None,
                    lobby: None,
                    art: &art,
                    pin: Some("Magnetic engine with a very long build title that should truncate"),
                    grid,
                };
                let mut browser = Browser {
                    expanded: Some("Magnetic engine".into()),
                    ..Default::default()
                };
                let mut tab = companion::MainTab::Builds;
                let mut collapsed = false;
                for _ in 0..2 {
                    let input = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, height))),
                        ..Default::default()
                    };
                    let _ = ctx.run(input, |ctx| {
                        companion::sidebar(ctx, &mut tab, &mut collapsed, false, true);
                        egui::CentralPanel::default()
                            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(22, 18)))
                            .show(ctx, |ui| {
                                hud::style(ui, &Default::default(), 1.);
                                ui.spacing_mut().item_spacing = vec2(8., 8.);
                                let max = ui.available_width();
                                if !grid {
                                    v.pin = None;
                                    let next = crate::planner::Pivot {
                                        title: "Magnetic engine".into(),
                                        reason: "Лавка №2 · Модуль   /   На столе · Отражатор   /   Есть 1/4 основы".into(),
                                    };
                                    assert!(!companion::build_suggestion(ui, &next));
                                }
                                assert!(browser.show(ui, &mut v).is_none());
                                assert!(
                                    ui.min_rect().width() <= max + 1.,
                                    "content {} exceeds {max}",
                                    ui.min_rect().width()
                                );
                            });
                    });
                }
            }
        }
    }

    #[test]
    fn unpin_is_available_without_a_loaded_build_list() {
        let art = Art::new(None);
        let feed = BuildsFeed::default();
        let mut browser = Browser::default();
        let ctx = egui::Context::default();
        hud::install(&ctx);
        let pos = egui::pos2(448., 28.);
        let mut frame = |events| {
            let mut selected = None;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(520., 420.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        selected = browser.show(
                            ui,
                            &mut View {
                                feed: &feed,
                                hero: None,
                                shop: None,
                                lobby: None,
                                art: &art,
                                pin: Some("Test"),
                                grid: true,
                            },
                        );
                    });
                },
            );
            selected
        };
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        assert_eq!(frame(vec![]), None);
        assert_eq!(
            frame(vec![egui::Event::PointerMoved(pos), button(true)]),
            None
        );
        assert_eq!(frame(vec![button(false)]).as_deref(), Some("Test"));
    }

    #[test]
    fn opening_a_build_brings_all_cards_into_view_once() {
        let art = Art::new(None);
        let names = [
            "Тит Ривендер",
            "Безудержный танцор",
            "Земляной боронильщик",
            "Добрый джинн",
            "Страшный ара",
        ];
        let feed = BuildsFeed::sample(
            (0..14)
                .map(|i| {
                    let mut b = sample_build();
                    b.title = format!("Build {i}");
                    b.core = names.iter().map(|n| n.to_string()).collect();
                    b.synergy.clear();
                    b.commit.clear();
                    b
                })
                .collect(),
        );
        for (grid, width, height, target) in [
            (true, 840., 540., "Build 6"),
            (false, 840., 540., "Build 4"),
            (true, 392., 370., "Build 0"),
        ] {
            let ctx = egui::Context::default();
            hud::install(&ctx);
            let mut browser = Browser::default();
            let mut view = View {
                feed: &feed,
                hero: None,
                shop: None,
                lobby: None,
                art: &art,
                pin: None,
                grid,
            };
            let mut frame = |events| {
                ctx.run(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, height))),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            hud::style(ui, &Default::default(), 1.);
                            ui.spacing_mut().item_spacing = vec2(8., 8.);
                            browser.show(ui, &mut view);
                        });
                    },
                )
            };
            let pos = frame(vec![])
                .shapes
                .into_iter()
                .find_map(|s| match s.shape {
                    egui::Shape::Text(t) if t.galley.text() == target => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap();
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(vec![egui::Event::PointerMoved(pos), button(true)]);
            frame(vec![button(false)]);
            for _ in 0..30 {
                frame(vec![]);
            }
            let visible = |out: egui::FullOutput| {
                out.shapes
                    .iter()
                    .filter(|s| {
                        let egui::Shape::Text(t) = &s.shape else {
                            return false;
                        };
                        names.contains(&t.galley.text())
                            && s.clip_rect.contains_rect(t.visual_bounding_rect())
                    })
                    .count()
            };
            assert_eq!(visible(frame(vec![])), names.len(), "{grid} {width}");
            frame(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0., -480.),
                modifiers: Default::default(),
            }]);
            for _ in 0..30 {
                frame(vec![]);
            }
            assert!(visible(frame(vec![])) < names.len());
        }
    }

    #[test]
    fn pointer_clicks_keep_pin_and_expansion_independent() {
        let art = Art::new(None);
        let feed = BuildsFeed::sample(vec![sample_build()]);
        let ctx = egui::Context::default();
        hud::install(&ctx);
        let mut browser = Browser::default();
        let mut view = View {
            feed: &feed,
            hero: None,
            shop: None,
            lobby: None,
            art: &art,
            pin: None,
            grid: false,
        };
        let mut frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(840., 640.))),
                events,
                ..Default::default()
            };
            let mut selected = None;
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    hud::style(ui, &Default::default(), 1.);
                    ui.spacing_mut().item_spacing = vec2(8., 8.);
                    selected = browser.show(ui, &mut view);
                });
            });
            (selected, view.grid, browser.expanded.clone())
        };
        frame(vec![]);
        let mut click = |x, y| {
            let pos = egui::pos2(x, y);
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(vec![egui::Event::PointerMoved(pos), button(true)]);
            frame(vec![button(false)])
        };
        let title = Some("Magnetic engine".to_string());
        assert_eq!(click(810., 170.), (title.clone(), false, None));
        assert_eq!(click(160., 170.), (None, false, title.clone()));
        assert_eq!(click(790., 68.), (None, true, title.clone()));
        assert_eq!(click(710., 68.), (None, false, title));
    }
}
