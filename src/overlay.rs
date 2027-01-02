use crate::{
    compositions::{BuildsFeed, ranked_builds},
    hero_advice::HeroContext,
    hero_log::LogReader,
    hero_stats::StatsFeed,
    hud::{self, BLUE, GOLD, GREEN, MUTED, TEXT, WARN},
    native_markers::{MarkerSpec, NativeMarkers},
    ocr::{CaptureRequest, LobbyOcr},
    purchase::{Advice, PurchaseHint, TurnPlan, offer_fit},
    recruit::{RecruitCard, RecruitSnapshot, RecruitView, TimewarpShop},
    settings::Settings,
    spatial::{Accent, Marker, RowLayout, pixel_region},
    timewarp::{best_bundle, candidates},
    tribes::TRIBES,
    windows::{ForegroundGame, OverlayWindow, hud_digits, screen_cursor},
};
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use global_hotkey::{
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    hotkey::{Code, HotKey, Modifiers},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

mod brief;
mod builds;
mod context;
mod heroes;
mod preferences;
use context::Phase;

const MAIN_TITLE: &str = "Rollbert";
const WIDTH: f32 = 310.0;
const PAGE_SIZE: usize = 6;
const POLL: Duration = Duration::from_millis(50);

// The side margin guides placement only. Size the contents in logical points,
// reserving the panel's two 10-point margins and one-point strokes.
fn panel_scale(percent: u8, max_width: f32) -> f32 {
    (percent as f32 / 100.).min(((max_width - 22.) / WIDTH).max(0.1))
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Tab {
    #[default]
    Match,
    Meta,
    Action,
    Sales,
}
impl Tab {
    const ALL: [Self; 4] = [Self::Match, Self::Meta, Self::Action, Self::Sales];
    fn key(self) -> (usize, &'static str) {
        match self {
            Self::Match => (1, tr!("Матч", "Match")),
            Self::Meta => (2, tr!("Сборки", "Builds")),
            Self::Action => (3, tr!("План", "Plan")),
            Self::Sales => (4, tr!("Продажа", "Sell")),
        }
    }
}
pub(crate) fn hud_help() -> String {
    Tab::ALL
        .map(|tab| {
            let (key, name) = tab.key();
            let extra = match tab {
                Tab::Meta => tr!(" · листать", " · cycle"),
                _ => "",
            };
            format!("{key}  {name}{extra}")
        })
        .join("    ")
}
#[derive(Default)]
struct HudPages {
    last_phase: Option<(u64, Phase)>,
    tab: Tab,
    show_waiting: bool,
    meta_page: usize,
    rows_per_page: Option<usize>,
}
impl HudPages {
    fn toggle(&mut self, enabled: &mut bool, waiting: bool) {
        // An enabled HUD can still be invisible while waiting for the first game event.
        let idle = waiting && self.tab == Tab::Match;
        *enabled = !*enabled || (idle && !self.show_waiting);
        self.show_waiting = idle && *enabled;
    }

    fn fit(&mut self, height: f32, font: f32) {
        let available = (height - 20. * font.clamp(13., 16.)).max(0.);
        let rows = (available / builds::row_height(font)).floor();
        self.rows_per_page = Some((rows as usize).clamp(1, PAGE_SIZE));
    }
    fn page_size(&self) -> usize {
        self.rows_per_page.unwrap_or(PAGE_SIZE)
    }
    fn page_count(&self, n: usize) -> usize {
        n.div_ceil(self.page_size()).max(1)
    }
    fn clamp(&mut self, n: usize) {
        self.meta_page = self.meta_page.min(self.page_count(n) - 1);
    }
    fn select(&mut self, tab: Tab, n: usize) {
        if tab == Tab::Meta && self.tab == tab {
            self.meta_page = (self.meta_page + 1) % self.page_count(n);
        } else if tab != self.tab {
            self.meta_page = 0;
        }
        self.tab = tab;
        self.clamp(n);
    }
}
#[derive(Default)]
struct HudKeys {
    previous: Option<[bool; 4]>,
}
impl HudKeys {
    fn update(&mut self, sample: Option<([bool; 4], bool)>) -> Option<Tab> {
        let Some((now, modified)) = sample else {
            self.previous = None;
            return None;
        };
        let previous = self.previous.replace(now)?;
        if modified {
            return None;
        }
        Tab::ALL.into_iter().find(|tab| {
            let i = tab.key().0 - 1;
            now[i] && !previous[i]
        })
    }
}
use crate::companion::{self, MainTab};
struct Hotkeys {
    _manager: GlobalHotKeyManager,
    receiver: Receiver<GlobalHotKeyEvent>,
    toggle: HotKey,
    edit: HotKey,
    reset: HotKey,
    main: HotKey,
    quit: HotKey,
}
impl Hotkeys {
    fn new(ctx: &egui::Context) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let manager = GlobalHotKeyManager::new()?;
        let key = |code| HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), code);
        let (toggle, edit, reset, main, quit) = (
            key(Code::KeyO),
            key(Code::KeyE),
            key(Code::KeyR),
            key(Code::KeyM),
            key(Code::KeyQ),
        );
        manager.register_all(&[toggle, edit, reset, main, quit])?;
        let (tx, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e| {
            let _ = tx.send(e);
            ctx.request_repaint();
        }));
        Ok(Self {
            _manager: manager,
            receiver,
            toggle,
            edit,
            reset,
            main,
            quit,
        })
    }
}
#[derive(Default)]
struct Practice {
    key: Option<u64>,
    revealed: bool,
}
impl Practice {
    fn sync(&mut self, key: Option<u64>) -> bool {
        if self.key == key {
            return false;
        }
        self.key = key;
        self.revealed = false;
        true
    }
    fn hidden(&self) -> bool {
        self.key.is_some() && !self.revealed
    }
}
struct PanelDrag {
    cursor: [i32; 2],
    offset: Vec2,
}
struct Overlay {
    window: OverlayWindow,
    game: ForegroundGame,
    hotkeys: Hotkeys,
    tray: crate::tray::Tray,
    log: LogReader,
    log_config: crate::log_config::Status,
    history: crate::history::History,
    stats: StatsFeed,
    compass: crate::tavern_compass::Feed,
    manacost: crate::manacost::Feed,
    hovered_hero: Option<u32>,
    builds: BuildsFeed,
    ocr: LobbyOcr,
    settings: Settings,
    saved: Settings,
    path: Option<PathBuf>,
    save_attempt: Option<Instant>,
    error: Option<String>,
    editing: bool,
    drag: Option<PanelDrag>,
    plan: crate::planner::Plan,
    turn: TurnPlan,
    planned: Option<(u64, Instant)>,
    battle: crate::battle::Cache,
    meta_ui: crate::meta_ui::Browser,
    art: crate::art::Art,
    native_markers: NativeMarkers,
    widgets: NativeMarkers,
    widget_error: Option<String>,
    layout_editor: bool,
    hovered: Option<u32>,
    library: crate::library::Editor,
    practice: Practice,
    pins_for_next_game: bool,
    pinned: std::collections::BTreeSet<String>,
    pinned_build: crate::planner::BuildPin,
    battle_key: Option<(u64, bool)>,
    match_id: u64,
    search_start: Option<(
        u64,
        Option<String>,
        std::collections::BTreeSet<String>,
        crate::history::episode::Spending,
    )>,
    hero_plates: bool,
    result_since: Option<Instant>,
    marker_error: Option<String>,
    live_battle: crate::battle::LiveForecast,
    odds_failed: bool,
    updates: crate::updates::Updates,
    main_open: bool,
    main_focus: bool,
    main_tab: MainTab,
    preference_section: preferences::Section,
    hud: HudPages,
    build_ui: builds::BuildUi,
    keys: HudKeys,
}
pub(crate) fn run() -> eframe::Result {
    eframe::run_native(
        MAIN_TITLE,
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_title("Rollbert Overlay")
                .with_icon(companion::window_icon())
                .with_inner_size([1.0, 1.0])
                .with_transparent(true)
                .with_decorations(false)
                .with_active(false)
                .with_always_on_top()
                .with_taskbar(false)
                .with_resizable(false),
            renderer: eframe::Renderer::Glow,
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(Overlay::new(cc)?))),
    )
}
fn main_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("main-window")
}
fn number(n: Option<i32>) -> String {
    n.map_or_else(|| "?".to_owned(), |n| n.to_string())
}
fn stat(n: Option<f64>) -> String {
    n.map_or_else(|| "--".to_owned(), |n| format!("{n:.2}"))
}

fn layout_sliders(ui: &mut egui::Ui, layout: &mut RowLayout) {
    ui.add(
        egui::Slider::new(&mut layout.center_x, 0.25..=0.75)
            .text(tr!("Центр", "Center"))
            .fixed_decimals(3),
    );
    ui.add(
        egui::Slider::new(&mut layout.label_y, 0.06..=0.88)
            .text(tr!("Высота", "Height"))
            .fixed_decimals(3),
    );
    ui.add(
        egui::Slider::new(&mut layout.step_h, 0.065..=0.42)
            .text(tr!("Шаг", "Spacing"))
            .fixed_decimals(3),
    );
}
impl Overlay {
    fn new(
        cc: &eframe::CreationContext<'_>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        hud::install(&cc.egui_ctx);
        let RawWindowHandle::Win32(raw) = cc.window_handle()?.as_raw() else {
            return Err("Win32 window required".into());
        };
        let window = OverlayWindow::new(raw.hwnd.get() as _)?;
        let path = Settings::path();
        let settings = Settings::load(path.as_deref());
        crate::i18n::set(settings.language);
        let log_config = crate::log_config::Status::check();
        let main_tab = MainTab::initial(&log_config);
        Ok(Self {
            window,
            game: ForegroundGame::default(),
            hotkeys: Hotkeys::new(&cc.egui_ctx)?,
            tray: crate::tray::Tray::new(raw.hwnd.get() as _),
            log: Default::default(),
            log_config,
            history: crate::history::History::load(path.as_deref()),
            stats: Default::default(),
            compass: Default::default(),
            manacost: Default::default(),
            hovered_hero: None,
            builds: Default::default(),
            ocr: Default::default(),
            saved: settings.clone(),
            settings,
            plan: Default::default(),
            turn: Default::default(),
            planned: None,
            battle: Default::default(),
            meta_ui: Default::default(),
            art: crate::art::Art::new(
                path.as_deref()
                    .and_then(|p| p.parent())
                    .map(|p| p.join("cache/portraits")),
            ),
            path,
            save_attempt: None,
            error: None,
            editing: false,
            drag: None,
            native_markers: NativeMarkers::default(),
            widgets: NativeMarkers::default(),
            widget_error: None,
            layout_editor: false,
            hovered: None,
            library: Default::default(),
            practice: Default::default(),
            pins_for_next_game: false,
            pinned: Default::default(),
            pinned_build: Default::default(),
            battle_key: None,
            match_id: 0,
            search_start: None,
            hero_plates: false,
            result_since: None,
            marker_error: None,
            live_battle: Default::default(),
            odds_failed: false,
            updates: crate::updates::Updates::start(),
            main_open: true,
            main_focus: false,
            main_tab,
            preference_section: Default::default(),
            hud: Default::default(),
            build_ui: Default::default(),
            keys: Default::default(),
        })
    }
    fn usable(&self) -> bool {
        !self.log.catching_up() && !self.log.game.capped
    }
    fn waiting_for_match(&self) -> bool {
        self.usable()
            && !self.log.game.pick.visible()
            && self.log.game.hud_view().is_none()
            && self.log.game.hud_result().is_none()
    }
    fn waiting_hud_pin(&self) -> Option<&str> {
        self.pinned_build
            .pending_title()
            .filter(|_| self.settings.widgets.build_enabled())
    }
    fn waiting_message(&self) -> &'static str {
        use crate::log_config::Status;
        let game = self.game.log_location().map(|(_, start)| start);
        if matches!(self.log_config, Status::Restart(start) if Some(start) == game) {
            tr!(
                "Запись включена. После партии полностью закрой Hearthstone и запусти игру заново.",
                "Logging enabled. After this match, quit and restart Hearthstone."
            )
        } else if matches!(self.log_config, Status::Missing) {
            tr!(
                "Для подсказок нужен журнал игры. Включи Power.log на вкладке «Матч» в Rollbert (Ctrl+Shift+M).",
                "Tips require game logging. Enable Power.log on the Match tab in Rollbert (Ctrl+Shift+M)."
            )
        } else if matches!(self.log_config, Status::Error(_)) {
            tr!(
                "Не удалось настроить log.config.",
                "Could not configure log.config."
            )
        } else if game.is_none() {
            tr!(
                "Запусти Hearthstone и открой окно игры.",
                "Start Hearthstone and focus the game window."
            )
        } else if self.log.read_failed {
            tr!(
                "Не удалось прочитать Power.log. Проверь доступ к папке Logs игры. Rollbert повторит попытку автоматически.",
                "Could not read Power.log. Check access to the game's Logs folder. Rollbert will retry automatically."
            )
        } else if self.log.source().is_none() {
            tr!(
                "Hearthstone запущен, но Power.log пока нет. Если матч уже идёт, перезапусти игру после партии.",
                "Hearthstone is running but Power.log is missing. If already playing, restart the game after this match."
            )
        } else if self.log.offset == 0 {
            tr!(
                "Power.log пуст. Если матч уже идёт, полностью закрой Hearthstone после партии и запусти заново.",
                "Power.log is empty. If already playing, quit and restart Hearthstone after this match."
            )
        } else if self.log.game.pick.unsupported_mode() {
            tr!(
                "В журнале другой режим. Подсказки работают только в одиночных «Полях сражений», без дуэтов.",
                "The log shows another mode. Tips are available only in Solo Battlegrounds. Duos are unsupported."
            )
        } else if self.log.game.pick.solo() {
            tr!(
                "Одиночная партия найдена. Ждём данные о выборе героя или таверне.",
                "Solo match found. Waiting for hero selection or Tavern data."
            )
        } else {
            tr!(
                "Power.log читается. Ждём начала одиночной партии «Полей сражений».",
                "Reading Power.log. Waiting for a Solo Battlegrounds match to start."
            )
        }
    }
    fn save(&mut self) {
        if self.saved == self.settings {
            return;
        }
        self.save_attempt = Some(Instant::now());
        match self
            .path
            .as_ref()
            .ok_or_else(|| "Settings directory unavailable".to_owned())
            .and_then(|p| self.settings.save(p).map_err(|e| e.to_string()))
        {
            Ok(()) => {
                self.saved = self.settings.clone();
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
    }
    fn hero_context(&self) -> Option<HeroContext<'_>> {
        if !self.usable() {
            return None;
        }
        let game = &self.log.game;
        let view = game.hud_view()?;
        let stats = self.stats.verified_hero(game.pick.build, game.hero_id()?)?;
        let action_power = match view {
            RecruitView::Tavern(s) => s.hero_power.as_ref().map(|p| p.card_id.as_str()),
            _ => None,
        };
        Some(HeroContext {
            stats,
            detail: self
                .compass
                .current
                .as_ref()
                .and_then(|r| r.details.get(&stats.hero_id)),
            power_id: action_power.or_else(|| game.recruit.local_hero_power_id()),
            lobby: game.recruit.lobby_races(),
        })
    }
    fn handle_hotkeys(&mut self, ctx: &egui::Context, active: bool) {
        while let Ok(e) = self.hotkeys.receiver.try_recv() {
            if e.state != HotKeyState::Pressed {
                continue;
            }
            if e.id == self.hotkeys.quit.id() {
                self.save();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else if e.id == self.hotkeys.toggle.id() {
                let waiting = active
                    && !self.editing
                    && self.waiting_for_match()
                    && self.waiting_hud_pin().is_none();
                self.hud.toggle(&mut self.settings.enabled, waiting);
            } else if e.id == self.hotkeys.edit.id() && active && self.settings.enabled {
                self.editing = !self.editing;
            } else if e.id == self.hotkeys.reset.id() {
                self.settings.widgets.reset();
                self.settings.panel_offset = [16., 16.];
                self.settings.dock_right = true;
                self.settings.opacity = 90;
                self.settings.hud_scale = 100;
                self.settings.font_size = 15;
                self.settings.shop_layout = RowLayout::default();
                self.settings.discover_layout = RowLayout::discover_default();
                self.settings.timewarp_layout = RowLayout::timewarp_default();
            } else if e.id == self.hotkeys.main.id() {
                let focused = ctx.input(|i| {
                    i.raw
                        .viewports
                        .get(&main_id())
                        .is_some_and(|v| v.focused == Some(true) && v.minimized != Some(true))
                });
                self.main_open = !(self.main_open && focused);
                self.main_focus = self.main_open;
                if !self.main_open {
                    self.tray.notify_hidden();
                }
            }
        }
    }
    fn build_count(&self) -> usize {
        self.builds.snapshot().map_or(0, |s| {
            ranked_builds(
                &s.rows,
                self.usable().then_some(self.log.game.recruit.lobby_races()),
                None,
            )
            .len()
        })
    }
    fn name<'a>(&'a self, c: &'a RecruitCard) -> &'a str {
        c.card_id
            .as_deref()
            .and_then(|id| self.art.catalogue.as_ref()?.localized_name(id))
            .unwrap_or_else(|| self.log.game.recruit.card_name(c))
    }
    fn draw_tribes(&mut self, ui: &mut egui::Ui) {
        if !self.usable() {
            ui.label(tr!("Обновляем данные матча…", "Updating match data…"));
            return;
        }
        ui.heading(tr!("Расы лобби", "Lobby types"));
        if self.log.game.hud_result().is_some() {
            hud::small(
                ui,
                tr!(
                    "Матч завершён. Распознавание продолжится при выборе героя.",
                    "Match finished. Detection resumes at hero selection."
                ),
            );
        } else {
            hud::small(
                ui,
                self.ocr
                    .status(self.settings.auto_ocr, &self.log.game.recruit),
            );
        }
        egui::Grid::new("lobby").striped(true).show(ui, |ui| {
            for &(key, _) in TRIBES {
                let value = self.log.game.recruit.lobby_races().get(key).copied();
                let source = self.log.game.recruit.race_source(key);
                ui.label(hud::tribe(key));
                {
                    let mut next = value;
                    ui.selectable_value(&mut next, Some(true), tr!("Есть", "In"));
                    ui.selectable_value(&mut next, Some(false), tr!("Нет", "Out"));
                    ui.selectable_value(&mut next, None, "?");
                    if next != value {
                        self.log.game.recruit.set_race(key, next);
                    }
                }
                ui.small(if source == "Manual" {
                    tr!("Вручную", "Manual")
                } else {
                    source
                });
                ui.end_row();
            }
        });
        if !self.log.game.recruit.observed_races().is_empty() {
            hud::small(
                ui,
                tf!(
                    "Встречались в магазине: {}",
                    "Seen in shop: {}",
                    self.log
                        .game
                        .recruit
                        .observed_races()
                        .iter()
                        .map(|k| hud::tribe(k))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
        }
    }
    fn draw_hero_stats(&self, ui: &mut egui::Ui, compact: bool) {
        if compact && self.hud.tab == Tab::Match {
            self.hero_comparison(ui);
            return;
        }
        ui.heading(tr!("Выбор героя", "Hero selection"));
        self.hero_source(ui);
        let pick = &self.log.game.pick;
        let best = self.best_slot();
        if self.stats.patch_unverified() {
            ui.colored_label(
                GOLD,
                tr!("Патч пока не подтверждён", "Patch not yet verified"),
            );
        }
        if !compact && (self.stats.loading() || self.compass.loading() || self.manacost.loading()) {
            ui.small(tr!("Загружаем статистику…", "Loading stats…"));
        }
        hud::small(
            ui,
            tr!(
                "Среднее место и топ-4 в Solo · от 20 игр",
                "Solo average and top 4 · at least 20 games"
            ),
        );
        for (&slot, id) in &pick.offers {
            let Some(s) = self.stats.hero(pick.build, id) else {
                ui.label(format!(
                    "{slot}. {}  ·  —",
                    crate::i18n::card(id, self.log.game.recruit.hero_name(id))
                ));
                continue;
            };
            let label = crate::i18n::card(&s.hero_id, hud::hero_name(s, crate::i18n::english()));
            let best = best == Some(slot);
            ui.separator();
            let title = format!(
                "{slot}. {label}{}",
                if best {
                    tr!("  ·  лучшее среднее", "  ·  best average")
                } else {
                    ""
                }
            );
            let col = if best { GREEN } else { TEXT };
            if compact {
                hud::line(ui, title, col);
            } else {
                ui.horizontal(|ui| {
                    crate::meta_ui::small_portrait(ui, &self.art, Some(&s.hero_id), &label, 46.);
                    hud::line(ui, title, col);
                });
            }
            let rating = self.placement(s);
            ui.label(tf!(
                "{}  ·  {}  ·  Топ-4 {}  ·  Топ-1 {}",
                "{}  ·  {}  ·  Top 4 {}  ·  1st {}",
                rating.badge,
                stat(rating.avg),
                hud::rate(rating.top4),
                hud::rate(rating.first)
            ));
            if !compact {
                self.samples(ui, s);
            }
            let context = self.offer_context(s);
            if !self.stats.patch_unverified() {
                let hits: Vec<_> = TRIBES
                    .iter()
                    .filter_map(|&(k, _)| {
                        (context.lobby.get(k) == Some(&true) && context.prefers(k))
                            .then_some(hud::tribe(k))
                    })
                    .collect();
                let options = self.offer_builds(&context);
                if options.is_empty()
                    && let Some(note) = context.tribe_note()
                {
                    hud::small(ui, note);
                } else if !hits.is_empty() {
                    hud::small(ui, tf!("Подходят: {}", "Good fit: {}", hits.join(", ")));
                }
                for option in options {
                    option.show(ui, !compact, &self.art);
                }
            }
        }
    }
    fn draw_hero(&self, ui: &mut egui::Ui) {
        if let Some(h) = self.hero_context() {
            let name = crate::i18n::card(
                &h.stats.hero_id,
                hud::hero_name(h.stats, crate::i18n::english()),
            );
            ui.horizontal(|ui| {
                crate::meta_ui::small_portrait(ui, &self.art, Some(&h.stats.hero_id), &name, 46.);
                ui.strong(name);
            });
            if h.detail.is_none() {
                ui.small(tr!(
                    "Пока мало партий за этого героя",
                    "Too few games for this hero"
                ));
            }
            if h.power_id.is_some_and(|id| !h.original_power(id)) {
                ui.small(tr!("Сила героя изменилась", "Hero Power changed"));
            }
        } else if let Some(id) = self.log.game.hero_id() {
            ui.strong(crate::i18n::card(id, self.log.game.recruit.hero_name(id)));
        }
    }
    fn companion_meta(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.library.open, false, tr!("Мета сборок", "Builds"));
            ui.selectable_value(&mut self.library.open, true, tr!("Мои сборки", "My builds"));
        });
        if self.library.open {
            let lobby = self.usable()
                && (self.log.game.pick.visible() || self.log.game.hud_view().is_some());
            if let Some(ids) = self.library.show(
                ui,
                &self.art,
                &mut self.settings.templates,
                &self.pinned,
                lobby.then_some(self.log.game.recruit.lobby_races()),
            ) {
                self.library.marks = ids;
                self.library.assigned = lobby.then_some(self.log.game.id);
            }
            if let Some(err) = &self.error {
                ui.colored_label(GOLD, tf!("Ошибка сохранения · {err}", "Save error · {err}"));
            } else if self.settings.templates != self.saved.templates {
                hud::small(ui, tr!("Сохраняем изменения…", "Saving changes…"));
            }
            return;
        }
        self.build_suggestion(ui);
        let mut browser = std::mem::take(&mut self.meta_ui);
        let hero = self
            .hero_context()
            .filter(|_| self.stats.live_patch() == self.builds.snapshot().map(|s| &s.patch));
        let mut view = crate::meta_ui::View {
            shop: match self.log.game.hud_view() {
                Some(RecruitView::Tavern(s)) if self.usable() => Some((s, &self.log.game.recruit)),
                _ => None,
            },
            feed: &self.builds,
            hero,
            art: &self.art,
            pin: self.pinned_build.title(),
            grid: self.settings.meta_grid,
            lobby: self.usable().then_some(self.log.game.recruit.lobby_races()),
        };
        let clicked = browser.show(ui, &mut view);
        self.settings.meta_grid = view.grid;
        self.meta_ui = browser;
        if let Some(title) = clicked {
            let active = self.usable()
                && (self.log.game.pick.visible() || self.log.game.hud_view().is_some());
            self.pinned_build
                .toggle(title, active.then_some(self.log.game.id));
        }
    }
    fn card_icon(&self, ui: &mut egui::Ui, c: &RecruitCard) {
        if ui.ctx().viewport_id() == main_id() {
            crate::meta_ui::small_portrait(ui, &self.art, c.card_id.as_deref(), self.name(c), 36.);
        }
    }
    fn cards(&self, ui: &mut egui::Ui, title: &str, cards: &[RecruitCard]) {
        ui.strong(title);
        if cards.is_empty() {
            ui.small(tr!("Нет известных карт", "No known cards"));
        }
        if ui.ctx().viewport_id() == main_id() && !cards.is_empty() && cards.len() <= 8 {
            companion::strip(ui, &self.art, cards, |c| self.name(c), None);
            return;
        }
        for c in cards {
            let detail = if c.spell {
                tf!("Цена {}", "Cost {}", number(c.buy_cost))
            } else {
                format!("{}/{}", number(c.attack), number(c.health))
            };
            ui.horizontal_wrapped(|ui| {
                self.card_icon(ui, c);
                ui.label(format!("#{} {}", c.slot, self.name(c)));
                ui.small(detail);
            });
        }
    }
    fn draw_opponents(&self, ui: &mut egui::Ui) {
        if !self.usable() {
            hud::small(ui, tr!("Обновляем данные матча", "Updating match data"));
            return;
        }
        let log = &self.log.game.recruit;
        let current = log.hud_opponent().map(|o| o.player);
        if let Some(RecruitView::Tavern(s)) = self.log.game.hud_view()
            && let Some(o) = log.next_board()
        {
            hud::line(
                ui,
                tf!(
                    "Следующий · №{} · видели на ходу {}",
                    "Next · #{} · seen on turn {}",
                    o.player,
                    o.turn
                ),
                GOLD,
            );
            hud::small(
                ui,
                tf!(
                    "Прошло ходов — {} · новые покупки неизвестны",
                    "Turns since — {} · new purchases unknown",
                    s.turn.saturating_sub(o.turn)
                ),
            );
            if let Some(pct) = crate::strength::rival_growth(log.encounters(o.player), s.turn) {
                hud::small(
                    ui,
                    tf!(
                        "По двум встречам · возможный рост статов на {pct}%",
                        "Last two meetings · possible stat growth {pct}%"
                    ),
                );
            }
            if !self.hidden()
                && let Some(c) = &self.plan.focus.counter
            {
                hud::small(ui, format!("{} · {}", c.threat, c.answer));
            }
        }
        let mut latest: Vec<_> = log.opponents().collect();
        latest.sort_by_key(|o| std::cmp::Reverse(o.turn));
        if latest.is_empty() {
            companion::surface().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.heading(tr!("История пока пуста", "No encounters yet"));
                hud::small(
                    ui,
                    tr!(
                        "После первой атаки здесь появится состав стола соперника.",
                        "The opponent’s board will appear here after the first attack."
                    ),
                );
            });
            return;
        }
        hud::small(
            ui,
            tr!("Состав на момент первой атаки", "Board at first attack"),
        );
        for o in latest {
            let history = log.encounters(o.player);
            ui.push_id(("encounters", self.log.game.id, o.player), |ui| {
                companion::surface().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(tf!("Игрок №{}", "Player #{}", o.player))
                                .font(hud::semibold(17.))
                                .color(TEXT),
                        );
                        if current == Some(o.player) {
                            ui.colored_label(GREEN, tr!("В бою", "In combat"));
                        }
                        hud::small(
                            ui,
                            tf!("Ход {}   ·   Встречи  {}", "Turn {}   ·   Encounters  {}", o.turn, history.len()),
                        );
                    });
                    ui.add_space(3.);
                    self.enemy_strip(ui, o);
                    if let [.., prev, last] = history
                        && prev.turn < last.turn
                    {
                        if prev
                            .cards
                            .iter()
                            .chain(&last.cards)
                            .any(|c| c.card_id.is_none())
                        {
                            hud::small(ui, tr!("Сравнение недоступно · неполные данные", "Cannot compare · incomplete data"));
                        }
                        for (label, new, old) in
                            [(tr!("Появились", "Added"), last, prev), (tr!("Больше не видны", "No longer visible"), prev, last)]
                        {
                            let list = new
                                .added_since(old)
                                .into_iter()
                                .map(|c| self.name(c))
                                .collect::<Vec<_>>();
                            if !list.is_empty() {
                                hud::small(
                                    ui,
                                    tf!("{label} с хода {} · {}", "{label} since turn {} · {}", prev.turn, list.join(", ")),
                                );
                            }
                        }
                    }
                    if let Some(titus) = o.cards.iter().find(|c| {
                        c.card_id.as_deref() == Some("BG25_354")
                            && self.art.face(c.card_id.as_deref()).is_some_and(|f| {
                                f.text == "Your Deathrattles trigger an extra time."
                            })
                    }) && let Some(c) = o
                        .cards
                        .iter()
                        .find(|c| c.entity_id != titus.entity_id && c.combat.deathrattle)
                    {
                        ui.horizontal_wrapped(|ui| {
                            self.card_icon(ui, c);
                            ui.label("→");
                            self.card_icon(ui, titus);
                            hud::small(
                                ui,
                                tf!("Если {} жив при гибели {}, хрип сработает ещё раз. ", "If {} survives until {} dies, its Deathrattle triggers again. ",
                                    self.name(titus),
                                    self.name(c)
                                ),
                            );
                        });
                    }
                    if history.len() > 1 {
                        ui.collapsing(
                            tf!("Прошлые встречи ({})", "Past encounters ({})", history.len() - 1),
                            |ui| {
                                for prev in history.iter().rev().skip(1) {
                                    ui.push_id(prev.turn, |ui| {
                                        ui.separator();
                                        hud::small(ui, tf!("Ход {}", "Turn {}", prev.turn));
                                        self.enemy_strip(ui, prev);
                                    });
                                }
                            },
                        );
                    }
                });
            });
        }
    }
    fn enemy_strip(&self, ui: &mut egui::Ui, o: &crate::recruit::OpponentBoard) {
        if o.cards.is_empty() {
            hud::small(ui, tr!("Нет видимых существ", "No visible minions"));
            return;
        }
        companion::strip(ui, &self.art, &o.cards, |c| self.name(c), None);
    }
    fn refresh_plan(&mut self) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut key = DefaultHasher::new();
        (
            self.log.game.id,
            self.log.offset,
            self.log.game.recruit.animating(),
            self.usable(),
            self.settings.show_purchase,
            crate::i18n::english(),
            self.log.game.recruit.lobby_races(),
            self.pinned_build.title(),
            &self.pinned,
            self.builds.snapshot().map(|b| b.fetched_at),
            self.art.catalogue.as_ref().map(std::sync::Arc::as_ptr),
        )
            .hash(&mut key);
        let key = key.finish();
        // Log reads and user edits invalidate immediately. Background hero
        // statistics may arrive without either event.
        if self
            .planned
            .is_some_and(|(old, when)| old == key && when.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        self.plan = self.planner_state();
        self.turn = match self.log.game.hud_view() {
            Some(RecruitView::Tavern(s))
                if self.usable() && self.log.game.recruit.spatial_shop_ready() =>
            {
                TurnPlan::build(s, self.advice(self.hero_context().as_ref()))
            }
            _ => TurnPlan::default(),
        };
        self.planned = Some((key, Instant::now()));
    }

    fn planner_state(&self) -> crate::planner::Plan {
        if !self.usable() {
            return Default::default();
        }
        let recruit = &self.log.game.recruit;
        let (s, offers) = if let Some((cards, Some(s))) = recruit.hud_choices() {
            (s, Some(cards))
        } else {
            match self.log.game.hud_view() {
                Some(RecruitView::Tavern(s)) if recruit.spatial_shop_ready() => (s, None),
                Some(RecruitView::Timewarp(shop)) => {
                    let Some(context) = &shop.context else {
                        return Default::default();
                    };
                    (context, Some(shop.offers.as_slice()))
                }
                _ => return Default::default(),
            }
        };
        let hero = self
            .hero_context()
            .filter(|_| self.stats.live_patch() == self.builds.snapshot().map(|b| &b.patch));
        let rows = self
            .builds
            .snapshot()
            .map(|data| {
                ranked_builds(
                    &data.rows,
                    Some(self.log.game.recruit.lobby_races()),
                    hero.as_ref(),
                )
            })
            .unwrap_or_default();
        let catalogue = self.stats.catalogue(self.log.game.pick.build);
        let allowed = |id: &str| {
            catalogue.as_ref().is_none_or(|a| {
                a.faces
                    .get(id)
                    .is_some_and(|face| face.tribe == "Tavern Spell")
                    || a.pool
                        .iter()
                        .find(|item| item.id == id)
                        .is_some_and(|item| {
                            crate::tavern::available(item, Some(recruit.lobby_races()))
                        })
            })
        };
        let mut plan = crate::planner::evaluate_for_hero(
            s,
            &rows,
            self.pinned_build.title(),
            hero.as_ref().and_then(HeroContext::power_tribe),
            offers,
            allowed,
            |c| {
                c.card_id
                    .as_deref()
                    .and_then(|id| self.stats.card_name(self.log.game.pick.build, id))
                    .unwrap_or_else(|| self.log.game.recruit.card_name(c))
            },
        );
        for c in &s.board {
            plan.focus.consider_sale(
                c,
                c.card_id
                    .as_ref()
                    .is_some_and(|id| self.pinned.contains(id)),
                self.art.face(c.card_id.as_deref()).map(|f| f.text.as_str()),
            );
        }
        if offers.is_none() {
            plan.strategize(s, &rows, recruit, |c| {
                c.card_id
                    .as_deref()
                    .and_then(|id| self.stats.card_name(self.log.game.pick.build, id))
                    .unwrap_or_else(|| recruit.card_name(c))
            });
            let enemy = recruit
                .next_board()
                .filter(|o| (1..=3).contains(&s.turn.saturating_sub(o.turn)));
            plan.focus.counter = crate::planner::counter::suggest(s, enemy, allowed);
            plan.position = crate::planner::arrange(&s.board, &plan.focus, enemy, |c| {
                self.art
                    .face(c.card_id.as_deref())
                    .map_or("", |f| f.text.as_str())
            });
        } else {
            plan.position = None;
        }
        plan
    }
    fn direction(&self, ui: &mut egui::Ui) {
        if let Some(p) = &self.plan.direction {
            hud::line(ui, tf!("Вектор · {}", "Direction · {}", p.title), GOLD);
            hud::small(ui, &p.reason);
        }
    }
    fn draw_battle(&self, ui: &mut egui::Ui) {
        let result = if matches!(self.log.game.hud_view(), Some(RecruitView::Combat(_))) {
            &self.live_battle.result
        } else {
            &self.battle.result
        };
        let Some(b) = result else { return };
        let [known, all] = b.rattles;
        let show_rattles = self.settings.detailed_combat && all > 0;
        let show_details = self.settings.show_odds && !b.details.is_empty();
        if !show_rattles && !show_details && b.order.is_none() {
            return;
        }
        ui.separator();
        hud::line(ui, &b.title, BLUE);
        if show_details {
            hud::small(ui, b.details.trim());
        }
        if show_rattles {
            hud::small(
                ui,
                tf!(
                    "Хрипы · в бою {known} · ресурсы {} · неизвестны {}",
                    "Deathrattles · combat {known} · resources {} · unknown {}",
                    b.deferred,
                    all - known - b.deferred
                ),
            );
        }
        if b.partial {
            ui.colored_label(
                GOLD,
                egui::RichText::new(tr!(
                    "Часть эффектов оценена приближённо",
                    "Some effects are approximate"
                ))
                .small(),
            );
        }
        if let Some(order) = &b.order {
            if self.plan.position.is_some() && order.contains('→') {
                hud::small(
                    ui,
                    tr!(
                        "Вариант только против прошлого стола",
                        "Only against the previous board"
                    ),
                );
            }
            hud::outlook(ui, tr!("Расстановка", "Positioning"), order, false);
        }
    }

    fn plan_details(&self, ui: &mut egui::Ui, s: &RecruitSnapshot) {
        if self.plan.pinned.is_none()
            && self.plan.pivot.is_none()
            && self.plan.direction.is_none()
            && let Some(title) = &self.plan.focus.title
        {
            hud::line(
                ui,
                tf!(
                    "По столу  ·  {}",
                    "Based on board  ·  {}",
                    crate::i18n::build(title)
                ),
                GOLD,
            );
        }
        if let Some(p) = &self.plan.pinned {
            ui.separator();
            hud::build_progress(ui, p);
            crate::companion::progress(ui, &self.art, p);
        }
        if let Some((_, _, _, start)) = &self.search_start {
            hud::small(ui, self.log.game.recruit.spending.since(*start));
        }
        let hero = self.hero_context();
        let hint = self.turn.first(s, self.advice(hero.as_ref()));
        let selected = match hint {
            PurchaseHint::Buy { card, .. } | PurchaseHint::BuySpell { card, .. } => {
                Some(card.entity_id)
            }
            _ => None,
        };
        {
            if let Some(c) = s
                .shop
                .iter()
                .filter(|c| {
                    c.health_cost.is_none()
                        && c.buy_cost
                            .zip(s.gold)
                            .is_some_and(|(p, g)| (0..=g).contains(&p))
                })
                .find(|c| {
                    (self.search_start.is_none() && Some(c.entity_id) == selected)
                        || c.card_id
                            .as_ref()
                            .is_some_and(|id| self.pinned.contains(id))
                        || self.plan.pinned.as_ref().is_some_and(|p| {
                            p.pieces
                                .iter()
                                .any(|k| k.state == crate::planner::State::Shop(c.slot))
                        })
                })
                && c.health_cost.is_none()
                && let Some(price) = c.buy_cost.or(c.short_cost)
                && let Some(line) =
                    crate::history::episode::reserve(s.gold, Some(price), s.roll_cost)
            {
                hud::small(
                    ui,
                    tf!(
                        "Резерв {price} зол. на {}. {line}. Обновление сменит магазин.",
                        "Reserve {price} gold for {}. {line}. Refreshing changes the shop.",
                        self.name(c)
                    ),
                );
            }
        }
        if let Some(tip) = &self.plan.position {
            ui.separator();
            if let Some(card) = s.board.iter().find(|c| c.slot == tip.from) {
                ui.horizontal(|ui| {
                    self.card_icon(ui, card);
                    hud::line(ui, self.name(card), GOLD);
                });
            }
            ui.colored_label(BLUE, tip.instruction());
            hud::small(ui, &tip.reason);
        }
        if let Some(c) = &self.plan.comparison {
            ui.separator();
            hud::line(ui, &c.title, GOLD);
            hud::small(ui, &c.reason);
            for (label, piece) in &self.plan.transition {
                ui.horizontal_wrapped(|ui| {
                    let id = piece.id.as_deref();
                    crate::meta_ui::small_portrait(ui, &self.art, id, &piece.name, 28.);
                    ui.label(
                        self.art
                            .display(id)
                            .map_or(piece.name.as_str(), |f| f.name.as_str()),
                    );
                    hud::small(ui, *label);
                    if let crate::planner::State::Shop(n) = piece.state {
                        hud::small(ui, format!("№{n}"));
                    }
                });
            }
        } else if self.plan.pivot.is_none()
            && self.plan.direction.is_none()
            && self.plan.focus.title.is_none()
            && self.plan.pinned.is_none()
            && self.builds.snapshot().is_some()
        {
            hud::small(ui, tr!("Пока рано выбирать сборку", "Too soon to commit"));
        } else if self.plan.pinned.is_some()
            && let Some(p) = &self.plan.pivot
        {
            ui.separator();
            hud::line(
                ui,
                tf!("Переход · {}", "Pivot · {}", crate::i18n::build(&p.title)),
                GREEN,
            );
            hud::small(ui, &p.reason);
        }
    }
    fn advice<'a>(&'a self, hero: Option<&'a HeroContext<'a>>) -> Advice<'a> {
        Advice {
            focus: &self.plan.focus,
            meta: self.manacost.minions.as_ref(),
            hero,
        }
    }

    fn hidden(&self) -> bool {
        self.settings.practice && self.practice.hidden()
    }
    fn update_practice(&mut self) {
        use std::hash::{Hash, Hasher};
        let key = if self.settings.practice && self.usable() {
            let game = &self.log.game;
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            game.id.hash(&mut hash);
            let (phase, turn, cards) = if let Some((options, _)) = game.recruit.hud_choices() {
                (2, game.recruit.choice_id.unwrap_or(0), options)
            } else {
                match game.hud_view() {
                    Some(RecruitView::Tavern(s)) => (0, s.turn, s.shop.as_slice()),
                    Some(RecruitView::Timewarp(s)) => {
                        s.chronum.hash(&mut hash);
                        (1, s.visit.unwrap_or(0), s.offers.as_slice())
                    }
                    _ => {
                        self.practice.sync(None);
                        return;
                    }
                }
            };
            (phase, turn).hash(&mut hash);
            for c in cards {
                (
                    c.entity_id,
                    c.slot,
                    &c.card_id,
                    c.buy_cost,
                    c.health_cost,
                    c.short_cost,
                    c.attack,
                    c.health,
                )
                    .hash(&mut hash);
            }
            Some(hash.finish())
        } else {
            None
        };
        self.practice.sync(key);
    }
    fn minimal(&self) -> bool {
        self.settings.help == crate::settings::Help::Minimal
    }
    fn draw_action(&self, ui: &mut egui::Ui, s: &RecruitSnapshot, compact: bool) {
        let hero = self.hero_context();
        let advice = self.advice(hero.as_ref());
        let hint = self.turn.first(s, advice);
        if compact {
            self.draw_brief(ui, s, advice, &hint);
            return;
        }
        if self.settings.show_purchase {
            let steps = self.turn.rest(s, advice, &hint, false);
            let mut action = self.action(&hint);
            if !steps.is_empty() {
                if let Some(line) = self.turn.budget(s, &hint, &steps) {
                    hud::line(ui, line, GOLD);
                }
                if !action.label.is_empty() {
                    action.label = format!("1 · {}", action.label);
                }
            }
            action.show(ui, &self.art);
            if let PurchaseHint::Buy { card, .. } = &hint
                && let Some(id) = card.card_id.as_deref()
            {
                let reason = self
                    .art
                    .face(Some(id))
                    .and_then(|f| crate::knowledge::rule(id, f));
                let partner = s.board.iter().find(|b| {
                    b.card_id.as_deref() == Some(id)
                        && card.triple_id.is_some()
                        && b.triple_id == card.triple_id
                });
                let brann = s.board.iter().find(|b| {
                    b.card_id.as_deref() == Some("BG_LOE_077")
                        && self
                            .art
                            .face(b.card_id.as_deref())
                            .is_some_and(|f| f.text == "Your Battlecries trigger twice.")
                        && self
                            .art
                            .face(Some(id))
                            .is_some_and(|f| f.text.starts_with("Battlecry:"))
                });
                if let Some(b) = brann.or(partner) {
                    ui.horizontal_wrapped(|ui| {
                        for c in [b, *card] {
                            let (r, _) =
                                ui.allocate_exact_size(egui::vec2(30., 30.), egui::Sense::hover());
                            crate::meta_ui::portrait(
                                ui,
                                &self.art,
                                c.card_id.as_deref(),
                                self.name(c),
                                r,
                            );
                        }
                        hud::small(
                            ui,
                            if brann.is_some() {
                                tf!(
                                    "{} удвоит боевой клич при розыгрыше",
                                    "{} doubles the Battlecry when played",
                                    self.name(b)
                                )
                            } else {
                                tf!(
                                    "На столе уже есть копия · {}",
                                    "Copy already on board · {}",
                                    self.name(b)
                                )
                            },
                        );
                    });
                } else if let Some(r) = reason {
                    hud::small(ui, format!("{} · {}", r.goal.label(), (r.reason)()));
                } else if self.pinned.contains(id) {
                    hud::small(
                        ui,
                        tr!(
                            "Карта совпадает с вашей отметкой.",
                            "Matches your marked card."
                        ),
                    );
                }
            }
            if !steps.is_empty() {
                for (i, next) in steps.iter().enumerate() {
                    let mut action = self.action(next);
                    match next {
                        PurchaseHint::Buy {
                            needs_slot: true, ..
                        } => action.label = tr!("Купить в запас", "Buy to hold").into(),
                        PurchaseHint::Buy { .. } | PurchaseHint::BuySpell { .. } => {
                            action.label = tr!("Купить", "Buy").into()
                        }
                        PurchaseHint::SellFor { sell, target, .. } => {
                            action.title = format!("{} → {}", self.name(sell), self.name(target));
                        }
                        PurchaseHint::Play(_) => {
                            action.label = tr!("Разыграй из руки", "Play from hand").into()
                        }
                        PurchaseHint::KeepInHand { .. } => {
                            action.label = tr!("Оставь в руке", "Keep in hand").into()
                        }
                        PurchaseHint::Coins { minion, .. } => {
                            action.title = tf!("Купить {}", "Buy {}", self.name(minion))
                        }
                        PurchaseHint::Excavate { minion, spell, .. } => {
                            action.label = spell.map_or_else(
                                || {
                                    tr!("Разыграй «Торопливые раскопки»", "Play Hasty Excavation")
                                        .into()
                                },
                                |(_, hp)| {
                                    tf!(
                                        "Торопливые раскопки за {hp} ОЗ",
                                        "Hasty Excavation for {hp} HP"
                                    )
                                },
                            );
                            action.title = tf!("Купить {}", "Buy {}", self.name(minion));
                        }
                        _ => {}
                    }
                    let left = crate::purchase::balance(next, &[]);
                    let balance = left.map_or(String::new(), |n| tf!(" → {n} зол.", " → {n} gold"));
                    ui.label(
                        egui::RichText::new(format!("{} · {}{balance}", i + 2, action.summary()))
                            .color(GOLD),
                    );
                }
            }
            if let Some(note) = self.turn.boundary(steps.last().unwrap_or(&hint)) {
                hud::small(ui, note);
            }
            ui.add_space(3.);
            self.action_options(ui, s, advice);
            if let Some(alt) = self.turn.alternative(s, advice, &hint) {
                let rest = self.turn.rest(s, advice, &alt, true);
                let alternative_action = self.action(&alt);
                ui.add_space(2.);
                hud::small(ui, tr!("Альтернатива", "Alternative"));
                ui.label(
                    egui::RichText::new(alternative_action.summary())
                        .font(hud::semibold(
                            egui::TextStyle::Body.resolve(ui.style()).size,
                        ))
                        .color(BLUE),
                );
                if !rest.is_empty() {
                    let names = rest
                        .iter()
                        .map(|step| {
                            let a = self.action(step);
                            match step {
                                PurchaseHint::KeepInHand { .. } => {
                                    tf!("оставь в руке {}", "keep {} in hand", a.title)
                                }
                                PurchaseHint::Income { .. } | PurchaseHint::SellForPower { .. } => {
                                    a.summary()
                                }
                                PurchaseHint::Play(_) => tf!("разыграй {}", "play {}", a.title),
                                PurchaseHint::Buy {
                                    needs_slot: true, ..
                                } => tf!("в запас {}", "hold {}", a.title),
                                PurchaseHint::SellFor { sell, target, .. } => tf!(
                                    "продай {} → купи {}",
                                    "sell {} → buy {}",
                                    self.name(sell),
                                    self.name(target)
                                ),
                                PurchaseHint::Coins { minion, .. } => {
                                    tf!("{} → купи {}", "{} → buy {}", a.label, self.name(minion))
                                }
                                PurchaseHint::Excavate { minion, .. } => {
                                    tf!(
                                        "Торопливые раскопки → купи {}",
                                        "Hasty Excavation → buy {}",
                                        self.name(minion)
                                    )
                                }
                                _ => a.title,
                            }
                        })
                        .collect::<Vec<_>>();
                    hud::small(ui, tf!("Затем · {}", "Then · {}", names.join(" → ")));
                }
                let a = crate::purchase::balance(&hint, &steps);
                let b = crate::purchase::balance(&alt, &rest);
                if let Some((a, b)) = a.zip(b) {
                    hud::small(
                        ui,
                        tf!(
                            "Остаток · основной план {a} зол. · другой {b} зол.",
                            "Gold left · main plan {a} · alternative {b}"
                        ),
                    );
                }
                if let Some(text) = self.turn.explain(s, &hint, &steps, &alt) {
                    hud::small(ui, text);
                }
                if let Some(end) = self.turn.boundary(rest.last().unwrap_or(&alt)) {
                    hud::small(ui, end);
                }
                if let Some(why) = alternative_action.reasons.first() {
                    hud::small(ui, why);
                }
            }
            if let PurchaseHint::Buy {
                meta_signal: Some(signal),
                ..
            } = &hint
            {
                hud::small(ui, signal.label());
            }
        }
        if self.settings.strategy
            && let Some(o) = &self.plan.focus.outlook
        {
            hud::outlook(ui, &o.headline, &o.evidence, o.tempo);
        }
        self.direction(ui);
        if let Some(counter) = &self.plan.focus.counter {
            let slot = counter.slot.map_or(String::new(), |n| format!(" · №{n}"));
            hud::line(
                ui,
                tf!(
                    "Против следующего · ход {}{slot}",
                    "Against next opponent · turn {}{slot}",
                    counter.turn
                ),
                BLUE,
            );
            hud::small(ui, format!("{} · {}", counter.threat, counter.answer));
        }
        if let Some(h) = &hero
            && let Some(detail) = h.detail
            && h.power_id.is_none_or(|p| h.original_power(p))
        {
            let sample = |n: u32| {
                if n < crate::tavern_compass::SAMPLE {
                    tf!("мало игр · n={n}", "small sample · n={n}")
                } else {
                    format!("n={n}")
                }
            };
            if let Some(c) = detail.observed_curve(s.turn) {
                hud::small(
                    ui,
                    tf!(
                        "Ход {} · таверна {} в {:.0}% игр · {}",
                        "Turn {} · Tier {} in {:.0}% of games · {}",
                        s.turn,
                        c.recommended_tavern_tier,
                        c.pct_at_tier,
                        sample(c.num_games)
                    ),
                );
            }
            if h.power_id.is_some()
                && let Some(p) = s.tier.and_then(|tier| detail.observed_power(s.turn, tier))
            {
                hud::small(
                    ui,
                    tf!(
                        "Сила героя на этом ходу и уровне · {:.0}% · {}",
                        "Hero Power on this turn and tier · {:.0}% · {}",
                        p.invoked_rate,
                        sample(p.total_data_points)
                    ),
                );
            }
        }
        {
            if let Some(line) =
                crate::strength::summary(&s.board, s.turn, self.log.game.recruit.next_board())
            {
                hud::small(ui, line);
            }
            if let Some(line) = crate::strength::forecast(&s.board) {
                hud::small(ui, line);
            }
            if let Some(line) = self
                .plan
                .focus
                .competition(s.turn, self.log.game.recruit.opponents())
            {
                hud::small(ui, line);
            }
            self.draw_battle(ui);
            self.plan_details(ui, s);
            ui.separator();
            if !self.settings.show_purchase {
                self.action_options(ui, s, advice);
            }
            if self.settings.show_purchase && !s.board.is_empty() {
                self.sale_review(ui, s, &hint, false);
                ui.separator();
            }
            if !s.shop.is_empty() && s.shop.len() <= 8 {
                ui.strong(tr!("Магазин", "Shop"));
                let build = self.highlighted_build();
                companion::strip(
                    ui,
                    &self.art,
                    &s.shop,
                    |c| self.name(c),
                    Some(&|c| self.core_card(build, c)),
                );
            } else {
                for card in &s.shop {
                    let cost = card
                        .price_label()
                        .map(|n| format!("  ·  {n}"))
                        .unwrap_or_default();
                    let color = if card.buy_cost.is_some() || card.health_cost.is_some() {
                        TEXT
                    } else {
                        MUTED
                    };
                    hud::line(
                        ui,
                        format!("{}{}   {}", card.slot, cost, self.name(card)),
                        color,
                    );
                }
            }
        }
        if let Some(meta) = advice.meta {
            ui.small(meta.source_label());
        } else {
            ui.small(tr!("Нет статистики существ", "No minion data"));
        }
        self.cards(ui, tr!("Стол", "Board"), &s.board);
    }
    fn sale_review(
        &self,
        ui: &mut egui::Ui,
        s: &RecruitSnapshot,
        hint: &PurchaseHint<'_>,
        brief: bool,
    ) {
        if !brief {
            hud::small(
                ui,
                tr!("Цена · доля силы стола", "Sale price · board share"),
            );
        }
        if let PurchaseHint::SellForPower {
            sell,
            second: Some(other),
            ..
        } = hint
        {
            hud::line(
                ui,
                tf!(
                    "Сначала №{}, затем №{}",
                    "First #{}, then #{}",
                    sell.slot,
                    other.slot
                ),
                GREEN,
            );
        }
        if brief {
            hud::sale_header(ui);
        }
        let mut detail = None;
        for c in &s.board {
            let row = crate::purchase::sale::review(s, c, &self.plan.focus, hint);
            let rect = hud::sale_row(ui, c, self.name(c), &row, brief);
            if brief {
                if self.build_ui.over(rect) {
                    let name = self.name(c);
                    detail = Some(format!("{name} · {}", row.reason));
                }
                continue;
            }
            if let PurchaseHint::SellFor {
                sell,
                target,
                triple: false,
                ..
            }
            | PurchaseHint::MakeRoom { sell, play: target } = hint
                && sell.entity_id == c.entity_id
                && let Some(line) = crate::purchase::impact::change(sell, target)
            {
                hud::small(
                    ui,
                    format!("{} → {} · {line}", self.name(c), self.name(target)),
                );
            }
        }
        if let Some(detail) = detail {
            hud::small(ui, detail);
        }
    }

    fn action_options(&self, ui: &mut egui::Ui, s: &RecruitSnapshot, advice: Advice<'_>) {
        use PurchaseHint::*;
        let options = if self.settings.show_purchase {
            self.turn.options(s, advice)
        } else {
            Vec::new()
        };
        if options.is_empty() {
            ui.strong(tr!("Доступные действия", "Available actions"));
        } else {
            ui.strong(tr!(
                "Первый шаг · по приоритету",
                "First step · by priority"
            ));
            hud::small(
                ui,
                tr!(
                    "Цена или доход → остаток золота",
                    "Cost or income → gold left"
                ),
            );
        }
        for (i, h) in options.iter().enumerate() {
            let (label, cost) = match h {
                Income {
                    card, source, gain, ..
                } => {
                    let verb = match source {
                        crate::purchase::IncomeSource::Sale => tr!("Продай", "Sell"),
                        crate::purchase::IncomeSource::Health(_) => {
                            tr!("Купи за ОЗ", "Buy with HP")
                        }
                        crate::purchase::IncomeSource::Hand => tr!("Сыграй", "Play"),
                    };
                    (format!("{verb} №{}", card.slot), gain)
                }
                BuySpell { card, cost, .. } => (tf!("Спелл №{}", "Spell #{}", card.slot), cost),
                Buy { card, cost, .. } => (tf!("Купить №{}", "Buy #{}", card.slot), cost),
                SellFor { target, cost, .. } => (
                    tf!("Продать и купить №{}", "Sell and buy #{}", target.slot),
                    cost,
                ),
                SellForPower { cost, .. } => (
                    tr!("Продать → сила героя", "Sell → Hero Power").into(),
                    cost,
                ),
                Upgrade { tier, cost, .. } => (tf!("Таверна {tier}", "Tavern {tier}"), cost),
                Roll { cost, .. } => (tr!("Ролл", "Refresh").into(), cost),
                HeroPower { cost, .. } => (tr!("Сила героя", "Hero Power").into(), cost),
                _ => continue,
            };
            if let Some(left) = crate::purchase::balance(h, &[]) {
                let color = if i == 0 { GREEN } else { TEXT };
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(format!("{}  {label}", i + 1)).color(color));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let sign = if matches!(h, Income { .. }) { "+" } else { "" };
                        ui.label(
                            egui::RichText::new(format!("{sign}{cost} → {left}")).color(color),
                        );
                    });
                });
            }
        }
        let mut extra = Vec::new();
        if let Some(up) = s.upgrade
            && !options.iter().any(|h| matches!(h, Upgrade { .. }))
        {
            let why = if options.is_empty() {
                ""
            } else {
                tr!(" · отложить", " · delay")
            };
            extra.push(tf!(
                "Ур. {} за {}{why}",
                "Tier {} for {}{why}",
                up.tier,
                up.cost
            ));
        }
        if let Some(cost) = s.roll_cost
            && !options.iter().any(|h| matches!(h, Roll { .. }))
        {
            let why = if options.is_empty() {
                ""
            } else {
                tr!(" · пропустить", " · skip")
            };
            extra.push(tf!("Ролл за {cost}{why}", "Refresh for {cost}{why}"));
        }
        if let Some(p) = &s.hero_power
            && !options.iter().any(|h| matches!(h, HeroPower { .. }))
        {
            if let Some(cost) = crate::purchase::power_cost(s, advice.hero) {
                let why = if self.settings.show_purchase && !advice.rates_power(s) {
                    tr!(" · нет оценки эффекта", " · effect not evaluated")
                } else {
                    ""
                };
                extra.push(tf!(
                    "{} за {cost}{why}",
                    "{} for {cost}{why}",
                    crate::i18n::card(&p.card_id, &p.name)
                ));
            } else if p.cost.is_none() {
                extra.push(tf!(
                    "{} · цена неизвестна",
                    "{} · unknown cost",
                    crate::i18n::card(&p.card_id, &p.name)
                ));
            }
        }
        if !extra.is_empty() {
            hud::small(ui, extra.join("  ·  "));
        }
    }

    fn action(&self, hint: &PurchaseHint<'_>) -> hud::Action {
        use PurchaseHint::*;
        let sale_reason = |c: &RecruitCard| {
            if self.plan.focus.spent(c) {
                tr!(
                    "Разовый боевой клич · вне основы",
                    "One-time Battlecry · outside core"
                )
            } else if c.card_id.as_deref() == Some("BGS_115") {
                tr!("Вернёт каплю 3/3 в руку", "Returns a 3/3 Droplet to hand")
            } else if crate::purchase::sale::proceeds(c) > 1 {
                tr!("Повышенная цена продажи", "Higher sale price")
            } else if self.plan.focus.role(c) == crate::planner::Role::Tribe {
                tr!(
                    "Замена сохраняет расу сборки",
                    "Replacement keeps your build’s type"
                )
            } else {
                tr!(
                    "Слабая карта вне основы · без пары",
                    "Weak non-core card · no pair"
                )
            }
        };
        use crate::purchase::IncomeSource;
        let (title, budget, why, color) = match hint {
            Income {
                card, gain, left, ..
            } => (
                self.name(card).to_owned(),
                None,
                tf!(
                    "+{gain} зол. · станет {left} зол.",
                    "+{gain} gold · {left} total"
                ),
                GOLD,
            ),
            Buy {
                card,
                cost,
                gold_left,
                needs_slot,
                reason,
                ..
            } => {
                let why = reason
                    .replace(
                        "Completes a triple with your two copies",
                        tr!("Собирает триплет", "Completes a triple"),
                    )
                    .replace(
                        "Makes a pair with your copy",
                        tr!("Создаёт пару", "Makes a pair"),
                    );
                let why = if *needs_slot {
                    tf!(
                        "В запас · без продажи со стола | {why}",
                        "Hold · no board sale | {why}"
                    )
                } else {
                    why
                };
                (
                    self.name(card).to_owned(),
                    Some((*cost, *gold_left)),
                    why,
                    GREEN,
                )
            }
            Excavate { minion, cost, .. } => (
                tf!(
                    "Затем купи №{} · {}",
                    "Then buy #{} · {}",
                    minion.slot,
                    self.name(minion)
                ),
                None,
                tf!(
                    "+1 зол. от спелла · покупка за {cost} зол.",
                    "+1 gold from spell · buy for {cost} gold"
                ),
                GREEN,
            ),
            BuySpell {
                card,
                cost,
                gold_left,
                reason,
            } => (
                self.name(card).to_owned(),
                Some((*cost, *gold_left)),
                reason.clone(),
                GREEN,
            ),
            Upgrade {
                tier,
                cost,
                gold_left,
                reason,
            } => (
                tf!("Таверна до уровня {tier}", "Upgrade Tavern to Tier {tier}"),
                Some((*cost, *gold_left)),
                (*reason).into(),
                GREEN,
            ),
            Roll {
                cost,
                gold_left,
                reason,
            } => (
                tr!("Обновить магазин", "Refresh shop").into(),
                Some((*cost, *gold_left)),
                (*reason).into(),
                GREEN,
            ),
            HeroPower {
                name,
                cost,
                gold_left,
                reason,
            } => (
                crate::i18n::name(name),
                Some((*cost, *gold_left)),
                reason.clone(),
                GREEN,
            ),
            SellForPower {
                sell,
                second,
                name,
                cost,
                left,
            } => {
                let title = if let Some(other) = second {
                    format!("{} → {}", self.name(sell), self.name(other))
                } else {
                    self.name(sell).to_owned()
                };
                let name = crate::i18n::name(name);
                let mut why = tf!(
                    "Будет {} зол. · {name} за {cost}",
                    "{} gold available · {name} for {cost}",
                    cost + left
                );
                if *left > 0 {
                    why.push_str(&tf!(" · остаток {left}", " · {left} left"));
                }
                if std::iter::once(*sell)
                    .chain(*second)
                    .any(|c| c.card_id.as_deref() == Some("BGS_115"))
                {
                    why.push_str(tr!(
                        " | После силы героя выставь каплю 3/3",
                        " | Play the 3/3 Droplet after your Hero Power"
                    ));
                } else if second.is_none() {
                    why.push_str(" | ");
                    why.push_str(sale_reason(sell));
                }
                (title, None, why, GOLD)
            }
            MakeRoom { sell, play } => (
                tf!(
                    "Продай №{} · {} → выставь {}",
                    "Sell #{} · {} → play {}",
                    sell.slot,
                    self.name(sell),
                    self.name(play)
                ),
                None,
                format!(
                    "{} | {}",
                    crate::purchase::impact::change(sell, play).unwrap_or_default(),
                    sale_reason(sell)
                ),
                GOLD,
            ),
            SellFor {
                triple,
                sell,
                target,
                cost,
                left,
            } => (
                tf!(
                    "Продай №{} · {} → купи №{} · {}",
                    "Sell #{} · {} → buy #{} · {}",
                    sell.slot,
                    self.name(sell),
                    target.slot,
                    self.name(target)
                ),
                None,
                tf!(
                    "{} | Продажа +{} зол. · покупка за {cost} · остаток {left}",
                    "{} | Sale +{} gold · buy for {cost} · {left} left",
                    if *triple {
                        tr!("Собирает триплет", "Completes a triple").to_owned()
                    } else {
                        crate::purchase::impact::change(sell, target)
                            .unwrap_or_else(|| sale_reason(sell).to_owned())
                    },
                    crate::purchase::sale::proceeds(sell)
                ),
                GOLD,
            ),
            Freeze(card) => (
                tf!("Сохрани {}", "Save {}", self.name(card)),
                None,
                tr!(
                    "Для сборки или триплета на следующем ходу",
                    "For your build or a triple next turn"
                )
                .into(),
                BLUE,
            ),
            KeepInHand { card, reason } => {
                (self.name(card).to_owned(), None, (*reason).into(), BLUE)
            }
            Play(card) => (
                self.name(card).to_owned(),
                None,
                tr!("Доступна в руке", "Available in hand").into(),
                GREEN,
            ),
            Coins {
                minion, cost, left, ..
            } => (
                tf!(
                    "Купи №{} · {}",
                    "Buy #{} · {}",
                    minion.slot,
                    self.name(minion)
                ),
                Some((*cost, *left)),
                tr!(
                    "Хватит после розыгрыша из руки",
                    "Enough after playing from hand"
                )
                .into(),
                GREEN,
            ),
            Stop => (
                tr!("Заверши покупки", "Finish shopping").into(),
                None,
                tr!("Выгодных действий больше нет", "No more worthwhile actions").into(),
                MUTED,
            ),
            HandFull => (
                tr!("Рука заполнена", "Hand full").into(),
                None,
                tr!("Освободи место перед покупкой", "Make room before buying").into(),
                GOLD,
            ),
            BoardFull => (
                tr!("Стол заполнен", "Board full").into(),
                None,
                tr!(
                    "Нет безопасной замены с явным приростом силы",
                    "No safe swap for a clear power gain"
                )
                .into(),
                GOLD,
            ),
            NoAffordableMinion => (
                tr!("Нет подходящей покупки", "No suitable purchase").into(),
                None,
                String::new(),
                MUTED,
            ),
            WaitingForGold => (
                tr!("Уточняем запас золота", "Checking gold").into(),
                None,
                String::new(),
                MUTED,
            ),
        };
        let (label, card_id) = match hint {
            Income {
                card, source, gain, ..
            } => (
                match source {
                    IncomeSource::Hand if !card.spell && *gain == 1 => {
                        tr!("Сыграй и потрать 1 монету", "Play and spend 1 Coin").into()
                    }
                    IncomeSource::Hand if !card.spell => {
                        tr!("Сыграй и потрать 2 монеты", "Play and spend 2 Coins").into()
                    }
                    IncomeSource::Hand => tr!("Разыграй из руки", "Play from hand").into(),
                    IncomeSource::Health(hp) => {
                        tf!("Купи за {hp} ОЗ и сыграй", "Buy for {hp} HP and play")
                    }
                    IncomeSource::Sale if *gain > crate::purchase::sale::proceeds(card) => {
                        tf!(
                            "Продай №{} и сыграй монету",
                            "Sell #{} and play Coin",
                            card.slot
                        )
                    }
                    IncomeSource::Sale => {
                        tf!("Продай №{} со стола", "Sell #{} from board", card.slot)
                    }
                },
                card.card_id.clone(),
            ),
            Coins {
                minion,
                coins,
                bounties,
                ..
            } => {
                let mut spells = Vec::new();
                if *coins > 0 {
                    spells.push(tf!("Монетка таверны ×{coins}", "Tavern Coin ×{coins}"));
                }
                if *bounties > 0 {
                    spells.push(tf!(
                        "Богатое вознаграждение ×{bounties}",
                        "Wealthy Bounty ×{bounties}"
                    ));
                }
                (
                    tf!("Разыграй {}", "Play {}", spells.join(" + ")),
                    minion.card_id.clone(),
                )
            }
            Buy {
                card,
                needs_slot: true,
                ..
            } => (
                tf!("В запас №{}", "Hold #{}", card.slot),
                card.card_id.clone(),
            ),
            Buy { card, .. } => (
                tf!("Купить №{}", "Buy #{}", card.slot),
                card.card_id.clone(),
            ),
            Excavate { spell, minion, .. } => (
                match spell {
                    Some((card, hp)) => tf!(
                        "Купи №{} за {hp} ОЗ и разыграй",
                        "Buy #{} for {hp} HP and play",
                        card.slot
                    ),
                    None => tr!("Разыграй «Торопливые раскопки»", "Play Hasty Excavation").into(),
                },
                minion.card_id.clone(),
            ),
            BuySpell { card, .. } => (
                tf!("Заклинание №{}", "Spell #{}", card.slot),
                card.card_id.clone(),
            ),
            KeepInHand { card, .. } => (
                tf!("Оставь №{} в руке", "Keep #{} in hand", card.slot),
                card.card_id.clone(),
            ),
            Play(c) => (
                tf!("Разыграй №{} из руки", "Play #{} from hand", c.slot),
                c.card_id.clone(),
            ),
            SellForPower { sell, second, .. } => (
                if let Some(other) = second {
                    tf!(
                        "Продай №{} и №{} → сила героя",
                        "Sell #{} and #{} → Hero Power",
                        sell.slot,
                        other.slot
                    )
                } else {
                    tf!(
                        "Продай №{} → сила героя",
                        "Sell #{} → Hero Power",
                        sell.slot
                    )
                },
                sell.card_id.clone(),
            ),
            MakeRoom { play, .. } => (
                tr!("Освободи место", "Make space").into(),
                play.card_id.clone(),
            ),
            SellFor { target, .. } => (
                tr!("Продай и купи", "Sell and buy").into(),
                target.card_id.clone(),
            ),
            Freeze(c) => (tr!("Заморозка", "Freeze").into(), c.card_id.clone()),
            HeroPower { .. } => (tr!("Сила героя", "Hero Power").into(), None),
            _ => (String::new(), None),
        };
        hud::Action {
            label,
            card_id,
            title,
            budget,
            reasons: why
                .split(" | ")
                .filter(|s| !s.is_empty())
                .take(2)
                .map(str::to_owned)
                .collect(),
            color,
        }
    }
    fn draw_timewarp(&self, ui: &mut egui::Ui, shop: &TimewarpShop, compact: bool) {
        if !compact {
            self.direction(ui);
        }
        ui.heading(tf!(
            "Timewarp  ·  {} хрон.",
            "Timewarp  ·  {} Chronums",
            number(shop.chronum)
        ));
        let hero = self.hero_context();
        let meta = self.manacost.timewarp.as_ref();
        let ranked = candidates(shop, meta, hero.as_ref(), &self.plan.focus);
        let bundle = if self.settings.show_purchase {
            best_bundle(&ranked, shop.chronum)
        } else {
            vec![]
        };
        if compact && self.hud.tab == Tab::Match {
            if self.minimal() {
                return;
            }
            if let Some(c) = bundle
                .first()
                .and_then(|slot| ranked.iter().find(|c| c.card.slot == *slot))
            {
                hud::line(
                    ui,
                    format!("№{} · {}", c.card.slot, self.name(c.card)),
                    GREEN,
                );
                crate::meta_ui::small_portrait(
                    ui,
                    &self.art,
                    c.card.card_id.as_deref(),
                    self.name(c.card),
                    36.,
                );
                if self.settings.help == crate::settings::Help::Beginner
                    && let Some(why) = c.reason.first()
                {
                    hud::small(ui, *why);
                }
                if let Some((cost, n)) = c.card.buy_cost.zip(shop.chronum) {
                    hud::small(
                        ui,
                        tf!(
                            "{cost} хрон. · останется {}",
                            "{cost} Chronums · {} left",
                            n - cost
                        ),
                    );
                }
            } else {
                hud::small(
                    ui,
                    tr!("3 План · посмотреть предложения", "3 Plan · view offers"),
                );
            }
            return;
        }
        if let Some(first) = bundle.first() {
            let cost: i32 = ranked
                .iter()
                .filter(|c| bundle.contains(&c.card.slot))
                .filter_map(|c| c.card.buy_cost)
                .sum();
            let left = shop
                .chronum
                .map(|n| tf!("  ·  останется {}", "  ·  {} left", n - cost))
                .unwrap_or_default();
            ui.colored_label(
                GREEN,
                tf!(
                    "Купить {}  ·  {} хрон.{left}",
                    "Buy {}  ·  {} Chronums{left}",
                    bundle
                        .iter()
                        .map(|n| format!("№{n}"))
                        .collect::<Vec<_>>()
                        .join(" + "),
                    cost
                ),
            );
            if let Some(c) = ranked.iter().find(|c| c.card.slot == *first) {
                ui.strong(self.name(c.card));
            }
        } else if self.settings.show_purchase {
            hud::small(
                ui,
                tr!(
                    "Нет подтверждённого набора покупок",
                    "No verified purchase set"
                ),
            );
        }
        if meta.is_none() && !compact {
            ui.small(tr!(
                "Нет статистики Timewarp для подтверждённого патча",
                "No Timewarp stats for the verified patch"
            ));
        }
        for c in &ranked {
            let color = if bundle.contains(&c.card.slot) {
                GREEN
            } else {
                TEXT
            };
            let cost = c
                .card
                .buy_cost
                .map(|n| tf!("{n} хрон.", "{n} Chronums"))
                .unwrap_or_default();
            let line = format!("№{}  {cost}  {}", c.card.slot, self.name(c.card));
            if compact {
                hud::line(ui, line, color);
            } else {
                ui.horizontal(|ui| {
                    self.card_icon(ui, c.card);
                    hud::line(ui, line, color);
                });
            }
            if let Some(stats) = c.stats {
                hud::small(ui, stats.label());
            }
            if (!compact || self.hud.tab == Tab::Action) && !c.reason.is_empty() {
                hud::small(
                    ui,
                    c.reason
                        .iter()
                        .take(2)
                        .copied()
                        .collect::<Vec<_>>()
                        .join(" · "),
                );
            }
        }
    }
    fn draw_sales(&self, ui: &mut egui::Ui) {
        if self.hidden() {
            hud::small(
                ui,
                tr!(
                    "Самопроверка · нажми 3 для подсказок",
                    "Practice · press 3 for tips"
                ),
            );
            return;
        }
        if !self.usable() || !self.log.game.recruit.spatial_shop_ready() {
            hud::small(
                ui,
                tr!(
                    "Оценка продажи появится в таверне.",
                    "Sale review appears in the Tavern."
                ),
            );
            return;
        }
        let Some(RecruitView::Tavern(s)) = self.log.game.hud_view() else {
            hud::small(ui, tr!("Нет данных таверны.", "No Tavern data."));
            return;
        };
        if !self.settings.show_purchase {
            hud::small(
                ui,
                tr!(
                    "Подсказки покупок и продаж выключены.",
                    "Purchase and sale tips are off."
                ),
            );
            return;
        }
        if !s
            .board
            .iter()
            .any(|c| s.actions.sell.contains(&c.entity_id))
        {
            hud::small(
                ui,
                tr!("Сейчас нет доступных продаж.", "No sales available now."),
            );
            return;
        }
        let hero = self.hero_context();
        let hint = self.turn.first(s, self.advice(hero.as_ref()));
        self.sale_review(ui, s, &hint, true);
    }
    fn draw_turn_page(&self, ui: &mut egui::Ui) {
        if self.hidden() {
            hud::small(
                ui,
                tr!(
                    "Новый выбор · нажми 3, чтобы открыть план",
                    "New choice · press 3 to open the plan"
                ),
            );
            return;
        }
        let game = &self.log.game;
        if self.settings.contextual_hud
            && self.usable()
            && matches!(
                Phase::current(game),
                Some(Phase::Heroes | Phase::Combat | Phase::Result)
            )
        {
            self.draw_match(ui, true);
            return;
        }
        if !self.usable() || game.pick.visible() || game.hud_result().is_some() {
            hud::small(
                ui,
                tr!(
                    "План будет доступен в таверне.",
                    "Your plan will be available in the Tavern."
                ),
            );
            return;
        }
        if game.recruit.hud_choices().is_some() {
            self.draw_match(ui, true);
            return;
        }
        match game.hud_view() {
            Some(RecruitView::Tavern(s)) if game.recruit.spatial_shop_ready() => {
                self.draw_action(ui, s, true);
            }
            Some(RecruitView::Timewarp(shop)) => self.draw_timewarp(ui, shop, true),
            _ => hud::small(
                ui,
                tr!(
                    "План обновится при открытии таверны.",
                    "The plan updates when the Tavern opens."
                ),
            ),
        }
    }
    fn draw_match(&self, ui: &mut egui::Ui, compact: bool) {
        let game = &self.log.game;
        if !self.usable() {
            ui.colored_label(
                GOLD,
                if self.log.catching_up() {
                    tr!("Обновляем матч…", "Updating match…")
                } else {
                    tr!(
                        "Лог неполный, советы приостановлены",
                        "Incomplete log, advice paused"
                    )
                },
            );
            return;
        }
        if game.pick.visible() {
            self.draw_hero_stats(ui, compact);
            return;
        }
        if let Some((result, s)) = game.hud_result() {
            ui.heading(result);
            if game.recruit.complete {
                if let Some(place) = game.recruit.placement() {
                    ui.strong(tf!(
                        "{place} место · История → Тренер",
                        "Place {place} · History → Coach"
                    ));
                }
                crate::history::highlight(ui, &game.recruit.reviews, compact);
            }
            if let Some(s) = s {
                hud::small(
                    ui,
                    tf!(
                        "Последний магазин  ·  ход {}  ·  ур. {}",
                        "Last shop  ·  turn {}  ·  Tier {}",
                        s.turn,
                        number(s.tier)
                    ),
                );
                self.cards(
                    ui,
                    tr!("Последний известный стол", "Last known board"),
                    &s.board,
                );
            }
            return;
        }
        if self.hidden() {
            if !compact && let Some(RecruitView::Tavern(s)) = game.hud_view() {
                hud::metrics(
                    ui,
                    s.turn,
                    number(s.tier),
                    number(s.gold),
                    number(s.effective_health),
                );
            }
            hud::line(
                ui,
                tr!("Какой ход ты выберешь?", "What would you do?"),
                GOLD,
            );
            if compact && self.settings.contextual_hud {
                hud::phase_keys(ui, &[("3", tr!("Показать совет", "Reveal advice"))]);
            } else {
                hud::small(
                    ui,
                    tr!(
                        "3 План · открыть подсказку для этого выбора",
                        "3 Plan · show advice for this choice"
                    ),
                );
            }
            return;
        }
        if !compact {
            self.draw_hero(ui);
        }
        if let Some((offers, context)) = game.recruit.hud_choices() {
            ui.heading(tr!("Выбор карты", "Card selection"));
            if offers.is_empty() {
                hud::small(ui, tr!("Ожидаем варианты…", "Waiting for options…"));
            }
            let pick = context.and_then(|s| self.discover_pick(offers, s));
            if let Some((card, reason)) = &pick {
                ui.colored_label(
                    GREEN,
                    tf!("Бери №{} · {}", "Pick #{} · {}", card.slot, self.name(card)),
                );
                hud::small(ui, reason);
            }
            if pick
                .as_ref()
                .is_none_or(|(c, _)| self.plan.focus.role(c) >= crate::planner::Role::Support)
            {
                self.direction(ui);
            }
            for c in offers {
                ui.horizontal(|ui| {
                    self.card_icon(ui, c);
                    ui.strong(format!("№{}  {}", c.slot, self.name(c)));
                });
                if let Some(s) = context
                    && let Some(fit) =
                        offer_fit(c, s, self.hero_context().as_ref(), &self.plan.focus)
                    && let Some(m) = hud::tag(Some(fit), false, false, false)
                {
                    ui.colored_label(m.accent.color(), m.title);
                }
                if let Some(m) = self
                    .manacost
                    .minions
                    .as_ref()
                    .and_then(|m| m.signal(c, context.map_or(0, |s| s.turn)))
                {
                    hud::small(ui, m.label());
                }
            }
            return;
        }
        match game.hud_view() {
            Some(RecruitView::Tavern(s)) if game.recruit.spatial_shop_ready() => {
                if !compact {
                    hud::metrics(
                        ui,
                        s.turn,
                        number(s.tier),
                        number(s.gold),
                        number(s.effective_health),
                    );
                }

                if !compact && self.settings.counters {
                    hud::bonuses(ui, &s.actions.counters.labels());
                }
                self.draw_action(ui, s, compact);
                if let Some(c) = self
                    .hovered
                    .and_then(|id| s.shop.iter().find(|c| c.entity_id == id))
                {
                    ui.separator();
                    hud::line(ui, format!("№{}  {}", c.slot, self.name(c)), BLUE);
                    let mut facts = vec![];
                    if let Some(cost) = c.price_label() {
                        facts.push(cost);
                    }
                    if let Some(m) = self
                        .manacost
                        .minions
                        .as_ref()
                        .and_then(|m| m.signal(c, s.turn))
                    {
                        facts.push(m.label());
                    }
                    if self.core_card(self.highlighted_build(), c) {
                        facts.push(tr!("Основа сборки", "Build core").into());
                    } else if let Some(fit) =
                        offer_fit(c, s, self.hero_context().as_ref(), &self.plan.focus)
                        && let Some(m) = hud::tag(Some(fit), false, false, false)
                    {
                        facts.push(m.title);
                    }
                    if !compact
                        && let Some(preview) =
                            crate::purchase::impact::preview(s, c, &self.plan.focus)
                    {
                        hud::small(ui, preview);
                    }
                    if !facts.is_empty() {
                        hud::small(ui, facts.join(" · "));
                    }
                }
            }
            Some(RecruitView::Timewarp(s)) => self.draw_timewarp(ui, s, compact),
            Some(RecruitView::Combat(s)) => {
                ui.heading(tr!("Бой", "Combat"));
                if !compact {
                    self.draw_battle(ui);
                }
                if let Some(s) = s {
                    hud::small(
                        ui,
                        tf!(
                            "Ход {}  ·  {} на столе",
                            "Turn {}  ·  {} on board",
                            s.turn,
                            s.board.len()
                        ),
                    );
                    if !compact {
                        self.cards(ui, tr!("Ваш стол", "Your board"), &s.board);
                    }
                }
                if self.settings.show_opponents {
                    if let Some(o) = game.recruit.hud_opponent() {
                        ui.strong(tf!(
                            "Соперник №{}  ·  ход {}",
                            "Opponent #{}  ·  turn {}",
                            o.player,
                            o.turn
                        ));
                        self.cards(
                            ui,
                            tr!("Последний известный стол", "Last known board"),
                            &o.cards,
                        );
                    } else {
                        hud::small(
                            ui,
                            tr!("Пока нет данных о сопернике", "No opponent data yet"),
                        );
                    }
                }
            }
            Some(_) => {
                hud::small(
                    ui,
                    tr!("Ждём обновления таверны…", "Waiting for Tavern update…"),
                );
            }
            None => {
                ui.label(tr!("Подключение к игре", "Game connection"));
                hud::small(ui, self.waiting_message());
                if let Some(title) = self.waiting_hud_pin() {
                    self.waiting_build(ui, title);
                }
            }
        }
    }
    fn discover_pick<'a>(
        &self,
        offers: &'a [RecruitCard],
        snapshot: &RecruitSnapshot,
    ) -> Option<(&'a RecruitCard, String)> {
        crate::purchase::discover(
            offers,
            snapshot,
            &self.plan.focus,
            self.manacost.minions.as_ref(),
            self.hero_context().as_ref(),
        )
    }

    fn discover_markers(
        &self,
        game: Rect,
        offers: &[RecruitCard],
        context: Option<&RecruitSnapshot>,
    ) -> Vec<(Rect, Marker)> {
        if !self.settings.discover_labels || !(2..=4).contains(&offers.len()) {
            return vec![];
        }
        let Some(snapshot) = context else {
            return vec![];
        };
        let Some(rects) = self.settings.discover_layout.placements(game, offers) else {
            return vec![];
        };
        let Some((best, _)) = self.discover_pick(offers, snapshot) else {
            return vec![];
        };
        let hero = self.hero_context();
        offers
            .iter()
            .zip(rects)
            .filter_map(|(card, rect)| {
                let fit = offer_fit(card, snapshot, hero.as_ref(), &self.plan.focus);
                let mut marker = hud::discover_tag(fit, card.slot == best.slot, card.slot)?;
                if rect.height() < 36. {
                    marker.detail.clear();
                }
                Some((rect, marker))
            })
            .collect()
    }

    fn shop_markers(&self, game: Rect) -> Vec<(Rect, Marker)> {
        let mut regions = Vec::new();
        let hero = self.hero_context();
        let recruit = &self.log.game.recruit;
        match self.log.game.hud_view() {
            Some(RecruitView::Tavern(s)) if recruit.spatial_shop_ready() => {
                let hint = self.turn.first(s, self.advice(hero.as_ref()));
                let chosen = match &hint {
                    PurchaseHint::Buy { card, .. } | PurchaseHint::BuySpell { card, .. }
                        if self.settings.show_purchase =>
                    {
                        Some((card.entity_id, card.slot))
                    }
                    _ => None,
                };
                if let Some(rects) = self.settings.shop_layout.placements(game, &s.shop) {
                    let build = self.highlighted_build();
                    for (card, rect) in s.shop.iter().zip(rects) {
                        let fit = offer_fit(card, s, hero.as_ref(), &self.plan.focus);
                        let selected = chosen == Some((card.entity_id, card.slot));
                        let pin = self.library.marked(card, &self.art, recruit.lobby_races())
                            || card
                                .card_id
                                .as_ref()
                                .is_some_and(|id| self.pinned.contains(id));
                        let highlighted = self.core_card(build, card);
                        let core =
                            highlighted || self.plan.focus.role(card) >= crate::planner::Role::Core;
                        let step = match &hint {
                            PurchaseHint::Freeze(c)
                                if self.settings.show_purchase && c.entity_id == card.entity_id =>
                            {
                                Some(Marker {
                                    title: if s.actions.frozen.contains(&card.entity_id) {
                                        tr!("ЗАМОРОЖЕНО", "FROZEN")
                                    } else {
                                        tr!("ЗАМОРОЗЬ", "FREEZE")
                                    }
                                    .into(),
                                    detail: String::new(),
                                    accent: Accent::Bundle,
                                })
                            }
                            PurchaseHint::Buy {
                                card: reserve,
                                needs_slot: true,
                                ..
                            } if selected && reserve.entity_id == card.entity_id => Some(Marker {
                                title: tr!("В ЗАПАС", "HOLD").into(),
                                detail: String::new(),
                                accent: Accent::Buy,
                            }),
                            PurchaseHint::SellFor { target, .. }
                                if self.settings.show_purchase
                                    && target.entity_id == card.entity_id =>
                            {
                                Some(Marker {
                                    title: tr!("После продажи", "After sale").into(),
                                    detail: String::new(),
                                    accent: Accent::Fit,
                                })
                            }
                            PurchaseHint::Coins { minion, cost, .. }
                                if self.settings.show_purchase
                                    && card.entity_id == minion.entity_id =>
                            {
                                Some(Marker {
                                    title: tr!("После монет", "After Coins").into(),
                                    detail: tf!("{cost} зол.", "{cost} gold"),
                                    accent: Accent::Bundle,
                                })
                            }
                            PurchaseHint::Income {
                                source: crate::purchase::IncomeSource::Health(hp),
                                card: first,
                                ..
                            }
                            | PurchaseHint::Excavate {
                                spell: Some((first, hp)),
                                ..
                            } if self.settings.show_purchase
                                && card.entity_id == first.entity_id =>
                            {
                                Some(Marker {
                                    title: tf!("1 · {hp} ОЗ", "1 · {hp} HP"),
                                    detail: tr!("+1 зол.", "+1 gold").into(),
                                    accent: Accent::Buy,
                                })
                            }
                            PurchaseHint::Excavate { minion, cost, .. }
                                if self.settings.show_purchase
                                    && card.entity_id == minion.entity_id =>
                            {
                                Some(Marker {
                                    title: tr!("2 · Купить", "2 · Buy").into(),
                                    detail: tf!("{cost} зол.", "{cost} gold"),
                                    accent: Accent::Bundle,
                                })
                            }
                            _ => None,
                        };
                        let primary = if self.minimal() {
                            hud::tag(None, false, highlighted, pin)
                        } else {
                            step.or_else(|| hud::tag(fit, selected, core, pin))
                        };
                        let Some(marker) = primary else { continue };
                        if self.settings.help == crate::settings::Help::Experienced
                            && !selected
                            && !pin
                            && !core
                            && fit.is_some()
                        {
                            continue;
                        }
                        // Single line in the narrow gap between buttons and tier stars.
                        let mut marker = marker;
                        if highlighted {
                            marker.title = format!("★ {}", marker.title);
                        }
                        marker.detail.clear();
                        let height = rect
                            .height()
                            .min((crate::spatial::field_height(game) * 0.02).clamp(20., 32.));
                        let r = Rect::from_center_size(
                            rect.center(),
                            Vec2::new(rect.width().min(126.), height),
                        );
                        regions.push((r, marker));
                    }
                }
                if self.settings.show_purchase && !self.minimal() {
                    let action = match &hint {
                        PurchaseHint::Upgrade { tier, cost, .. } => Some((
                            -0.158,
                            tf!("УРОВЕНЬ {tier}", "TIER {tier}"),
                            tf!("{cost} зол.", "{cost} gold"),
                        )),
                        PurchaseHint::Roll { cost, .. } => Some((
                            0.155,
                            tr!("РОЛЛ", "REFRESH").into(),
                            tf!("{cost} зол.", "{cost} gold"),
                        )),
                        // Hero power positions vary between heroes and multiple-power states.
                        _ => None,
                    };
                    if let Some((x, title, detail)) = action {
                        let rect = Rect::from_center_size(
                            Pos2::new(
                                game.center().x + x * crate::spatial::field_height(game),
                                game.center().y - 0.463 * crate::spatial::field_height(game),
                            ),
                            Vec2::new(120., 36.),
                        );
                        if game.contains_rect(rect) {
                            regions.push((
                                rect,
                                Marker {
                                    title,
                                    detail,
                                    accent: Accent::Buy,
                                },
                            ));
                        }
                    }
                }
            }
            Some(RecruitView::Timewarp(s)) if self.settings.timewarp_markers || self.editing => {
                let ranked = candidates(
                    s,
                    self.manacost.timewarp.as_ref(),
                    hero.as_ref(),
                    &self.plan.focus,
                );
                let plan = best_bundle(&ranked, s.chronum);
                if let Some(rects) = self.settings.timewarp_layout.placements(game, &s.offers) {
                    for (c, rect) in s.offers.iter().zip(rects) {
                        let picked = !self.minimal()
                            && self.settings.show_purchase
                            && plan.contains(&c.slot);
                        let first = picked && plan.first() == Some(&c.slot);
                        let accent = if first {
                            Accent::Buy
                        } else if picked {
                            Accent::Bundle
                        } else if matches!((s.chronum,c.buy_cost),(Some(b),Some(p)) if p>b) {
                            Accent::Unaffordable
                        } else {
                            Accent::Neutral
                        };
                        let detail = if self.library.marked(c, &self.art, recruit.lobby_races()) {
                            tr!("ШАБЛОН", "TEMPLATE").into()
                        } else {
                            c.buy_cost
                                .map(|p| tf!("{p} хрон.", "{p} Chronums"))
                                .unwrap_or_default()
                        };
                        regions.push((
                            rect,
                            Marker {
                                title: format!(
                                    "{}#{} {}",
                                    if first {
                                        tr!("КУПИТЬ ", "BUY ")
                                    } else if picked {
                                        tr!("ДАЛЕЕ ", "NEXT ")
                                    } else {
                                        ""
                                    },
                                    c.slot,
                                    self.name(c)
                                ),
                                detail,
                                accent,
                            },
                        ));
                    }
                }
            }
            _ => {}
        }
        regions
    }
    fn draw_panel(&mut self, ctx: &egui::Context, pos: Pos2, scale: f32) -> Rect {
        let width = WIDTH * scale;
        egui::Area::new(egui::Id::new("hud"))
            .fixed_pos(pos)
            .constrain(false)
            .fade_in(false)
            .show(ctx, |ui| {
                hud::panel(ui, self.settings.opacity, |ui| {
                    ui.set_width(width);
                    hud::style(ui, &self.settings, scale);
                    let mut tabs = Tab::ALL.map(Tab::key);
                    if self.settings.contextual_hud
                        && !self.editing
                        && matches!(
                            Phase::current(&self.log.game),
                            Some(
                                Phase::Heroes | Phase::Combat | Phase::Discover(_) | Phase::Result
                            )
                        )
                    {
                        tabs[2].1 = tr!("Обзор", "Details");
                    }
                    if let Some(next) =
                        hud::tabs(ui, tabs, self.hud.tab.key().0, self.editing, scale)
                    {
                        self.hud.select(Tab::ALL[next], self.build_count());
                        if self.hud.tab == Tab::Action {
                            self.practice.revealed = true;
                        }
                    }
                    if self.editing {
                        let (rect, response) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 24.),
                            egui::Sense::drag(),
                        );
                        ui.painter()
                            .rect_filled(rect, 4, Color32::from_rgb(49, 66, 82));
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            tr!("Перетащить панель", "Drag panel"),
                            egui::FontId::proportional(13.),
                            Color32::WHITE,
                        );
                        if response.drag_started() {
                            self.drag = screen_cursor().map(|cursor| PanelDrag {
                                cursor,
                                offset: Vec2::from(self.settings.panel_offset),
                            });
                        }
                        if response.dragged()
                            && let (Some(drag), Some(cursor)) = (&self.drag, screen_cursor())
                        {
                            self.settings.panel_offset = (drag.offset
                                + Vec2::new(
                                    (cursor[0] - drag.cursor[0]) as f32
                                        * if self.settings.dock_right { -1. } else { 1. },
                                    (cursor[1] - drag.cursor[1]) as f32,
                                ) / ctx.pixels_per_point())
                            .max(Vec2::ZERO)
                            .into();
                        }
                        if response.drag_stopped() {
                            self.drag = None;
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.selectable_value(
                                &mut self.layout_editor,
                                false,
                                tr!("Панель и метки", "Panel and markers"),
                            );
                            ui.selectable_value(
                                &mut self.layout_editor,
                                true,
                                tr!("Виджеты", "Widgets"),
                            );
                        });
                        if self.layout_editor {
                            self.settings.profiles(ui);
                            self.settings.widgets.editor(ui, true);
                            if ui
                                .button(tr!("Готово (Ctrl+Shift+E)", "Done (Ctrl+Shift+E)"))
                                .clicked()
                            {
                                self.editing = false;
                            }
                            return;
                        }
                        ui.add(
                            egui::Slider::new(&mut self.settings.opacity, 20..=95)
                                .text(tr!("Фон", "Background")),
                        );
                        ui.checkbox(
                            &mut self.settings.spatial_labels,
                            tr!("Метки магазина", "Shop markers"),
                        );
                        ui.checkbox(
                            &mut self.settings.dock_right,
                            tr!("Привязка справа", "Dock right"),
                        );
                        ui.add(
                            egui::Slider::new(&mut self.settings.hud_scale, 85..=130)
                                .text(tr!("Масштаб %", "Scale %")),
                        );
                        ui.add(
                            egui::Slider::new(&mut self.settings.font_size, 13..=19)
                                .text(tr!("Шрифт", "Font")),
                        );
                        if self.log.game.recruit.hud_choices().is_some() {
                            ui.checkbox(
                                &mut self.settings.discover_labels,
                                tr!("Советы под картами раскопки", "Discover tips under cards"),
                            );
                            layout_sliders(ui, &mut self.settings.discover_layout);
                        } else {
                            layout_sliders(ui, &mut self.settings.shop_layout);
                        }
                        ui.checkbox(
                            &mut self.settings.timewarp_markers,
                            tr!(
                                "Метки Timewarp после настройки",
                                "Timewarp markers after setup"
                            ),
                        );
                        if matches!(self.log.game.hud_view(), Some(RecruitView::Timewarp(_))) {
                            layout_sliders(ui, &mut self.settings.timewarp_layout);
                        }
                        if ui
                            .button(tr!("Готово (Ctrl+Shift+E)", "Done (Ctrl+Shift+E)"))
                            .clicked()
                        {
                            self.editing = false;
                        }
                        return;
                    }
                    if self.usable()
                        && let Some(Phase::Tavern(turn)) = Phase::current(&self.log.game)
                    {
                        hud::tavern_turn(ui, turn);
                    }
                    match self.hud.tab {
                        Tab::Meta => self.hud_meta(ui),
                        Tab::Sales => self.draw_sales(ui),
                        Tab::Match => {
                            if self.settings.contextual_hud
                                && self.usable()
                                && let Some(phase) = Phase::current(&self.log.game)
                            {
                                self.draw_context(ui, phase);
                            } else {
                                self.draw_match(ui, true);
                            }
                            if !self.hidden() {
                                self.hud_recommendation(ui);
                            }
                        }
                        Tab::Action => self.draw_turn_page(ui),
                    }
                });
                if matches!(self.hud.tab, Tab::Match | Tab::Action)
                    && !self.editing
                    && self.settings.counters
                    && self.usable()
                    && !self.hidden()
                    && matches!(Phase::current(&self.log.game), Some(Phase::Tavern(_)))
                    && let Some(RecruitView::Tavern(s)) = self.log.game.hud_view()
                {
                    hud::bonus_panel(
                        ui,
                        &self.settings,
                        width,
                        scale,
                        &s.actions.counters.labels(),
                    );
                }
            })
            .response
            .rect
    }
    fn build_suggestion(&mut self, ui: &mut egui::Ui) {
        if self.hidden()
            || self.pinned_build.title().is_some()
            || !matches!(Phase::current(&self.log.game), Some(Phase::Tavern(_)))
        {
            return;
        }
        let Some(next) = &self.plan.pivot else { return };
        if companion::build_suggestion(ui, next) {
            self.pinned_build
                .toggle(next.title.clone(), Some(self.log.game.id));
        }
    }
    fn pins(&mut self, ui: &mut egui::Ui) {
        if let Some(title) = self.pinned_build.title().map(str::to_owned) {
            ui.horizontal_wrapped(|ui| {
                if self.plan.pinned.is_none() {
                    hud::small(
                        ui,
                        tf!(
                            "Закреплено  ·  {}",
                            "Pinned  ·  {}",
                            crate::i18n::build(&title)
                        ),
                    );
                }
                if ui
                    .small_button(tr!("Открепить сборку", "Unpin build"))
                    .clicked()
                {
                    self.pinned_build = Default::default();
                }
            });
        }
        if !self.hidden()
            && self.plan.pinned.is_some()
            && let Some(next) = &self.plan.pivot
            && ui
                .small_button(tf!(
                    "Закрепить «{}»",
                    "Pin “{}”",
                    crate::i18n::build(&next.title)
                ))
                .clicked()
        {
            self.pinned_build
                .toggle(next.title.clone(), Some(self.log.game.id));
        }
        if !self.usable() {
            return;
        }
        let Some(RecruitView::Tavern(s)) = self.log.game.hud_view() else {
            return;
        };
        if !self.log.game.recruit.spatial_shop_ready() {
            return;
        }
        ui.separator();
        ui.strong(tr!("Отмечать до конца матча", "Mark until match ends"));
        let mut toggle = None;
        ui.horizontal_wrapped(|ui| {
            for c in &s.shop {
                if let Some(id) = &c.card_id
                    && ui
                        .selectable_label(self.pinned.contains(id), self.name(c))
                        .clicked()
                {
                    toggle = Some(id.clone());
                }
            }
        });
        if let Some(id) = toggle
            && !self.pinned.remove(&id)
        {
            self.pinned.insert(id);
        }
        if !self.pinned.is_empty()
            && ui
                .small_button(tf!(
                    "Снять все метки карт ({})",
                    "Clear card marks ({})",
                    self.pinned.len()
                ))
                .clicked()
        {
            self.pinned.clear();
        }
    }
    fn show_main(&mut self, ctx: &egui::Context) {
        if !self.main_open {
            return;
        }
        let viewport = egui::ViewportBuilder::default()
            .with_title(MAIN_TITLE)
            .with_icon(companion::window_icon())
            .with_inner_size([1080., 740.])
            .with_min_inner_size([520., 420.]);
        ctx.show_viewport_immediate(main_id(), viewport, |ctx, _| {
            if ctx.input(|i| i.viewport().close_requested()) {
                self.main_open = false;
                if self.settings.close_to_tray && self.tray.available() {
                    self.tray.notify_hidden();
                } else {
                    self.save();
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close);
                }
                return;
            }
            if self.main_focus {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                self.main_focus = false;
            }
            let connected = self.usable() && !self.waiting_for_match();
            companion::sidebar(
                ctx,
                &mut self.main_tab,
                &mut self.settings.nav_collapsed,
                connected,
                self.settings.enabled,
            );
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(hud::BACKGROUND)
                        .inner_margin(egui::Margin::symmetric(22, 18)),
                )
                .show(ctx, |ui| {
                    hud::style(ui, &self.settings, 1.);
                    ui.spacing_mut().item_spacing = egui::vec2(8., 8.);
                    self.updates.show(ui, self.main_tab == MainTab::Settings);
                    if self.main_tab == MainTab::Builds {
                        self.companion_meta(ui);
                        return;
                    }
                    if self.main_tab == MainTab::Settings {
                        self.preferences(ui);
                        return;
                    }
                    companion::heading(ui, self.main_tab.title());
                    egui::ScrollArea::vertical()
                        .id_salt(self.main_tab as usize)
                        .show(ui, |ui| match self.main_tab {
                            MainTab::Match => {
                                if !self.log.game.pick.visible() && self.log.game.hud_view().is_none()
                                    && let Some(report) = &self.compass.current
                                {
                                    hud::small(ui, tf!(
                                        "TavernCompass · {} · Героев — {} · Существ — {} · Timewarp — {} · Гайдов — {}",
                                        "TavernCompass · {} · {} heroes · {} minions · {} Timewarp cards · {} guides",
                                        report.through, report.heroes.len(), report.minions.by_card.len(), report.timewarp.len(), report.builds.rows.len()
                                    ));
                                }
                                if !self.log.game.pick.visible() && self.log.game.hud_view().is_none()
                                    && let Some(status) = self.manacost.status()
                                {
                                    hud::small(ui, status);
                                }
                                if self.waiting_for_match() {
                                    let message = self.waiting_message();
                                    let start = self.game.log_location().map(|(_, start)| start);
                                    companion::waiting(ui, message, &mut self.log_config, start);
                                    if let Some(title) = self.pinned_build.pending_title() {
                                        let unpin = companion::surface().show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            self.waiting_build(ui, title);
                                            ui.small_button(tr!("Открепить сборку", "Unpin build")).clicked()
                                        }).inner;
                                        if unpin {
                                            self.pinned_build = Default::default();
                                        }
                                    }
                                } else {
                                    self.build_suggestion(ui);
                                    companion::surface().show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        self.draw_match(ui, false);
                                        self.pins(ui);
                                        if self.settings.show_opponents {
                                            ui.collapsing(
                                                tr!("История встреч", "Encounter history"),
                                                |ui| self.draw_opponents(ui),
                                            );
                                        }
                                    });
                                }
                                companion::surface().show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    self.draw_tribes(ui);
                                });
                            }
                            MainTab::History => self.history.show(ui, &self.art),
                            MainTab::Builds | MainTab::Settings => unreachable!(),
                        });
                });
        });
    }
}
fn yield_to_scout(markers: &mut Vec<MarkerSpec>, popup: &MarkerSpec) {
    markers.retain(|m| {
        m.x + m.width <= popup.x
            || m.y + m.height <= popup.y
            || m.x >= popup.x + popup.width
            || m.y >= popup.y + popup.height
    });
}

impl eframe::App for Overlay {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        crate::i18n::set(self.settings.language);
        match self.tray.poll() {
            Some(crate::tray::Action::Open) => {
                self.main_open = true;
                self.main_focus = true;
            }
            Some(crate::tray::Action::Quit) => {
                self.save();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            _ => {}
        }
        let was_editing = self.editing;
        let interacting = self.build_ui.interactive;
        let bounds = self
            .game
            .client_bounds((self.editing || interacting).then_some(self.window.handle()));
        self.handle_hotkeys(ctx, bounds.is_some());
        let visible = bounds.filter(|_| self.settings.enabled);
        if visible.is_none() {
            self.editing = false;
        }
        let sample = (visible.is_some() && !self.editing && self.game.capture_identity().is_some())
            .then(hud_digits);
        ctx.request_repaint_after(if sample.is_some() {
            Duration::from_millis(16)
        } else if self.main_open || visible.is_some() {
            POLL
        } else {
            Duration::from_millis(180)
        });
        let requested = self.keys.update(sample);
        if let Some((path, started)) = self.game.log_location() {
            let archive = self
                .path
                .as_deref()
                .and_then(|p| p.parent())
                .filter(|_| self.settings.record_combats);
            self.log.poll(path, started, archive);
            if self.usable()
                && (self.log.game.pick.visible()
                    || self.main_open
                    || self.log.game.hud_view().is_some())
                && let Some(build) = self.log.game.pick.build
            {
                self.stats.poll(build);
            }
        } else if self.log.source().is_some() {
            self.log = Default::default();
        }
        self.log.game.recruit.expire_playback(Instant::now());
        self.history.poll(
            &mut self.log,
            self.builds
                .snapshot()
                .map(|b| b.rows.as_slice())
                .unwrap_or_default(),
        );
        if self.settings.cleanup_power_logs {
            self.history.cleanup_logs(&self.log);
        }
        let build = self.log.game.pick.build;
        if self.main_open
            && matches!(
                self.main_tab,
                MainTab::Builds | MainTab::History | MainTab::Match
            )
            && build.is_none()
        {
            self.stats.poll(0);
        }
        self.art.catalogue = self.stats.catalogue(build);
        let patch = self.stats.live_patch();
        let needed = !self.stats.patch_unverified() && (build.is_some() || self.main_open);
        let catalogue_build = build.or_else(|| self.art.catalogue.as_ref()?.catalogue_build);
        self.compass.poll(
            needed,
            catalogue_build,
            patch,
            self.art.catalogue.as_ref(),
            self.settings.auto_translate_guides,
        );
        self.manacost.poll(
            catalogue_build,
            patch.filter(|_| needed),
            self.art.catalogue.as_ref(),
            self.compass.current.as_ref(),
        );
        let previous = self.builds.snapshot.clone();
        if self
            .builds
            .update(self.compass.builds.clone(), self.manacost.builds())
        {
            self.pinned_build
                .refresh_catalogue(previous.as_deref(), self.builds.snapshot());
        }
        crate::i18n::guides(self.builds.snapshot.as_ref());
        self.builds.failure.clone_from(&self.compass.error);
        if self.stats.patch_unverified() && !self.stats.loading() {
            self.builds.failure =
                Some(tr!("Патч пока не подтверждён", "Patch not yet verified").into());
        }
        self.art.russian = !crate::i18n::english();
        crate::i18n::catalogue(self.art.catalogue.as_ref());
        let pick = self.log.game.pick.visible();
        let match_active = self.log.game.hud_view().is_some();
        if !self.settings.enabled || pick || match_active || self.log.game.hud_result().is_some() {
            self.hud.show_waiting = false;
        }
        let ocr_active = self.usable() && (pick || match_active);
        let capture = if self.settings.auto_ocr && ocr_active && !self.editing {
            bounds.and_then(|b| {
                if pick || (match_active && screen_cursor().is_some_and(|c| b.cursor_near_deck(c)))
                {
                    self.game
                        .capture_identity()
                        .map(|(hwnd, pid)| CaptureRequest {
                            hwnd,
                            pid,
                            mode: if pick { "hero" } else { "deck" },
                        })
                } else {
                    None
                }
            })
        } else {
            None
        };
        self.ocr.poll(
            self.settings.auto_ocr,
            self.log.game.id,
            ocr_active,
            capture,
            &mut self.log.game.recruit,
        );
        if self.match_id != self.log.game.id {
            if !self.pins_for_next_game {
                self.pinned.clear();
            }
            self.pins_for_next_game = false;
            self.match_id = self.log.game.id;
            self.live_battle = Default::default();
            self.battle_key = None;
            self.odds_failed = false;
            self.result_since = None;
            self.hero_plates = false;
        }
        self.library
            .sync(self.match_id, self.usable() && (pick || match_active));
        self.pinned_build
            .sync(self.match_id, self.usable() && (pick || match_active));
        self.track_search();
        self.update_practice();
        if self.usable() && !self.editing {
            self.hud.follow(
                self.settings.contextual_hud,
                self.log.game.id,
                Phase::current(&self.log.game),
            );
        }
        if let Some(tab) = requested {
            self.hud.select(tab, self.build_count());
            if tab == Tab::Action {
                self.practice.revealed = true;
            }
        }
        self.refresh_plan();
        let enabled = self.usable()
            && match_active
            && (self.settings.show_opponents || self.settings.show_odds);
        // The plan key includes log offset, OCR/manual tribes and catalogue identity.
        let key = (
            self.planned.map_or(0, |(key, _)| key) ^ u64::from(self.hidden()),
            enabled,
        );
        if self.battle_key != Some(key) {
            self.battle_key = Some(key);
            let mut opening = enabled
                .then(|| self.log.game.recruit.hud_battle())
                .flatten()
                .filter(|o| !o.live);
            if let Some(o) = opening.as_mut().filter(|_| !self.hidden())
                && self.settings.show_purchase
                && let Some(RecruitView::Tavern(s)) = self.log.game.hud_view()
            {
                let hero = self.hero_context();
                let advice = self.advice(hero.as_ref());
                let first = self.turn.first(s, advice);
                o.inputs[0].preview = crate::purchase::Preview::new(s, &first).or_else(|| {
                    self.turn
                        .options(s, advice)
                        .iter()
                        .find_map(|h| crate::purchase::Preview::new(s, h))
                });
            }
            self.battle
                .refresh(opening, self.art.catalogue.as_deref(), |id| {
                    self.art.face(Some(id))
                });
        }
        self.battle.poll();
        // The animation and the following shop share one live simulation.
        let fight = (enabled
            && (self.settings.show_odds
                || matches!(self.log.game.hud_view(), Some(RecruitView::Combat(_)))))
        .then(|| self.log.game.recruit.strip_opening())
        .flatten();
        if self
            .live_battle
            .update(fight, self.art.catalogue.as_ref(), ctx)
        {
            self.odds_failed = false;
        }
        let last_odds = self.live_battle.odds();
        if let Some(rec) = &mut self.log.recording
            && let Some(o) = fight
            && let Some(result) = self.live_battle.result.as_ref()
            && last_odds.is_some_and(|p| !p.running)
        {
            rec.forecast(self.log.game.id, o, result.outcomes);
        }
        let show_result = if self.usable() && self.log.game.hud_result().is_some() {
            self.result_since.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(15)
        } else {
            self.result_since = None;
            false
        };
        let phase = Phase::current(&self.log.game);
        let previous = phase
            .zip(last_odds)
            .is_some_and(|(p, o)| p.shows_previous_odds(self.settings.show_shop_odds, o.turn));
        let show_bar = self.settings.show_odds
            && self.usable()
            && !pick
            && (matches!(self.log.game.hud_view(), Some(RecruitView::Combat(_))) || previous)
            && (match_active || show_result)
            && last_odds.is_some();
        self.odds_failed &= show_bar;
        self.hovered = None;
        self.hovered_hero = None;
        let mut marker_specs = Vec::new();
        let adaptive = !self.editing && (pick || match_active || show_result || phase.is_some());
        let auto =
            adaptive && self.usable() && self.settings.contextual_hud && self.hud.tab == Tab::Match;
        let quiet_combat = auto && matches!(phase, Some(Phase::Combat));
        let mut collapsed = false;
        let mut summary = None;
        let mut inspecting = false;
        self.build_ui.begin(
            self.window.bounds(),
            screen_cursor(),
            ctx.pixels_per_point(),
            self.hud.tab,
        );
        let bounds = visible
            .filter(|_| {
                self.editing
                    || self.hud.tab != Tab::Match
                    || self.hud.show_waiting
                    || (self.waiting_hud_pin().is_some() && self.waiting_for_match())
                    || pick
                    || match_active
                    || show_result
                    || !self.usable()
            })
            .map(|b| {
                let scale = ctx.pixels_per_point();
                let [w, h] = b.size();
                let [x, y] = b.origin();
                // Native labels and cursor coordinates use client pixels. Applying the
                // desktop scale twice makes their minimum height obscure the cards.
                let game = Rect::from_min_size(Pos2::ZERO, Vec2::new(w as f32, h as f32));
                let mut hero_rail = None;
                if !self.hidden()
                    && self.usable()
                    && !self.editing
                    && self.log.game.recruit.spatial_shop_ready()
                    && let Some(RecruitView::Tavern(s)) = self.log.game.hud_view()
                    && let Some(rects) = self.settings.shop_layout.placements(game, &s.shop)
                    && let Some([cx, cy]) = screen_cursor()
                {
                    let cursor = Pos2::new((cx - x) as f32, (cy - y) as f32);
                    let hit = s.shop.iter().zip(rects).find_map(|(c, rect)| {
                        crate::spatial::shop_hover(game, rect, cursor).then_some(c.entity_id)
                    });
                    inspecting = hit.is_some();
                    if self.settings.hover_details {
                        self.hovered = hit;
                    }
                }
                if self.usable() {
                    let regions = if pick {
                        if !self.editing
                            && let Some([cx, cy]) = screen_cursor()
                        {
                            let slots: Vec<_> = self.log.game.pick.offers.keys().copied().collect();
                            self.hovered_hero = heroes::hovered_slot(
                                game,
                                &slots,
                                Pos2::new((cx - x) as f32, (cy - y) as f32),
                            );
                        }
                        let plates = self.hero_markers(game);
                        if !self.editing && self.hud.tab == Tab::Match {
                            hero_rail =
                                heroes::panel_rail(game, &plates, self.settings.dock_right, scale);
                        }
                        plates
                    } else if self.hidden() {
                        vec![]
                    } else if let Some((offers, context)) = self.log.game.recruit.hud_choices() {
                        self.discover_markers(game, offers, context)
                    } else if self.settings.spatial_labels && !inspecting {
                        self.shop_markers(game)
                    } else {
                        vec![]
                    };
                    marker_specs = regions
                        .into_iter()
                        .filter_map(|(rect, marker)| {
                            let [left, top, right, bottom] = pixel_region(rect, game, 1., [w, h])?;
                            let (width, height) = (right - left, bottom - top);
                            let spec = MarkerSpec {
                                kind: crate::native_markers::Kind::Standard,
                                x: x + left,
                                y: y + top,
                                width,
                                height,
                                marker,
                                icons: Vec::new(),
                            };
                            spec.valid().then_some(spec)
                        })
                        .collect();
                }
                // The egui panel uses logical points.
                let game = Rect::from_min_size(Pos2::ZERO, game.size() / scale);
                let [max_width, max_height] = b.fit_hud([0, 0], [w, h]).size();
                let mut available_width = max_width as f32 / scale;
                if let Some(rail) = hero_rail {
                    available_width = available_width.min(rail.width());
                }
                let ui_scale = panel_scale(self.settings.hud_scale, available_width);
                let available = max_height as f32 / scale;
                let too_small = ui_scale < 0.65 || available < 160.;
                let has_pick = marker_specs.iter().any(|m| m.marker.accent == Accent::Buy);
                let redundant = match phase {
                    Some(Phase::Discover(_)) => has_pick,
                    Some(Phase::Combat) => show_bar && !self.odds_failed,
                    _ => false,
                };
                // Keep the native hint windows alive even with the egui surface hidden.
                if (auto && redundant) || (adaptive && too_small) {
                    collapsed = true;
                    if too_small && !(auto && redundant) && (!show_bar || self.odds_failed) {
                        let height = ((h as f32 * 0.066) as i32).clamp(20, 46);
                        if height + 4 < h / 12 && w >= 360 {
                            summary = Some(MarkerSpec {
                                kind: crate::native_markers::Kind::Standard,
                                x: x + (w - 350) / 2,
                                y: y + 3,
                                width: 350,
                                height,
                                marker: self.compact_hint(phase.filter(|_| self.usable())),
                                icons: vec![],
                            });
                        }
                    }
                    return b.fit_panel([0, 0], [1, 1]);
                }
                self.hud
                    .fit(available, hud::body_size(&self.settings, ui_scale));
                self.hud.clamp(self.build_count());
                let panel = self.draw_panel(ctx, ctx.screen_rect().min, ui_scale);
                let offset = Vec2::from(self.settings.panel_offset) * scale;
                let size = panel.size() * scale;
                let rail = hero_rail.or_else(|| {
                    crate::spatial::gutter(game, self.settings.dock_right, panel.width())
                        .filter(|_| adaptive)
                });
                let bounds = if let Some(rail) = rail {
                    let left = (rail.left() * scale).ceil() as i32;
                    let right = (rail.right() * scale).floor() as i32;
                    let width = (size.x.ceil() as i32).min(right - left);
                    let preferred = if rail.center().x > game.center().x {
                        w - width - offset.x.round() as i32
                    } else {
                        offset.x.round() as i32
                    };
                    // Keep the hover target stationary as the explanation opens.
                    let reserved = if self.hud.tab == Tab::Meta
                        || (self.hud.tab == Tab::Match && self.plan.pivot.is_some())
                    {
                        max_height
                    } else {
                        (size.y.ceil() as i32).min(max_height)
                    };
                    b.fit_hud(
                        [
                            preferred.clamp(left, right - width),
                            (offset.y.round() as i32).clamp(
                                0,
                                ((rail.bottom() * scale).floor() as i32 - reserved).max(0),
                            ),
                        ],
                        [width, size.y.ceil() as i32],
                    )
                } else {
                    b.place_hud(
                        [offset.x.round() as i32, offset.y.round() as i32],
                        [size.x.ceil() as i32, size.y.ceil() as i32],
                        self.settings.dock_right,
                    )
                };
                let [px, py] = bounds.origin();
                let [pw, ph] = bounds.size();
                marker_specs.retain(|m| {
                    m.x + m.width <= px || m.y + m.height <= py || m.x >= px + pw || m.y >= py + ph
                });
                bounds
            });
        // Use the last complete set to decide whether the next frame needs the
        // side list. A clipped or covered plate must never drop just one hero.
        self.hero_plates = pick
            && !marker_specs.is_empty()
            && marker_specs.len() == self.log.game.pick.offers.len();
        if pick && !self.hero_plates {
            marker_specs.clear();
        }
        if let Some(summary) = summary {
            marker_specs.retain(|m| {
                m.y >= summary.y + summary.height
                    || m.y + m.height <= summary.y
                    || m.x >= summary.x + summary.width
                    || m.x + m.width <= summary.x
            });
            marker_specs.push(summary);
        }
        if let Err(e) = self.window.sync(
            bounds.filter(|_| !collapsed),
            !self.editing && !self.build_ui.interactive,
        ) {
            log_error!("Overlay positioning failed: {e}");
            self.native_markers.hide();
            self.widgets.hide();
            let _ = self.window.sync(None, true);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let preview = self.editing && self.layout_editor;
        let extra = if let (Some(game), Some(panel)) = (visible, bounds)
            && (preview || (self.usable() && !pick && match_active) || show_bar)
        {
            let recruit = &self.log.game.recruit;
            if !preview
                && show_bar
                && !self.odds_failed
                && let Some(odds) = last_odds
                && let Some(bar) = crate::widgets::combat_bar(game, panel, odds, previous)
            {
                marker_specs.push(bar);
            }
            let cursor = if self.editing { None } else { screen_cursor() };
            let show_opponents = match_active
                && self.settings.show_opponents
                && self.settings.widgets.opponent_enabled();
            let opponent = cursor
                .filter(|_| show_opponents)
                .and_then(|point| game.leaderboard_place(point))
                .and_then(|place| recruit.opponent_at(place))
                .map(|preview| {
                    crate::widgets::opponent_strip(&self.art, preview, |c| self.name(c))
                });
            let enemy = if show_opponents
                && !quiet_combat
                && matches!(self.log.game.hud_view(), Some(RecruitView::Combat(_)))
            {
                recruit
                    .hud_opponent()
                    .map(|o| (o, recruit.encounters(o.player).len()))
            } else {
                None
            };
            let effective = self.settings.widgets.for_play(
                self.minimal() && !preview,
                inspecting,
                (self.hidden() || quiet_combat) && !preview,
            );
            let mut specs = crate::widgets::Scene {
                layout: &effective,
                plan: &self.plan,
                art: &self.art,
                enemy,
                preview,
            }
            .place(ctx, game, panel, &marker_specs, cursor, opponent);
            if !preview
                && !inspecting
                && self.settings.spatial_labels
                && recruit.spatial_shop_ready()
                && let Some(tip) = &self.plan.position
                && effective.position_enabled()
            {
                crate::widgets::order_widget(game, panel, &marker_specs, &mut specs, tip);
            }
            if show_opponents && !quiet_combat && !preview && self.settings.portrait_labels {
                crate::widgets::portrait_labels(game, panel, recruit, &marker_specs, &mut specs);
            }
            if !preview && (pick || matches!(phase, Some(Phase::Discover(_) | Phase::Result))) {
                specs.clear();
            }
            specs
        } else {
            vec![]
        };
        if let Some(popup) = extra
            .iter()
            .find(|m| m.kind == crate::native_markers::Kind::Scout)
        {
            yield_to_scout(&mut marker_specs, popup);
        }
        let is_bar = |m: &MarkerSpec| matches!(m.kind, crate::native_markers::Kind::Odds { .. });
        if let Err(e) = self.native_markers.sync(&marker_specs) {
            log_error!("Native markers failed: {e}");
            if marker_specs.iter().any(is_bar) {
                self.odds_failed = true;
                marker_specs.retain(|m| !is_bar(m));
                let _ = self.native_markers.sync(&marker_specs);
            } else {
                self.marker_error = Some(e.to_string());
                if pick {
                    self.settings.hero_labels = false;
                } else if self.log.game.recruit.hud_choices().is_some() {
                    self.settings.discover_labels = false;
                } else {
                    self.settings.spatial_labels = false;
                }
            }
        } else if !marker_specs.is_empty() {
            self.marker_error = None;
        }
        if let Err(e) = self.widgets.sync(&extra) {
            self.widget_error = Some(e.to_string());
        } else if !extra.is_empty() {
            self.widget_error = None;
        }
        if !self.editing {
            self.drag = None;
            if was_editing || interacting {
                self.game.return_focus(self.window.handle());
            }
        }
        self.art.poll(ctx);
        self.updates.poll();
        self.show_main(ctx);
        if self.updates.restart {
            self.save();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        self.track_search();
        if self.drag.is_none()
            && self
                .save_attempt
                .is_none_or(|t| t.elapsed() > Duration::from_secs(1))
        {
            self.save();
        }
    }
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.save();
    }
}

impl Overlay {
    fn track_search(&mut self) {
        if self.pinned_build.title().is_none() && self.pinned.is_empty() {
            self.search_start = None;
        } else if self
            .search_start
            .as_ref()
            .is_none_or(|(game, title, pins, _)| {
                *game != self.match_id
                    || title.as_deref() != self.pinned_build.title()
                    || pins != &self.pinned
            })
        {
            self.search_start = Some((
                self.match_id,
                self.pinned_build.title().map(str::to_owned),
                self.pinned.clone(),
                self.log.game.recruit.spending,
            ));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn panel_keeps_user_scale_across_aspect_ratios_and_dpi() {
        for size in [
            [1200, 675],
            [1200, 800],
            [1280, 720],
            [1920, 1200],
            [2560, 1080],
        ] {
            let game = crate::windows::ClientBounds::for_test([-1200, 0], size);
            let limit = game.fit_hud([0, 0], size).size()[0];
            for dpi in [1., 1.25, 1.5] {
                let available = limit as f32 / dpi;
                assert_eq!(panel_scale(100, available), 1.);
                for percent in [85, 100, 130] {
                    let width = WIDTH * panel_scale(percent, available) + 22.;
                    let requested = WIDTH * (percent as f32 / 100.) + 22.;
                    assert!((width - requested.min(available)).abs() < 0.01);
                }
            }
        }
    }

    #[test]
    fn scout_temporarily_hides_the_overlapping_top_forecast() {
        use crate::native_markers::Kind;
        let mut popup = MarkerSpec {
            kind: Kind::Scout,
            x: 100,
            y: 100,
            width: 520,
            height: 180,
            icons: vec![],
            marker: Marker {
                title: "Стол".into(),
                detail: String::new(),
                accent: Accent::Neutral,
            },
        };
        let bar = MarkerSpec {
            kind: Kind::Odds {
                values: [35, 5, 60],
                partial: false,
                impact: Some(Default::default()),
            },
            x: 140,
            y: 12,
            width: 420,
            height: 88,
            ..popup.clone()
        };
        let mut markers = vec![bar];
        yield_to_scout(&mut markers, &popup);
        assert_eq!(markers.len(), 1);
        popup.y -= 1;
        yield_to_scout(&mut markers, &popup);
        assert!(markers.is_empty());
    }

    #[test]
    fn new_install_opens_the_power_log_setup_page() {
        use crate::log_config::Status;
        assert!(MainTab::initial(&Status::Missing) == MainTab::Match);
        assert!(MainTab::initial(&Status::Error("log.config".into())) == MainTab::Match);
        assert!(MainTab::initial(&Status::Ready) == MainTab::Builds);
    }

    #[test]
    fn toggle_opens_an_idle_match_panel_even_when_the_hud_is_enabled() {
        for initial in [true, false] {
            let mut hud = HudPages::default();
            let mut enabled = initial;
            hud.toggle(&mut enabled, true);
            assert!(enabled && hud.show_waiting);
            hud.toggle(&mut enabled, true);
            assert!(!enabled && !hud.show_waiting);
            hud.toggle(&mut enabled, true);
            assert!(enabled && hud.show_waiting);
        }
    }

    #[test]
    fn toggle_still_hides_a_live_match_or_a_visible_build_guide() {
        for (tab, waiting) in [(Tab::Match, false), (Tab::Meta, true)] {
            let mut hud = HudPages {
                tab,
                ..Default::default()
            };
            let mut enabled = true;
            hud.toggle(&mut enabled, waiting);
            assert!(!enabled && !hud.show_waiting);
            hud.toggle(&mut enabled, waiting);
            assert!(enabled && !hud.show_waiting);
            assert_eq!(hud.tab, tab);
        }
    }

    #[test]
    fn hud_digits_follow_visible_tabs_without_gaps() {
        for (i, expected) in Tab::ALL.into_iter().enumerate() {
            let mut keys = HudKeys::default();
            keys.update(Some(([false; 4], false)));
            let mut pressed = [false; 4];
            pressed[i] = true;
            assert_eq!(keys.update(Some((pressed, false))), Some(expected));
            assert_eq!(expected.key().0, i + 1);
        }
    }
    #[test]
    fn plan_and_sales_are_independent() {
        let mut h = HudPages::default();
        for tab in [Tab::Sales, Tab::Sales, Tab::Action, Tab::Action, Tab::Sales] {
            h.select(tab, 0);
            assert_eq!(h.tab, tab);
        }
        assert_eq!(Tab::Action.key().0, 3);
        assert_eq!(Tab::Sales.key().0, 4);
    }
    #[test]
    fn practice_reveals_only_the_current_decision() {
        let mut p = Practice::default();
        assert!(!p.hidden());
        p.sync(Some(1));
        assert!(p.hidden());
        p.revealed = true;
        p.sync(Some(1));
        assert!(!p.hidden());
        p.sync(Some(2));
        assert!(p.hidden());
        p.sync(None);
        assert!(!p.hidden());
        p.sync(Some(2));
        assert!(p.hidden());
    }
    #[test]
    fn hud_digits_ignore_keys_held_when_focus_returns() {
        let mut k = HudKeys::default();
        assert_eq!(k.update(Some(([true, false, false, false], false))), None);
        assert_eq!(k.update(None), None);
        assert_eq!(k.update(Some(([true, false, false, false], false))), None);
        k.update(Some(([false; 4], false)));
        assert_eq!(
            k.update(Some(([true, false, false, false], false))),
            Some(Tab::Match)
        );
    }
    #[test]
    fn hud_digits_switch_once_per_unmodified_press() {
        let mut k = HudKeys::default();
        k.update(Some(([false; 4], false)));
        assert_eq!(k.update(Some(([false, true, false, false], true))), None);
        assert_eq!(k.update(Some(([false, true, false, false], false))), None);
        k.update(Some(([false; 4], false)));
        assert_eq!(
            k.update(Some(([false, true, false, false], false))),
            Some(Tab::Meta)
        );
        assert_eq!(k.update(Some(([false, true, false, false], false))), None);
    }
    #[test]
    fn meta_pages_fit_small_screens_and_retain_the_selected_tab() {
        let mut h = HudPages::default();
        h.fit(540., 15.);
        assert!((2..=4).contains(&h.page_size()));
        h.select(Tab::Meta, 6);
        h.select(Tab::Meta, 6);
        assert_eq!(h.meta_page, 1);
        h.fit(1200., 15.);
        h.clamp(6);
        assert_eq!((h.tab, h.meta_page), (Tab::Meta, 0));
        h.fit(140., 20.);
        assert_eq!(h.page_size(), 1);
    }

    #[test]
    fn meta_pages_cycle_and_clamp_after_lobby_filter_changes() {
        let mut h = HudPages::default();
        h.select(Tab::Meta, 14);
        assert_eq!(h.meta_page, 0);
        h.select(Tab::Meta, 14);
        assert_eq!(h.meta_page, 1);
        h.select(Tab::Meta, 14);
        assert_eq!(h.meta_page, 2);
        h.clamp(7);
        assert_eq!(h.meta_page, 1);
        h.select(Tab::Meta, 7);
        assert_eq!(h.meta_page, 0);
    }
}
