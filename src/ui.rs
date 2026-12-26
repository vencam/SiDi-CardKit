//! Okno aplikace. Dlouhé operace běží ve vlákně a výsledek posílají zpátky přes kanál.
use cardkit::card::{self, Card, Status};
use cardkit::catalog::{self, Catalog};
use cardkit::config::{self, Board, Config};
use cardkit::{remove, supply};
use cardkit::games::{self, GameState, Library, Need};
use cardkit::import;
use cardkit::github::Hub;
use cardkit::missing::{self, Missing};
use cardkit::seen::Seen;
use cardkit::plan::{self, FirmwareChoice, Plan, Report, Selection};
use cardkit::{human_date, human_size, tr, win, Progress};
use eframe::egui::{self, vec2, Align, Color32, CornerRadius, FontId, Layout, Margin, RichText, Sense, Stroke};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};

const BG: Color32 = Color32::from_rgb(15, 18, 25);
const PANEL: Color32 = Color32::from_rgb(23, 27, 37);
const CARD: Color32 = Color32::from_rgb(32, 38, 52);
const LINE: Color32 = Color32::from_rgb(46, 54, 71);
const TEXT: Color32 = Color32::from_rgb(226, 230, 238);
const DIM: Color32 = Color32::from_rgb(150, 159, 178);
const ACCENT: Color32 = Color32::from_rgb(64, 214, 190);
const GOOD: Color32 = Color32::from_rgb(112, 200, 128);
const WARN: Color32 = Color32::from_rgb(240, 184, 88);
/// Stejná stránka jako u ZXRay.
const COFFEE: &str = "https://ko-fi.com/zxray";
const BAD: Color32 = Color32::from_rgb(238, 118, 110);
const NEW: Color32 = Color32::from_rgb(120, 170, 250);

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Settings {
    czech: Option<bool>,
    board128: bool,
    rom_dirs: Vec<PathBuf>,
    /// Položky, které uživatel nechce řešit.
    ignored: BTreeSet<String>,
}

#[derive(Clone, PartialEq)]
struct Target {
    root: PathBuf,
    label: String,
    letter: Option<char>,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab { Overview, Todo, Cores, Arcade, Files, Missing, Report, Remove }

struct Loaded {
    cfg: Config,
    cat: Arc<Catalog>,
    card: Arc<Card>,
    lib: Arc<Library>,
    states: Arc<Vec<GameState>>,
}

enum Msg {
    Loaded(Box<Loaded>),
    /// Rychlá kontrola po doplnění souboru, výběr k zápisu zůstává.
    Checked(Box<Loaded>, Option<Found>),
    Done(Box<Report>),
    Import(import::Import),
    /// Co jde z karty smazat.
    Contents(remove::Contents),
    Removed(Box<Loaded>, plan::Removed),
    Error(String),
}

struct Job {
    rx: Receiver<Msg>,
    progress: Progress,
    now: Arc<Mutex<(String, f32)>>,
    writing: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum RowState { New, Current, Update }

/// Jedna věc, kterou je na kartě potřeba vyřešit.
#[derive(Clone, Copy, PartialEq)]
enum Item { Firmware, Menu, Core(usize), Game(usize), Bios(usize), Zip(usize), Hidden }

/// Položka, kterou si uživatel nechal zkontrolovat.
#[derive(Clone)]
enum Check { Bios(String), /** Soubory popisů her z jednoho řádku. */ Game(Vec<String>), Folder, /** Hry podle obsahu archivů. */ Content }

/// Odkud dodat soubory před kontrolou.
enum Supply { Nothing, File(PathBuf, config::Requirement), Web(config::Requirement), Folder(PathBuf, Vec<config::Requirement>), /** Stránka volné hry na webu MAME. */ Free(String), Content }

/// Co se našlo ve složce, kterou uživatel vybral.
struct Found { dir: PathBuf, copied: Vec<String>, failed: Vec<String>, looked: Option<games::Looked> }

/// Co s chybějícím souborem udělat.
#[derive(Clone)]
enum Act { Check(Check), Unpack(usize), Download(usize), Choose(usize), Folder, Content, /** Otevře okno hry, stažení se potvrzuje tam. */ Detail(usize) }

struct Todo {
    item: Item,
    /// 1 aktualizovat, 2 doplnit, 3 sehnat, 4 nechci.
    part: usize,
    kind: String,
    name: String,
    info: String,
    /// Pod čím se položka schová, když ji uživatel nechce.
    keys: Vec<String>,
    /// Jen u toho, co musí sehnat uživatel.
    free: Option<bool>,
}

pub struct App {
    data: PathBuf,
    settings: Settings,
    drives: Vec<win::Drive>,
    drives_at: std::time::Instant,
    target: Option<Target>,
    board: Board,
    board_forced: bool,
    tab: Tab,
    job: Option<Job>,
    loaded: Option<Loaded>,
    sel: Selection,
    rows: Vec<RowState>,
    seen: Seen,
    /// Jádra, která od posledního načtení přibyla v repozitáři.
    fresh: HashSet<usize>,
    unpacked: usize,
    search: String,
    group: String,
    alternatives: bool,
    game_filter: usize,
    /// Část stránky Co řešit: vše, aktualizovat, doplnit, sehnat.
    todo_part: usize,
    /// Část stránky Co chybí: zipy, BIOSy, co doplní aplikace.
    part: usize,
    /// Soupis chybějícího. Počítá se jen po změně, sahá totiž i na kartu.
    gone: Option<(bool, HashSet<usize>, Arc<Missing>)>,
    detail: Option<Need>,
    /// Kdy se naposledy zkopírovaly názvy zipů.
    copied: Option<std::time::Instant>,
    /// Kdy se naposledy uložil seznam toho, co sehnat.
    saved: Option<std::time::Instant>,
    checking: Option<Check>,
    /// Výsledek poslední kontroly.
    checked: Option<(Color32, String)>,
    /// Hry, ke kterým se zipy našly až při kontrole.
    arrived: BTreeSet<usize>,
    /// Souhlas s podmínkou webu MAME u volné hry.
    agreed: bool,
    /// Obsah karty na stránce Smazat z karty, výběr a připravené smazání.
    contents: Option<remove::Contents>,
    contents_asked: bool,
    picked: BTreeSet<usize>,
    kind: usize,
    removing: Option<remove::Plan>,
    forget: bool,
    forget_keys: Vec<String>,
    removed: Option<(Color32, String, Option<PathBuf>)>,
    import: Option<import::Import>,
    /// Systém, na který je zúžený seznam ostatních her.
    file_sys: Option<usize>,
    error: Option<String>,
    report: Option<Report>,
    confirm: Option<Plan>,
    #[cfg(feature = "snapshot")]
    snap: snapshot::Snap,
}

pub fn icon() -> egui::IconData {
    egui::IconData { rgba: crate::icon::draw(64), width: 64, height: 64 }
}

fn style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let dir = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into())).join("Fonts");
    for (name, file, family) in [("ui", "segoeui.ttf", egui::FontFamily::Proportional), ("bold", "seguisb.ttf", egui::FontFamily::Name("bold".into()))] {
        let rest = fonts.families[&egui::FontFamily::Proportional].clone();
        let list = fonts.families.entry(family).or_insert(rest);
        if let Ok(b) = std::fs::read(dir.join(file)) {
            list.insert(0, name.to_string());
            fonts.font_data.insert(name.to_string(), Arc::new(egui::FontData::from_owned(b)));
        }
    }
    // Ikony jsou ve Windows 10 i 11. Bez nich se ukáže jen text.
    let mut list = fonts.families[&egui::FontFamily::Proportional].clone();
    if let Some(b) = ["SegoeIcons.ttf", "segmdl2.ttf"].iter().find_map(|f| std::fs::read(dir.join(f)).ok()) {
        list.insert(0, "icons".into());
        fonts.font_data.insert("icons".into(), Arc::new(egui::FontData::from_owned(b)));
        ICONS.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    fonts.families.insert(egui::FontFamily::Name("icons".into()), list);
    ctx.set_fonts(fonts);
    // Výchozí krok je jen jeden řádek seznamu na zub kolečka.
    ctx.options_mut(|o| o.input_options.line_scroll_speed = win::wheel_lines() as f32 * 40.0);
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut(|s| {
        let v = &mut s.visuals;
        v.panel_fill = BG;
        v.window_fill = PANEL;
        v.window_stroke = Stroke::new(1.0_f32, LINE);
        v.extreme_bg_color = Color32::from_rgb(14, 17, 23);
        v.override_text_color = Some(TEXT);
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = Color32::from_rgb(40, 104, 97);
        v.selection.stroke = Stroke::new(1.0_f32, TEXT);
        v.striped = false;
        for (w, fill) in [(&mut v.widgets.inactive, CARD), (&mut v.widgets.hovered, Color32::from_rgb(45, 52, 68)), (&mut v.widgets.active, Color32::from_rgb(54, 62, 80)), (&mut v.widgets.open, CARD)] {
            w.weak_bg_fill = fill;
            w.corner_radius = CornerRadius::same(6);
            w.bg_stroke = Stroke::new(1.0_f32, LINE);
            w.expansion = 0.0;
        }
        // Posuvník a zaškrtávátka musí být na tmavém pozadí dobře vidět.
        v.widgets.inactive.bg_fill = Color32::from_rgb(72, 84, 110);
        v.widgets.open.bg_fill = CARD;
        v.widgets.hovered.bg_fill = Color32::from_rgb(98, 113, 145);
        v.widgets.active.bg_fill = ACCENT;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
        v.window_corner_radius = CornerRadius::same(14);
        v.menu_corner_radius = CornerRadius::same(10);
        s.interaction.selectable_labels = false;
        s.spacing.scroll = egui::style::ScrollStyle { bar_width: 10.0, bar_inner_margin: 6.0, bar_outer_margin: 0.0, handle_min_length: 40.0, foreground_color: false, ..egui::style::ScrollStyle::solid() };
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size.y = 28.0;
        s.spacing.icon_width = 18.0;
        for (t, z) in [(egui::TextStyle::Body, 14.5), (egui::TextStyle::Button, 14.5), (egui::TextStyle::Small, 12.5), (egui::TextStyle::Heading, 22.0)] {
            s.text_styles.insert(t, FontId::proportional(z));
        }
    });
}

fn bold(t: impl Into<String>, size: f32) -> RichText {
    RichText::new(t).font(FontId::new(size, egui::FontFamily::Name("bold".into())))
}
fn dim(t: impl Into<String>) -> RichText {
    RichText::new(t).color(DIM)
}
static ICONS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
mod ico {
    pub const HOME: &str = "\u{e80f}";
    pub const TODO: &str = "\u{e9d5}";
    pub const CORE: &str = "\u{e950}";
    pub const GAME: &str = "\u{e7fc}";
    pub const FOLDER: &str = "\u{e8b7}";
    pub const DOWNLOAD: &str = "\u{e896}";
    pub const DONE: &str = "\u{e73e}";
    pub const SETUP: &str = "\u{e713}";
    pub const RELOAD: &str = "\u{e72c}";
    pub const COPY: &str = "\u{e8c8}";
    pub const OPEN: &str = "\u{e8a7}";
    pub const ADD: &str = "\u{e710}";
    pub const SAVE: &str = "\u{e74e}";
    pub const NEXT: &str = "\u{e76c}";
    pub const CARD: &str = "\u{e7f1}";
    pub const TRASH: &str = "\u{e74d}";
    pub const FIND: &str = "\u{e721}";
    pub const COFFEE: &str = "\u{ec32}";
}
fn icon_font(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("icons".into()))
}
fn has_icons() -> bool {
    ICONS.load(std::sync::atomic::Ordering::Relaxed)
}
/// Text s ikonou vpředu.
fn with_icon(i: &str, t: &str, size: f32, color: Color32) -> egui::text::LayoutJob {
    let mut j = egui::text::LayoutJob::default();
    let f = |font, color| egui::TextFormat { font_id: font, color, valign: Align::Center, ..Default::default() };
    if has_icons() {
        j.append(i, 0.0, f(icon_font(size), color));
    }
    j.append(t, if has_icons() { 8.0 } else { 0.0 }, f(FontId::proportional(size), color));
    j
}
fn button(ui: &mut egui::Ui, i: &str, t: String) -> bool {
    ui.button(with_icon(i, &t, 14.5, TEXT)).clicked()
}
fn title(ui: &mut egui::Ui, t: String, sub: String) {
    ui.label(bold(t, 26.0));
    if !sub.is_empty() {
        ui.label(dim(sub));
    }
    ui.add_space(4.0);
}
/// Šířka sloupců seznamu, stejná s posuvníkem i bez něj.
fn list_width(ui: &egui::Ui) -> f32 {
    ui.available_width() - 16.0 - 24.0 - 4.0 * 8.0
}
fn head(ui: &mut egui::Ui, w: f32, cols: &[(f32, String)]) {
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        for (k, t) in cols {
            cell(ui, w * k, |ui| cut(ui, dim(t).small()));
        }
    });
}
/// Posouvá kolečko a posuvník. Tažení myší po obsahu ne, bralo by to kliknutí na řádky.
fn scroll() -> egui::ScrollArea {
    egui::ScrollArea::vertical().scroll_source(egui::scroll_area::ScrollSource { drag: false, ..Default::default() })
}
/// Dlouhý seznam. Kreslí se jen viditelné řádky, posouvá i Page Up/Down, Home a End.
fn list(ui: &mut egui::Ui, salt: impl std::hash::Hash, h: f32, n: usize, mut add: impl FnMut(&mut egui::Ui, usize)) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        scroll().id_salt(salt).auto_shrink(false).show_rows(ui, h, n, |ui, range| {
            scroll_keys(ui);
            for k in range {
                add(ui, k);
            }
        });
    });
}
fn scroll_keys(ui: &mut egui::Ui) {
    if ui.ctx().wants_keyboard_input() {
        return;
    }
    let page = ui.clip_rect().height() * 0.9;
    for (k, d) in [(egui::Key::PageDown, -page), (egui::Key::PageUp, page), (egui::Key::Home, 1e6), (egui::Key::End, -1e6)] {
        if ui.input(|i| i.key_pressed(k)) {
            ui.scroll_with_delta(vec2(0.0, d));
        }
    }
}
/// Řádek seznamu, na který jde kliknout.
fn row(ui: &mut egui::Ui, h: f32, on: bool, add: impl FnOnce(&mut egui::Ui)) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    let hot = ui.rect_contains_pointer(r);
    let fill = if on { ACCENT.gamma_multiply(if hot { 0.17 } else { 0.11 }) } else if hot { CARD } else { PANEL.gamma_multiply(0.75) };
    ui.painter().rect_filled(r, CornerRadius::same(8), fill);
    if on {
        ui.painter().rect_filled(egui::Rect::from_min_size(r.min + vec2(0.0, 8.0), vec2(3.0, h - 16.0)), CornerRadius::same(2), ACCENT);
    }
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(12.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
    // Prázdné políčko tmavé, ať nevypadá jako zaškrtnuté.
    let v = &mut c.visuals_mut().widgets;
    v.inactive.bg_fill = BG;
    v.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(84, 96, 122));
    add(&mut c);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}
/// Složky s hrami a k nim ta, do které aplikace stahuje volné hry.
fn with_free(data: &std::path::Path, mut dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let d = data.join("volne-hry");
    if d.is_dir() && !dirs.contains(&d) { dirs.push(d); }
    dirs
}
/// Zipy ke hře jsou, stačí ji zapsat.
fn buildable(s: &GameState) -> bool {
    matches!(s, GameState::Ready(_) | GameState::Outdated { .. })
}
/// Malé tlačítko v řádku seznamu.
fn small(ui: &mut egui::Ui, on: bool, text: String, main: bool) -> bool {
    ui.spacing_mut().button_padding = vec2(10.0, 3.0);
    let b = egui::Button::new(RichText::new(text).size(13.5).color(if main { ACCENT } else { TEXT })).fill(CARD).stroke(Stroke::new(1.0_f32, if main { ACCENT.gamma_multiply(0.5) } else { LINE }));
    ui.add_enabled(on, b).clicked()
}
/// Dva řádky textu v jedné buňce.
fn two(ui: &mut egui::Ui, w: f32, a: RichText, b: String) {
    ui.allocate_ui_with_layout(vec2(w, 40.0), Layout::top_down(Align::Min), |ui| {
        ui.set_min_width(w);
        ui.set_max_width(w);
        ui.spacing_mut().item_spacing.y = 0.0;
        cut(ui, a);
        cut(ui, dim(b).small());
    });
}
fn more(ui: &mut egui::Ui, w: f32, t: String) {
    cell(ui, w, |ui| {
        ui.label(RichText::new(t).color(ACCENT));
        if has_icons() {
            ui.label(RichText::new(ico::NEXT).font(icon_font(10.0)).color(ACCENT));
        }
    });
}
fn first_url(t: &str) -> Option<&str> {
    t.split_whitespace().find(|w| w.starts_with("https://")).map(|w| w.trim_end_matches(['.', ',']))
}

fn boxed(color: Color32) -> egui::Frame {
    egui::Frame::new().fill(color).corner_radius(CornerRadius::same(12)).inner_margin(Margin::same(16))
}
fn chip(ui: &mut egui::Ui, text: String, color: Color32) {
    egui::Frame::new().fill(color.gamma_multiply(0.16)).corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(8, 1))
        .show(ui, |ui| ui.label(RichText::new(text).color(color).size(12.5)));
}
fn primary(ui: &mut egui::Ui, text: String, on: bool) -> bool {
    let b = egui::Button::new(bold(text, 15.0).color(if on { Color32::from_rgb(10, 26, 24) } else { DIM }))
        .fill(if on { ACCENT } else { CARD }).stroke(Stroke::NONE).corner_radius(CornerRadius::same(10)).min_size(vec2(140.0, 38.0));
    ui.add_enabled(on, b).clicked()
}
/// 124940 -> „124 940“
fn thousands(n: usize) -> String {
    let s = n.to_string();
    s.char_indices().flat_map(|(i, c)| (i > 0 && (s.len() - i) % 3 == 0).then_some(if cardkit::is_czech() { '\u{a0}' } else { ',' }).into_iter().chain([c])).collect()
}
fn danger(ui: &mut egui::Ui, text: String, on: bool) -> bool {
    let b = egui::Button::new(bold(text, 15.0).color(if on { Color32::from_rgb(40, 10, 8) } else { DIM }))
        .fill(if on { BAD } else { CARD }).stroke(Stroke::NONE).corner_radius(CornerRadius::same(10)).min_size(vec2(140.0, 38.0));
    ui.add_enabled(on, b).clicked()
}
/// Buňka pevné šířky, delší text se zkrátí.
fn cell(ui: &mut egui::Ui, w: f32, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(vec2(w, 26.0), Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_width(w);
        ui.set_max_width(w);
        add(ui);
    });
}
fn cut(ui: &mut egui::Ui, t: RichText) {
    ui.add(egui::Label::new(t).truncate());
}

fn group_name(g: &str) -> String {
    match g {
        "computer" => tr!("Počítače", "Computers"),
        "console" => tr!("Konzole", "Consoles"),
        "arcade" => tr!("Arkády", "Arcade"),
        "jotego" => tr!("Arkády Jotego", "Jotego arcade"),
        "arcade-old" => tr!("Starší arkády (archivy)", "Older arcade (archives)"),
        x => x.to_string(),
    }
}

/// U klasického SiDi může přeskočený mezikrok desku vyřadit, tam rozhoduje člověk.
fn firmware_safe(l: &Loaded) -> bool {
    match l.cat.firmware.as_ref().and_then(|f| f.step.as_ref()) { None => true, Some((v, _)) => matches!(l.card.firmware, Some(Some(x)) if x >= *v) }
}

impl App {
    pub fn new(cc: &eframe::CreationContext) -> Self {
        style(&cc.egui_ctx);
        let data = config::data_dir();
        let settings: Settings = std::fs::read(data.join("settings.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Settings { board128: true, ..Default::default() });
        cardkit::set_czech(settings.czech.unwrap_or_else(win::prefers_czech));
        let mut a = App {
            board: if settings.board128 { Board::SiDi128 } else { Board::SiDi },
            seen: Seen::open(&data), fresh: HashSet::new(), data, settings, drives: vec![], drives_at: std::time::Instant::now(), target: None, board_forced: false, tab: Tab::Overview,
            job: None, loaded: None, sel: Selection::default(), rows: vec![], unpacked: 0, search: String::new(), group: String::new(), alternatives: false,
            game_filter: 0, todo_part: 0, part: 0, gone: None, detail: None, copied: None, saved: None, checking: None, checked: None, arrived: BTreeSet::new(), agreed: false, contents: None, contents_asked: false, picked: BTreeSet::new(), kind: 0, removing: None, forget: true, forget_keys: vec![], removed: None, import: None, file_sys: None, error: None, report: None, confirm: None,
            #[cfg(feature = "snapshot")]
            snap: Default::default(),
        };
        #[cfg(feature = "snapshot")]
        a.snapshot_args(&cc.egui_ctx);
        if a.target.is_none() {
            a.refresh_drives();
        }
        a
    }

    fn save(&self) {
        let _ = std::fs::create_dir_all(&self.data);
        let _ = std::fs::write(self.data.join("settings.json"), serde_json::to_vec_pretty(&self.settings).unwrap_or_default());
    }

    fn refresh_drives(&mut self) {
        self.drives_at = std::time::Instant::now();
        self.drives = win::removable_drives();
        let gone = self.target.as_ref().and_then(|t| t.letter).is_some_and(|l| !self.drives.iter().any(|d| d.letter == l));
        if gone && self.job.is_none() {
            self.target = None;
            self.clear();
        }
        if self.target.is_none() {
            // Předvybere kartu jen tehdy, když je jediná možná.
            let ready: Vec<_> = self.drives.iter().filter(|d| d.total > 0).collect();
            if let [d] = ready[..] {
                self.target = Some(target_of(d));
            }
        }
    }

    fn clear(&mut self) {
        self.loaded = None;
        self.sel = Selection::default();
        self.rows.clear();
        self.import = None;
        self.confirm = None;
        self.board_forced = false;
    }

    fn start(&mut self, ctx: &egui::Context, writing: bool, work: impl FnOnce(&Progress) -> anyhow::Result<Msg> + Send + 'static) {
        let (tx, rx) = channel();
        let now = Arc::new(Mutex::new((String::new(), -1.0)));
        let (n, c) = (now.clone(), ctx.clone());
        let progress = Progress::new(move |t, f| {
            *n.lock().unwrap() = (t, f);
            c.request_repaint();
        });
        let (p, c) = (progress.clone(), ctx.clone());
        std::thread::spawn(move || {
            let m = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&p)))
                .unwrap_or_else(|_| Err(anyhow::anyhow!(tr!("Vnitřní chyba aplikace.", "Internal application error."))));
            let _ = tx.send(m.unwrap_or_else(|e| Msg::Error(format!("{e:#}"))));
            c.request_repaint();
        });
        self.error = None;
        self.job = Some(Job { rx, progress, now, writing });
    }

    fn analyze(&mut self, ctx: &egui::Context) {
        let Some(t) = self.target.clone() else { return };
        let (data, dirs, forced, chosen) = (self.data.clone(), self.settings.rom_dirs.clone(), self.board_forced, self.board);
        let dirs = with_free(&data, dirs);
        self.start(ctx, false, move |p| {
            let cfg = Config::load(&data)?;
            let raw = card::read(&t.root, None, p)?;
            let board = if forced { chosen } else { raw.board.unwrap_or(chosen) };
            let hub = Hub::new(&data)?;
            let cat = catalog::build(&cfg, &hub, board, p)?;
            let card = card::compare(raw, &cat);
            let lib = Library::scan(&dirs, Some(&card), &data.join("cache").join("archivy"), &Library::wanted(&cat), p)?;
            let states = games::evaluate(&cat, Some(&card), &lib, p)?;
            Ok(Msg::Loaded(Box::new(Loaded { cfg, cat: Arc::new(cat), card: Arc::new(card), lib: Arc::new(lib), states: Arc::new(states) })))
        });
    }

    fn rescan_games(&mut self, ctx: &egui::Context) {
        self.save();
        let Some(l) = &self.loaded else { return };
        let (cfg, cat, card, dirs, data) = (l.cfg.clone(), l.cat.clone(), l.card.clone(), with_free(&self.data, self.settings.rom_dirs.clone()), self.data.clone());
        self.start(ctx, false, move |p| {
            let lib = Library::scan(&dirs, Some(&card), &data.join("cache").join("archivy"), &Library::wanted(&cat), p)?;
            let states = games::evaluate(&cat, Some(&card), &lib, p)?;
            Ok(Msg::Loaded(Box::new(Loaded { cfg, cat, card, lib: Arc::new(lib), states: Arc::new(states) })))
        });
    }

    fn receive(&mut self, ctx: &egui::Context) {
        let Some(m) = self.job.as_ref().and_then(|j| j.rx.try_recv().ok()) else { return };
        let cancelled = self.job.take().unwrap().progress.check().is_err();
        match m {
            Msg::Loaded(l) => {
                self.forget_contents();
                let same = self.loaded.as_ref().is_some_and(|o| Arc::ptr_eq(&o.cat, &l.cat) && Arc::ptr_eq(&o.card, &l.card));
                self.board = l.cat.board;
                if !same {
                    self.fresh = self.seen.update(&l.cat);
                }
                self.loaded = Some(*l);
                self.gone = None;
                self.arrived.clear();
                if same {
                    self.sel.games.clear();
                } else {
                    self.preselect();
                    if self.tab == Tab::Overview && self.loaded.as_ref().is_some_and(|l| !l.card.cores.is_empty()) {
                        self.tab = Tab::Todo;
                    }
                }
            }
            Msg::Checked(l, f) => { self.forget_contents(); self.after_check(*l, f) }
            Msg::Contents(c) => self.contents = Some(c),
            Msg::Removed(l, r) => {
                self.forget_contents();
                self.after_check(*l, None);
                let keys = std::mem::take(&mut self.forget_keys);
                // Co se nesmazalo celé, zůstává v nabídce.
                if r.errors.is_empty() && !r.cancelled && !keys.is_empty() {
                    self.settings.ignored.extend(keys);
                    self.save();
                }
                self.drop_ignored();
                self.gone = None;
                self.refresh_missing();
                let mut t = vec![tr!("Smazané soubory: {}, uvolněno {}.", "Files deleted: {}, {} freed.", r.files, human_size(r.bytes))];
                if r.cancelled { t.push(tr!("Mazání bylo přerušeno, zbytek na kartě zůstal.", "Deleting was interrupted, the rest stayed on the card.")); }
                if !r.errors.is_empty() { t.push(tr!("Nepovedlo se: {}.", "Failed: {}.", r.errors.join("; "))); }
                self.removed = Some((if r.errors.is_empty() && !r.cancelled { GOOD } else { WARN }, t.join(" "), r.backup));
            }
            Msg::Done(r) => {
                self.report = Some(*r);
                self.tab = Tab::Report;
                self.import = None;
                self.analyze(ctx);
            }
            Msg::Import(i) => {
                self.sel.copies = i.copies();
                self.import = Some(i);
            }
            Msg::Error(e) => self.error = (!cancelled).then_some(e),
        }
    }

    /// Prázdná karta: všechno podstatné. Používaná karta: jen aktualizace toho, co na ní je.
    fn preselect(&mut self) {
        self.set_rows();
        let Some(l) = &self.loaded else { return };
        let (cat, card) = (&l.cat, &l.card);
        let fresh = card.cores.is_empty();
        let mut s = Selection { menu: card.menu_ok != Some(true) && (fresh || card.menu_ok.is_some()), ini: fresh.then_some(false), ..Default::default() };
        s.cores = (0..self.rows.len()).filter(|i| self.rows[*i] == RowState::Update || (fresh && !cat.cores[*i].variant)).collect();
        if let Some(f) = &cat.firmware {
            let older = matches!(card.firmware, Some(Some(v)) if v < f.version);
            if (fresh || older) && firmware_safe(l) {
                s.firmware = FirmwareChoice::Latest;
            }
        }
        if fresh {
            s.games = l.states.iter().enumerate().filter(|(i, x)| matches!(x, GameState::Ready(_)) && !cat.games[*i].alternative).map(|x| x.0).collect();
        }
        s.copies = self.import.as_ref().map(|i| i.copies()).unwrap_or_default();
        self.sel = s;
        self.drop_ignored();
    }

    fn set_rows(&mut self) {
        let Some(l) = &self.loaded else { return };
        let (cat, card) = (&l.cat, &l.card);
        self.rows = (0..cat.cores.len()).map(|i| {
            let mut st = RowState::New;
            for x in card.cores.iter().filter(|x| x.core == Some(i)) {
                if x.status != Status::Current {
                    return RowState::Update;
                }
                st = RowState::Current;
            }
            st
        }).collect();
        self.unpacked = card.cores.iter().filter(|x| x.core.is_none()).count();
    }

    /// Znovu projde kartu a složky se hrami, bez internetu. Nezměněná jádra se podruhé nečtou.
    /// `file` říká, co se má předtím dodat na kartu.
    fn check(&mut self, ctx: &egui::Context, what: Check, file: Supply) {
        if self.job.is_some() { return }
        let Some(l) = &self.loaded else { return };
        let (cfg, cat, card, mut dirs, data) = (l.cfg.clone(), l.cat.clone(), l.card.clone(), self.settings.rom_dirs.clone(), self.data.clone());
        self.checking = Some(what);
        self.checked = None;
        self.start(ctx, !matches!(file, Supply::Nothing | Supply::Free(_) | Supply::Content), move |p| {
            let root = card.raw.root.clone();
            let tmp = data.join("cache").join("dodat");
            let put = |from: &std::path::Path, r: &config::Requirement| {
                let done = supply::prepare(from, r, &tmp, win::free_space(&root).1, p).and_then(|f| supply::store(&data, &root, r, &f, p));
                let _ = std::fs::remove_dir_all(&tmp);
                done
            };
            let mut found = None;
            let content = matches!(file, Supply::Content);
            match file {
                Supply::Nothing | Supply::Content => {}
                Supply::File(from, r) => put(&from, &r)?,
                Supply::Web(r) => put(&supply::download(&Hub::new(&data)?, &r, p)?, &r)?,
                Supply::Free(page) => supply::free_game(&page, &data.join("volne-hry"), p)?,
                Supply::Folder(dir, want) => {
                    let files = supply::list(&dir, p)?;
                    let mut f = Found { dir: dir.clone(), copied: vec![], failed: vec![], looked: None };
                    for r in &want {
                        p.check()?;
                        let Some(from) = supply::find(&files, r) else { continue };
                        match put(&from, r) {
                            Ok(()) => f.copied.push(r.file.clone()),
                            Err(e) => { p.check()?; f.failed.push(format!("{}: {e:#}", r.file)) }
                        }
                    }
                    if !dirs.contains(&dir) { dirs.push(dir); }
                    found = Some(f);
                }
            }
            let card = card::compare(card::read(&root, Some(&card.raw), p)?, &cat);
            let dirs = with_free(&data, dirs);
            let store = data.join("cache").join("archivy");
            let mut lib = Library::scan(&dirs, Some(&card), &store, &Library::wanted(&cat), p)?;
            let mut states = games::evaluate(&cat, Some(&card), &lib, p)?;
            if content {
                let looked = games::by_content(&cat, &states, &mut lib, &dirs, &store, p)?;
                states = games::evaluate(&cat, Some(&card), &lib, p)?;
                found = Some(Found { dir: PathBuf::new(), copied: vec![], failed: vec![], looked: Some(looked) });
            }
            Ok(Msg::Checked(Box::new(Loaded { cfg, cat, card: Arc::new(card), lib: Arc::new(lib), states: Arc::new(states) }), found))
        });
    }

    fn act(&mut self, ctx: &egui::Context, a: Act) {
        let Some(g) = self.gone.as_ref().map(|g| g.2.clone()) else { return };
        let root = self.loaded.as_ref().map(|l| l.card.raw.root.clone()).unwrap_or_default();
        let (k, from) = match a {
            Act::Check(c) => return self.check(ctx, c, Supply::Nothing),
            Act::Folder => {
                let Some(d) = rfd::FileDialog::new().pick_folder() else { return };
                let want = g.system.iter().map(|x| x.1.clone()).collect();
                return self.check(ctx, Check::Folder, Supply::Folder(d, want));
            }
            Act::Content => {
                if with_free(&self.data, self.settings.rom_dirs.clone()).is_empty() {
                    self.checked = Some((WARN, tr!("Nejdřív přidej složku se svými archivy: klikni na „Přidat složku…“ na stránce Arkádové hry.", "First add the folder with your archives: click “Add folder…” on the Arcade games page.")));
                    return;
                }
                return self.check(ctx, Check::Content, Supply::Content);
            }
            Act::Detail(k) => { self.checked = None; self.agreed = false; self.detail = g.zips.get(k).cloned(); return }
            Act::Unpack(k) => (k, g.system.get(k).and_then(|x| g.packed.get(&x.1.file)).map(|z| root.join(z))),
            Act::Download(k) => (k, None),
            Act::Choose(k) => {
                let Some(f) = rfd::FileDialog::new().pick_file() else { return };
                (k, Some(f))
            }
        };
        let Some((_, r)) = g.system.get(k) else { return };
        let file = match from { Some(f) => Supply::File(f, r.clone()), None => Supply::Web(r.clone()) };
        self.check(ctx, Check::Bios(r.file.clone()), file);
    }

    fn after_check(&mut self, l: Loaded, found: Option<Found>) {
        let before = std::mem::take(&mut self.rows);
        // Hry, které ještě před kontrolou nešly složit.
        let arrived: Vec<usize> = self.loaded.as_ref().map_or(vec![], |o| (0..l.states.len()).filter(|i| buildable(&l.states[*i]) && matches!(o.states[*i], GameState::Missing { .. })
            && (self.alternatives || !l.cat.games[*i].alternative) && !self.settings.ignored.contains(&missing::game_key(&l.cat.games[*i].file))).collect());
        self.loaded = Some(l);
        self.gone = None;
        self.set_rows();
        let l = self.loaded.as_ref().unwrap();
        // Výběr zůstává, vypadne z něj jen to, co se mezitím vyřešilo nebo už nejde složit.
        let rows = &self.rows;
        self.sel.cores.retain(|i| rows.get(*i) != Some(&RowState::Current) || before.get(*i) == Some(&RowState::Current));
        self.sel.games.retain(|i| !matches!(l.states[*i], GameState::Missing { .. }));
        if l.card.menu_ok == Some(true) { self.sel.menu = false; }
        if self.sel.firmware == FirmwareChoice::Latest && l.cat.firmware.as_ref().is_some_and(|f| l.card.raw.shas.get("firmware.upg") == Some(&f.blob.sha)) {
            self.sel.firmware = FirmwareChoice::None;
        }
        // Nové hry rovnou vybrat a nechat na očích i v části Sehnat.
        self.sel.games.extend(&arrived);
        self.arrived.extend(&arrived);
        if let Some(f) = &found {
            // Složka bez užitku se mezi trvalé nepřidá.
            if f.looked.is_none() && !arrived.is_empty() && !self.settings.rom_dirs.contains(&f.dir) {
                self.settings.rom_dirs.push(f.dir.clone());
                self.save();
            }
        }
        self.refresh_missing();
        let (Some(l), Some(g), Some(what)) = (&self.loaded, &self.gone, self.checking.take()) else { return };
        let m = &g.2;
        self.checked = Some(match what {
            Check::Content => {
                let Some(k) = found.and_then(|f| f.looked) else { return };
                let n = arrived.len();
                let mut t = vec![tr!("Prohledané archivy: {}.", "Archives searched: {}.", k.archives)];
                t.push(if n > 0 { tr!("Nalezeno a vybráno her: {n}. Teď klikni na „Zapsat na kartu…“.", "Games found and selected: {n}. Now click “Write to card…”.") }
                    else if k.games == 0 { tr!("Žádná z chybějících her v nich není.", "None of the missing games are inside.") } else { String::new() });
                if k.games > n { t.push(tr!("Nalezly se i alternativní verze nebo hry z Nechci: {}. Ty se samy nevybírají.", "Alternative versions or not wanted games were found too: {}. These are not selected automatically.", k.games - n)); }
                if !k.failed.is_empty() { t.push(tr!("Nepovedlo se přečíst: {}.", "Could not read: {}.", k.failed.join("; "))); }
                t.retain(|x| !x.is_empty());
                (if n > 0 { GOOD } else { WARN }, t.join(" "))
            }
            Check::Folder => {
                let Some(f) = found else { return };
                let n = arrived.len();
                let mut t = Vec::new();
                if !f.copied.is_empty() { t.push(tr!("Na kartu zkopírováno: {}.", "Copied to the card: {}.", f.copied.join(", "))); }
                if n > 0 { t.push(tr!("Připraveno a vybráno her: {n}. Teď klikni na „Zapsat na kartu…“.", "Games ready and selected: {n}. Now click “Write to card…”.")); }
                if !f.failed.is_empty() { t.push(tr!("Nepovedlo se: {}.", "Failed: {}.", f.failed.join("; "))); }
                if t.is_empty() { t.push(tr!("Ve složce {} není nic z toho, co chybí.", "The folder {} has nothing that is missing.", f.dir.display())); }
                (if f.failed.is_empty() && (n > 0 || !f.copied.is_empty()) { GOOD } else { WARN }, t.join(" "))
            }
            Check::Bios(f) => {
                if !m.system.iter().any(|x| x.1.file == f) {
                    (GOOD, tr!("{f} je na kartě, hotovo.", "{f} is on the card, done."))
                } else if let Some(z) = m.packed.get(&f) {
                    (WARN, tr!("{f} je na kartě zabalený v {z}. Klikni na Rozbalit.", "{f} is on the card inside {z}. Click Unpack."))
                } else {
                    (WARN, tr!("{f} na kartě pořád není. Patří sem: {}", "{f} is still not on the card. It belongs here: {}", l.card.raw.root.join(&f).display()))
                }
            }
            Check::Game(files) => {
                // Jeden řádek může být víc her a každá může potřebovat ještě jiný zip.
                let title = |f: &String| l.cat.games.iter().find(|g| g.file == *f).map_or(f.clone(), |g| g.mra.title(&g.file));
                let t = files.first().map(title).unwrap_or_default();
                let left: Vec<(&games::Need, Vec<&String>)> = m.zips.iter().map(|n| (n, n.files.iter().filter(|f| files.contains(f)).collect::<Vec<_>>())).filter(|x| !x.1.is_empty()).collect();
                let able: Vec<usize> = (0..l.states.len()).filter(|i| files.contains(&l.cat.games[*i].file) && buildable(&l.states[*i])).collect();
                let more = arrived.iter().filter(|i| !able.contains(i)).count();
                match left.first() {
                None => {
                    self.detail = None;
                    let mut s = if able.is_empty() { tr!("{t} je na kartě, hotovo.", "{t} is on the card, done.") }
                        else { tr!("{t}: máš všechno, je vybraná k zápisu. Klikni na „Zapsat na kartu…“.", "{t}: you have everything and it is selected. Click “Write to card…”.") };
                    if let Some(w) = able.first().and_then(|i| { let g = &l.cat.games[*i]; let set = games::Reader::default().set(&l.lib, g); games::other_version(g.mra.main_rom(&set)?, &set) }) { s += " "; s += &tr!("Pozor: {w}", "Note: {w}"); }
                    if more > 0 { s += " "; s += &tr!("Našly se i další hry: {more}.", "Other games found too: {more}."); }
                    (GOOD, s)
                }
                Some(_) if !able.is_empty() => {
                    let have: Vec<String> = able.iter().map(|i| title(&l.cat.games[*i].file)).collect();
                    let rest: Vec<String> = left.iter().map(|(n, f)| format!("{} ({})", f.iter().map(|f| title(f)).collect::<Vec<_>>().join(", "), n.zip)).collect();
                    self.detail = None;
                    (GOOD, tr!("Vybráno k zápisu: {}. Ještě chybí: {}.", "Selected for writing: {}. Still missing: {}.", have.join(", "), rest.join("; ")))
                }
                Some((n, _)) => {
                    let n = *n;
                    if self.detail.is_some() { self.detail = Some(n.clone()); }
                    let z = &n.zip;
                    (WARN, if l.lib.fakes.contains(&z.to_lowercase()) {
                        tr!("{t}: {z} se jen jmenuje zip, hra v něm není. Nejspíš se nepovedlo stažení.", "{t}: {z} is only named zip, there is no game inside. The download probably failed.")
                    } else if n.have {
                        tr!("{t}: {z} máš, ale pořád v něm chybí soubory ({}). Nejspíš je z jiné verze MAME.", "{t}: you have {z}, but it still lacks files ({}). It is probably from a different MAME version.", n.parts.len())
                    } else if self.settings.rom_dirs.is_empty() {
                        tr!("{t}: {z} na kartě není. Pokud ho máš v počítači, klikni na „Vybrat složku…“.", "{t}: {z} is not on the card. If you have it on this computer, click “Choose a folder…”.")
                    } else {
                        tr!("{t}: {z} není na kartě ani v tvých složkách ({}).", "{t}: {z} is neither on the card nor in your folders ({}).", self.settings.rom_dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(", "))
                    })
                }
                }
            }
        });
    }

    fn checked_notice(&self, ui: &mut egui::Ui) {
        if let Some((c, t)) = &self.checked { self.notice(ui, *c, t.clone()); }
    }

    fn write(&mut self, ctx: &egui::Context, pl: Plan) {
        let Some(l) = &self.loaded else { return };
        let (cat, card, lib, data) = (l.cat.clone(), l.card.clone(), l.lib.clone(), self.data.clone());
        self.start(ctx, true, move |p| {
            let hub = Hub::new(&data)?;
            Ok(Msg::Done(Box::new(plan::execute(&data, &hub, &cat, &card, &lib, &pl, p)?)))
        });
    }

    fn top(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top").frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(18, 12))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if has_icons() {
                    ui.label(RichText::new(ico::CARD).font(icon_font(22.0)).color(ACCENT));
                }
                ui.label(bold("SiDi CardKit", 20.0));
                ui.add_space(14.0);
                let busy = self.job.is_some();
                ui.add_enabled_ui(!busy, |ui| {
                    let text = self.target.as_ref().map(|t| t.label.clone()).unwrap_or_else(|| tr!("Vyber kartu", "Choose a card"));
                    let mut pick = None;
                    egui::ComboBox::from_id_salt("target").selected_text(text).width(270.0).truncate().show_ui(ui, |ui| {
                        for d in &self.drives {
                            let t = target_of(d);
                            if ui.selectable_label(self.target.as_ref() == Some(&t), &t.label).clicked() {
                                pick = Some(t);
                            }
                        }
                        if self.drives.is_empty() {
                            ui.label(dim(tr!("Není připojená žádná karta", "No card is connected")));
                        }
                        ui.separator();
                        if ui.selectable_label(false, tr!("Použít složku v počítači…", "Use a folder on this computer…")).clicked() {
                            if let Some(f) = rfd::FileDialog::new().pick_folder() {
                                // Kořen pevného disku by zaneřádil systém, složka stačí.
                                if f.parent().is_none() && !win::is_removable(&f) {
                                    self.error = Some(tr!("Vyber složku, ne celý pevný disk.", "Choose a folder, not a whole hard drive."));
                                } else {
                                    pick = Some(Target { label: f.display().to_string(), root: f, letter: None });
                                }
                            }
                        }
                    });
                    if pick.is_some() && pick != self.target {
                        self.target = pick;
                        self.report = None;
                        self.clear();
                    }
                    for b in [Board::SiDi, Board::SiDi128] {
                        if ui.selectable_label(self.board == b, bold(b.name(), 14.5)).clicked() && self.board != b {
                            self.board = b;
                            self.settings.board128 = b == Board::SiDi128;
                            self.save();
                            let again = self.loaded.is_some();
                            self.board_forced = true;
                            if again {
                                self.analyze(ctx);
                            }
                        }
                    }
                    let label = if self.loaded.is_some() { tr!("Načíst znovu", "Reload") } else { tr!("Načíst kartu", "Read card") };
                    if ui.add_enabled(self.target.is_some(), egui::Button::new(with_icon(ico::RELOAD, &label, 14.5, TEXT))).clicked() {
                        self.analyze(ctx);
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    for (cz, t) in [(false, "EN"), (true, "CZ")] {
                        if ui.selectable_label(cardkit::is_czech() == cz, t).clicked() {
                            cardkit::set_czech(cz);
                            self.settings.czech = Some(cz);
                            self.save();
                            // Uložené texty v původním jazyce se sestaví znovu.
                            if let Some(d) = self.target.as_ref().and_then(|t| self.drives.iter().find(|d| Some(d.letter) == t.letter)) { self.target = Some(target_of(d)); }
                            self.gone = None;
                            self.refresh_missing();
                        }
                    }
                });
            });
        });
    }

    fn side(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("side").resizable(false).exact_width(214.0).frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(12, 14))).show(ctx, |ui| {
            let todo = self.todo().iter().filter(|t| t.part < 4).count();
            let mut tabs = vec![
                (Tab::Overview, ico::HOME, tr!("Přehled", "Overview"), 0),
                (Tab::Todo, ico::TODO, tr!("Co řešit", "To do"), todo),
                (Tab::Cores, ico::CORE, tr!("Jádra", "Cores"), 0),
                (Tab::Arcade, ico::GAME, tr!("Arkádové hry", "Arcade games"), 0),
                (Tab::Files, ico::FOLDER, tr!("Ostatní hry", "Other games"), self.sel.copies.len().min(self.import.as_ref().map_or(0, |i| i.selected()))),
                (Tab::Remove, ico::TRASH, tr!("Smazat z karty", "Delete from card"), self.picked.len()),
            ];
            if self.report.is_some() {
                tabs.push((Tab::Report, ico::DONE, tr!("Poslední zápis", "Last write"), 0));
            }
            for (t, sign, name, n) in tabs {
                // Podrobný soupis je podstránka, otevírá se z Co řešit.
                let on = self.tab == t || (t == Tab::Todo && self.tab == Tab::Missing);
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click());
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                if on || resp.hovered() {
                    ui.painter().rect_filled(r, CornerRadius::same(10), if on { ACCENT.gamma_multiply(0.13) } else { CARD.gamma_multiply(0.6) });
                }
                let font = if on { FontId::new(15.0, egui::FontFamily::Name("bold".into())) } else { FontId::proportional(15.0) };
                let mut x = 14.0;
                if has_icons() {
                    ui.painter().text(r.left_center() + vec2(x, 0.0), egui::Align2::LEFT_CENTER, sign, icon_font(16.0), if on { ACCENT } else { DIM });
                    x += 28.0;
                }
                ui.painter().text(r.left_center() + vec2(x, 0.0), egui::Align2::LEFT_CENTER, &name, font, if on { TEXT } else { DIM });
                if n > 0 {
                    ui.painter().text(r.right_center() - vec2(12.0, 0.0), egui::Align2::RIGHT_CENTER, n.to_string(), FontId::proportional(13.0), if on { ACCENT } else { DIM });
                }
                resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, on, &name));
                if resp.clicked() {
                    self.checked = None;
                    self.tab = t;
                    self.search.clear();
                }
            }
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                ui.label(dim(format!("v{} · by WMS", env!("CARGO_PKG_VERSION"))).small());
                if ui.link(with_icon(ico::COFFEE, &tr!("Kup mi kafe", "Buy me a coffee"), 14.5, WARN)).on_hover_text(tr!("Aplikace je zdarma. Když ti pomohla, můžeš autorovi koupit kafe. Otevře stránku Ko-fi.", "The app is free. If it helped you, you can buy the author a coffee. Opens the Ko-fi page.")).clicked() {
                    win::open(COFFEE);
                }
                if ui.link(with_icon(ico::SETUP, &tr!("Upravit zdroje", "Edit sources"), 14.5, ACCENT)).on_hover_text(tr!("Založí a ukáže sources.json, kde jsou adresy repozitářů a pravidla umístění.", "Creates and shows sources.json with repository addresses and placement rules.")).clicked() {
                    let f = config::config_path(&self.data);
                    let _ = std::fs::create_dir_all(&self.data);
                    if !f.exists() {
                        let _ = std::fs::write(&f, config::DEFAULT);
                    }
                    win::open(&self.data.to_string_lossy());
                }
            });
        });
    }

    fn plan(&self) -> Option<Plan> {
        let l = self.loaded.as_ref()?;
        Some(plan::make(&l.cfg, &l.cat, &l.card, &l.states, &self.sel))
    }

    fn bottom(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("bottom").frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(18, 12))).show(ctx, |ui| {
            if let Some(j) = &self.job {
                let (text, f) = j.now.lock().unwrap().clone();
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(tr!("Zrušit", "Cancel")).clicked() {
                            j.progress.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        ui.vertical(|ui| {
                            cut(ui, RichText::new(if text.is_empty() { tr!("Připravuju", "Preparing") } else { text }));
                            let bar = egui::ProgressBar::new(if f < 0.0 { 1.0 } else { f.clamp(0.0, 1.0) }).desired_height(8.0).fill(if f < 0.0 { ACCENT.gamma_multiply(0.45) } else { ACCENT });
                            ui.add(bar.animate(f < 0.0));
                        });
                    });
                });
                if j.writing {
                    ui.label(RichText::new(tr!("Kartu teď nevytahuj.", "Do not remove the card now.")).color(WARN).small());
                }
                return;
            }
            if self.tab == Tab::Remove && self.loaded.is_some() {
                let c = self.contents.as_ref();
                let size: u64 = c.map_or(0, |c| self.picked.iter().filter_map(|i| c.things.get(*i)).map(|t| c.size(t)).sum());
                ui.horizontal(|ui| {
                    ui.label(dim(if self.picked.is_empty() { tr!("Nic není vybráno ke smazání.", "Nothing is selected for deletion.") } else { tr!("Vybráno ke smazání: {} ({})", "Selected for deletion: {} ({})", self.picked.len(), human_size(size)) }));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if danger(ui, tr!("Smazat z karty…", "Delete from card…"), !self.picked.is_empty()) {
                            self.removing = c.map(|c| c.plan(&self.picked));
                        }
                    });
                });
                return;
            }
            ui.horizontal(|ui| {
                let s = &self.sel;
                let mut parts = Vec::new();
                if !s.cores.is_empty() { parts.push(tr!("jádra: {}", "cores: {}", s.cores.len())); }
                if !s.games.is_empty() { parts.push(tr!("arkádové hry: {}", "arcade games: {}", s.games.len())); }
                if !s.copies.is_empty() { parts.push(tr!("ostatní hry: {}", "other games: {}", self.import.as_ref().map_or(0, |i| i.selected()))); }
                if s.firmware != FirmwareChoice::None { parts.push("firmware".into()); }
                if s.menu { parts.push("menu".into()); }
                let text = if self.loaded.is_none() { tr!("Nejdřív načti kartu.", "Read a card first.") }
                    else if parts.is_empty() { tr!("Nic není vybráno.", "Nothing is selected.") }
                    else { tr!("Vybráno: {}", "Selected: {}", parts.join(", ")) };
                ui.label(dim(text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary(ui, tr!("Zapsat na kartu…", "Write to card…"), !parts.is_empty() && self.loaded.is_some()) {
                        self.confirm = self.plan();
                    }
                });
            });
        });
    }

    fn overview(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let Some(l) = &self.loaded else {
            self.welcome(ctx, ui);
            return;
        };
        let (card, cat) = (l.card.clone(), l.cat.clone());
        cut(ui, bold(self.target.as_ref().map(|t| t.label.clone()).unwrap_or_default(), 26.0));
        let used = card.raw.total.saturating_sub(card.raw.free);
        ui.label(dim(tr!("{} · obsazeno {} z {} · volných {}", "{} · {} of {} used · {} free", card.raw.fs, human_size(used), human_size(card.raw.total), human_size(card.raw.free))));
        if card.raw.total > 0 {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
            ui.painter().rect_filled(r, CornerRadius::same(3), CARD);
            let part = egui::Rect::from_min_size(r.min, vec2((r.width() * used as f32 / card.raw.total as f32).max(6.0), 6.0));
            ui.painter().rect_filled(part, CornerRadius::same(3), ACCENT);
        }
        ui.add_space(8.0);
        self.notices(ui);
        let count = |s: RowState| self.rows.iter().zip(&cat.cores).filter(|(r, c)| **r == s && (s != RowState::New || !c.variant)).count();
        let g = |f: &dyn Fn(&GameState) -> bool| l.states.iter().filter(|s| f(s)).count();
        let ready = l.states.iter().zip(&cat.games).filter(|(s, g)| matches!(s, GameState::Ready(_)) && (self.alternatives || !g.alternative)).count();
        let damaged = g(&|s| matches!(s, GameState::Outdated { .. }));
        let stats = [
            (count(RowState::Current), tr!("jader je aktuálních", "cores up to date"), GOOD, Tab::Cores, 0),
            (count(RowState::Update), tr!("jader k aktualizaci", "cores to update"), WARN, Tab::Todo, 1),
            (count(RowState::New), tr!("jader na kartě není", "cores not on the card"), NEW, Tab::Todo, 2),
            (g(&|s| matches!(s, GameState::Installed(_))), tr!("arkádových her na kartě", "arcade games on the card"), GOOD, Tab::Arcade, 3),
            (ready, tr!("her jde přidat", "games can be added"), NEW, Tab::Todo, 2),
            (damaged, tr!("her má jinou ROM, jde obnovit", "games to rebuild (ROM differs)"), if damaged > 0 { WARN } else { GOOD }, Tab::Todo, 1),
        ];
        ui.columns(3, |cols| {
            for (i, (n, text, color, tab, filter)) in stats.into_iter().enumerate() {
                let ui = &mut cols[i % 3];
                let hot = ui.rect_contains_pointer(egui::Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 88.0)));
                let r = boxed(if hot { CARD } else { PANEL }).stroke(Stroke::new(1.0_f32, if hot { color.gamma_multiply(0.6) } else { LINE.gamma_multiply(0.7) })).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(bold(n.to_string(), 30.0).color(if n == 0 { DIM } else { color }));
                    cut(ui, dim(text));
                });
                if r.response.interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.tab = tab;
                    match tab { Tab::Arcade => self.game_filter = filter, Tab::Todo => self.todo_part = filter, _ => {} }
                }
            }
        });
        ui.add_space(4.0);
        self.game_counts(ctx, ui);
        ui.add_space(4.0);
        boxed(PANEL).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(bold(tr!("Firmware a menu", "Firmware and menu"), 17.0));
            if let Some(f) = &cat.firmware {
                let now = match card.firmware {
                    None => tr!("Na kartě žádný soubor s firmwarem není.", "There is no firmware file on the card."),
                    Some(Some(v)) => tr!("Na kartě je soubor s verzí z {}.", "The file on the card is the version from {}.", human_date(v)),
                    Some(None) => tr!("Na kartě je neznámá verze firmwaru.", "The firmware file on the card is an unknown version."),
                };
                ui.label(dim(tr!("{now} Verzi nahranou přímo v desce z karty zjistit nejde, uvidíš ji v menu SiDi (F12).", "{now} The version installed in the board itself cannot be read from the card, see the SiDi menu (F12).")));
                let same = card.raw.shas.get("firmware.upg") == Some(&f.blob.sha);
                ui.radio_value(&mut self.sel.firmware, FirmwareChoice::None, tr!("Firmware na kartě neměnit", "Leave the firmware file alone"));
                let mut t = tr!("Nejnovější firmware z {}", "Latest firmware from {}", human_date(f.version));
                if same { t += &tr!(" (už na kartě je)", " (already on the card)"); }
                ui.radio_value(&mut self.sel.firmware, FirmwareChoice::Latest, t);
                if let Some((v, _)) = &f.step {
                    ui.radio_value(&mut self.sel.firmware, FirmwareChoice::Step, tr!("Mezikrok z {}", "Intermediate version from {}", human_date(*v)))
                        .on_hover_text(tr!("Povinný, když má deska firmware starší než tahle verze. Přímý přechod na nejnovější ji může vyřadit z provozu.", "Required when the board runs firmware older than this. Going straight to the latest one may brick it."));
                    if self.sel.firmware != FirmwareChoice::Step {
                        ui.label(RichText::new(tr!("Máš v desce firmware starší než {}? Pak zvol nejdřív mezikrok, jinak se deska může poškodit.", "Does your board run firmware older than {}? Then choose the intermediate version first, otherwise the board may be bricked.", human_date(*v))).color(WARN));
                    }
                }
                if self.sel.firmware != FirmwareChoice::None {
                    ui.label(dim(tr!("Na kartu se uloží jako firmware.upg. Nahrání do desky pak potvrdíš v menu SiDi.", "It is stored as firmware.upg. You then confirm the upgrade in the SiDi menu.")));
                }
            }
            ui.add_space(4.0);
            match card.menu_ok {
                Some(true) => { ui.label(RichText::new(tr!("Menu je aktuální.", "The menu is up to date.")).color(GOOD)); }
                x => {
                    let t = if x.is_none() { tr!("Přidat startovací menu", "Add the startup menu") } else { tr!("Nahradit startovací jádro nejnovějším menu", "Replace the startup core with the latest menu") };
                    ui.checkbox(&mut self.sel.menu, t);
                }
            }
            if !card.raw.files.contains_key("mist.ini") {
                ui.horizontal(|ui| {
                    ui.label(tr!("Nastavení obrazu (mist.ini):", "Video setup (mist.ini):"));
                    ui.radio_value(&mut self.sel.ini, Some(false), tr!("monitor VGA/HDMI", "VGA/HDMI monitor"));
                    ui.radio_value(&mut self.sel.ini, Some(true), tr!("televize přes SCART (15 kHz)", "TV over SCART (15 kHz)"));
                    ui.radio_value(&mut self.sel.ini, None, tr!("nezakládat", "do not create"));
                });
            }
        });
        if self.unpacked > 0 {
            ui.label(dim(tr!("Souborů, které aplikace nezná a nechá být: {}", "Files the app does not know and will leave alone: {}", self.unpacked)));
        }
        for t in &cat.info {
            ui.label(dim(t.to_string()));
        }
    }

    /// Upozornění, která platí pro celou kartu.
    fn notices(&self, ui: &mut egui::Ui) {
        let Some(l) = &self.loaded else { return };
        let (card, cat) = (&l.card, &l.cat);
        let fs = card.raw.fs.to_uppercase();
        if self.target.as_ref().is_some_and(|t| t.letter.is_some()) && !fs.contains("FAT") {
            self.notice(ui, WARN, tr!("Karta má systém souborů {}. SiDi čte jen FAT32 a exFAT, kartu je potřeba přeformátovat.", "The card uses {}. SiDi reads only FAT32 and exFAT, the card has to be reformatted.", card.raw.fs));
        }
        if card.raw.board.is_some_and(|b| b != cat.board) {
            self.notice(ui, WARN, tr!("Karta vypadá, že je připravená pro {}, ale vybraná je deska {}.", "The card seems to be prepared for {}, but {} is selected.", card.raw.board.unwrap().name(), cat.board.name()));
        }
        for n in &cat.notes {
            self.notice(ui, WARN, n.to_string());
        }
        if !self.fresh.is_empty() {
            let mut n: Vec<_> = self.fresh.iter().map(|i| cat.cores[*i].title.as_str()).collect();
            n.sort();
            self.notice(ui, ACCENT, tr!("Nová jádra od posledního načtení: {}", "New cores since the last reading: {}", n.join(", ")));
        }
        if !card.raw.hidden_dirs.is_empty() {
            self.notice(ui, NEW, tr!("Složky {} nemají systémový atribut, takže je menu SiDi neukáže. Při zápisu se doplní.", "Folders {} lack the system attribute, so the SiDi menu does not show them. Writing will fix it.", card.raw.hidden_dirs.join(", ")));
        }
    }

    /// Všechno, co na kartě není v pořádku nebo na ní chybí.
    fn todo(&self) -> Vec<Todo> {
        let Some(l) = &self.loaded else { return vec![] };
        let (cat, card) = (&l.cat, &l.card);
        let mut v = Vec::new();
        let mut add = |item, part, kind: String, name: String, info: String, keys: Vec<String>| v.push(Todo { item, part, kind, name, info, keys, free: match item { Item::Bios(k) => self.gone.as_ref().map(|g| g.2.system[k].1.free), Item::Zip(k) => self.gone.as_ref().map(|g| g.2.zips[k].link.is_some()), _ => None } });
        let ignored = &self.settings.ignored;
        let core = || tr!("jádro", "core");
        let game = || tr!("hra", "game");
        if let Some(f) = &cat.firmware {
            let same = card.raw.shas.get("firmware.upg") == Some(&f.blob.sha);
            let to = human_date(f.version);
            match card.firmware {
                None => add(Item::Firmware, 2, "firmware".into(), "firmware.upg".into(), tr!("na kartě není, nejnovější je z {to}", "not on the card, the latest is from {to}"), vec![]),
                Some(Some(x)) if x < f.version => add(Item::Firmware, 1, "firmware".into(), "firmware.upg".into(), format!("{} → {to}", human_date(x)), vec![]),
                Some(None) if !same => add(Item::Firmware, 1, "firmware".into(), "firmware.upg".into(), tr!("neznámá verze, nejnovější je z {to}", "unknown version, the latest is from {to}"), vec![]),
                _ => {}
            }
        }
        match card.menu_ok {
            Some(false) => add(Item::Menu, 1, "menu".into(), tr!("Startovací menu", "Startup menu"), tr!("na kartě je jiné než nejnovější", "the card has a different one than the latest"), vec![]),
            None => add(Item::Menu, 2, "menu".into(), tr!("Startovací menu", "Startup menu"), tr!("na kartě není", "not on the card"), vec![]),
            _ => {}
        }
        for (i, c) in cat.cores.iter().enumerate() {
            match self.rows.get(i) {
                Some(RowState::Update) => {
                    let from = card.cores.iter().filter(|x| x.core == Some(i)).find_map(|x| match x.status { Status::Older(Some(d)) => Some(d), _ => None });
                    let info = match (from, c.date) {
                        (Some(a), Some(b)) => format!("{} → {}", human_date(a), human_date(b)),
                        (_, Some(b)) => tr!("nejnovější je z {}", "the latest is from {}", human_date(b)),
                        _ => tr!("na kartě je jiná verze", "the card has a different version"),
                    };
                    add(Item::Core(i), 1, core(), c.title.clone(), info, vec![]);
                }
                Some(RowState::New) if !c.variant && !ignored.contains(&missing::core_key(c)) => {
                    let info = if self.fresh.contains(&i) { tr!("nové v repozitáři", "new in the repository") } else { tr!("na kartě není", "not on the card") };
                    add(Item::Core(i), 2, core(), c.title.clone(), info, vec![missing::core_key(c)]);
                }
                _ => {}
            }
        }
        if let Some(g) = &self.gone {
            for (i, f) in g.2.support.iter().filter(|x| self.rows.get(x.0) == Some(&RowState::Current)) {
                add(Item::Core(*i), 2, tr!("soubory", "files"), cat.cores[*i].title.clone(), tr!("k jádru chybí {}", "the core lacks {}", f.join(", ")), vec![missing::files_key(&cat.cores[*i])]);
            }
        }
        for (i, s) in l.states.iter().enumerate() {
            let g = &cat.games[i];
            match s {
                GameState::Outdated { .. } => add(Item::Game(i), 1, game(), g.mra.title(&g.file), tr!("ROM složit znovu, zipy máš", "rebuild the ROM, you have the zips"), vec![]),
                GameState::Ready(_) if (self.alternatives || !g.alternative) && !ignored.contains(&missing::game_key(&g.file)) => add(Item::Game(i), 2, game(), g.mra.title(&g.file), tr!("zipy máš, stačí zapsat", "you have the zips, just write it"), vec![missing::game_key(&g.file)]),
                _ => {}
            }
        }
        if let Some(g) = &self.gone {
            for (k, (c, r)) in g.2.system.iter().enumerate() {
                add(Item::Bios(k), 3, "BIOS".into(), r.file.clone(), match g.2.packed.get(&r.file) { Some(z) => tr!("{}: je v {z}, stačí rozbalit", "{}: inside {z}, just unpack it", c.title), None => format!("{}: {}", c.title, r.what.get()) }, vec![missing::bios_key(&r.file)]);
            }
            for (k, n) in g.2.zips.iter().enumerate() {
                let name = if n.games.len() > 1 { tr!("{} a {} další", "{} and {} more", n.games[0], n.games.len() - 1) } else { n.games[0].clone() };
                let info = if n.broken { tr!("ROM na kartě je neúplná, sežeň {}", "the ROM on the card is incomplete, get {}", n.zip) } else if n.have { tr!("máš jinou verzi {}", "you have another version of {}", n.zip) } else { tr!("sežeň {}", "get {}", n.zip) };
                add(Item::Zip(k), 3, game(), name, info, n.files.iter().map(|f| missing::game_key(f)).collect());
            }
            for h in &g.2.hidden {
                add(Item::Hidden, 4, h.kind.clone(), h.name.clone(), String::new(), vec![h.key.clone()]);
            }
        }
        v.sort_by_key(|t| t.part);
        v
    }

    fn picked(&self, t: Item) -> bool {
        match t {
            Item::Firmware => self.sel.firmware != FirmwareChoice::None,
            Item::Menu => self.sel.menu,
            Item::Core(i) => self.sel.cores.contains(&i),
            Item::Game(i) => self.sel.games.contains(&i),
            _ => false,
        }
    }

    fn pick(&mut self, t: Item, on: bool) {
        match t {
            Item::Firmware => self.sel.firmware = if on { FirmwareChoice::Latest } else { FirmwareChoice::None },
            Item::Menu => self.sel.menu = on,
            Item::Core(i) => { if on { self.sel.cores.insert(i); } else { self.sel.cores.remove(&i); } }
            Item::Game(i) => { if on { self.sel.games.insert(i); } else { self.sel.games.remove(&i); } }
            _ => {}
        }
    }

    fn todo_page(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        title(ui, tr!("Co řešit", "To do"), tr!("Jen to, co na kartě není aktuální nebo chybí. Co je v pořádku, tu není.", "Only what is out of date or missing on the card. Whatever is fine is not listed."));
        self.notices(ui);
        self.checked_notice(ui);
        let all = self.todo();
        let idle = self.job.is_none();
        let gone = self.gone.as_ref().map(|g| g.2.clone());
        let mut act = None;
        let safe = self.loaded.as_ref().is_some_and(firmware_safe);
        ui.horizontal_wrapped(|ui| {
            for (k, t) in [(0, tr!("Vše", "All")), (1, tr!("Aktualizovat", "Update")), (2, tr!("Doplnit", "Add")), (3, tr!("Sehnat", "Get")), (4, tr!("Nechci", "Not wanted"))] {
                let n = all.iter().filter(|t| if k == 0 { t.part < 4 } else { t.part == k }).count();
                if ui.selectable_label(self.todo_part == k, format!("{t}  {n}")).clicked() {
                    self.todo_part = k;
                }
            }
            self.search_box(ui);
            ui.checkbox(&mut self.alternatives, tr!("i alternativní verze", "alternative versions too"));
        });
        ui.add_space(4.0);
        let q = self.search.to_lowercase();
        // V části Sehnat zůstává nahoře i to, k čemu se zipy právě našly.
        let get = self.todo_part == 3;
        let arrived = self.arrived.clone();
        let part = |t: &Todo| if get && matches!(t.item, Item::Game(i) if arrived.contains(&i)) { 5 } else { t.part };
        let shown: Vec<&Todo> = all.iter().filter(|t| (if self.todo_part == 0 { t.part < 4 } else { t.part == self.todo_part || part(t) == 5 })
            && (q.is_empty() || t.name.to_lowercase().contains(&q) || t.info.to_lowercase().contains(&q) || t.free.is_some_and(|f| missing::licence(f).contains(&q)))).collect();
        if shown.is_empty() {
            if q.is_empty() {
                ui.label(bold(if self.todo_part == 4 { tr!("Nic tu není. Sem se přesune, u čeho klikneš na Nechci.", "Nothing here. Items you mark as Not wanted move here.") } else if all.iter().all(|t| t.part == 4) { tr!("Všechno je v pořádku.", "Everything is fine.") } else { tr!("Tady není co řešit.", "Nothing to do here.") }, 18.0).color(GOOD));
            } else {
                ui.label(tr!("Nic takového v seznamu není.", "Nothing like that is in the list."));
            }
            return;
        }
        // Nadpis každé části je taky řádek seznamu, Err nese její číslo.
        let mut lines: Vec<Result<&Todo, usize>> = Vec::new();
        for p in [5, 1, 2, 3, 4] {
            if shown.iter().any(|t| part(t) == p) {
                lines.push(Err(p));
                lines.extend(shown.iter().filter(|t| part(t) == p).map(|t| Ok(*t)));
            }
        }
        let w = list_width(ui);
        let mut export = false;
        // Klíče k přidání (true) nebo odebrání z nechtěných.
        let mut change: Option<(bool, Vec<String>)> = None;
        list(ui, ("todo", self.todo_part), 38.0, lines.len(), |ui, k| match lines[k] {
            Err(p) => {
                let mine: Vec<Item> = shown.iter().filter(|t| part(t) == p && (t.item != Item::Firmware || safe)).map(|t| t.item).collect();
                let (name, about) = match p {
                    1 => (tr!("Aktualizovat", "Update"), tr!("aplikace nahradí starší verze", "the app replaces older versions")),
                    2 => (tr!("Doplnit", "Add"), tr!("aplikace to stáhne nebo složí sama", "the app downloads or builds these itself")),
                    3 => (tr!("Sehnat", "Get"), tr!("musíš dodat ty", "you have to supply these")),
                    5 => (tr!("Připraveno k zápisu", "Ready to write"), tr!("zipy už máš", "you have the zips now")),
                    _ => (tr!("Nechci", "Not wanted"), tr!("aplikace to nenabízí a není to ani v TXT", "the app does not offer these and leaves them out of the TXT")),
                };
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 38.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_size(vec2(ui.available_width(), 38.0));
                    ui.label(bold(name, 17.0));
                    if p != 3 || ui.available_width() > 760.0 { ui.label(dim(about)); }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(16.0);
                        if p == 3 {
                            if button(ui, ico::DOWNLOAD, tr!("Podrobný soupis", "Detailed list")) {
                                self.tab = Tab::Missing;
                                self.search.clear();
                            }
                            if ui.add_enabled_ui(idle, |ui| button(ui, ico::FOLDER, tr!("Vybrat složku…", "Choose a folder…"))).inner {
                                act = Some(Act::Folder);
                            }
                            if ui.add_enabled_ui(idle, |ui| ui.button(with_icon(ico::FIND, &tr!("Hledat podle obsahu", "Search by contents"), 14.5, TEXT))).inner.on_hover_text(tr!("Porovná obsah všech archivů zip, 7z a rar ve tvých složkách s tím, co chybí. Na názvu nezáleží. U velké sbírky to chvíli trvá.", "Compares the contents of all zip, 7z and rar archives in your folders with what is missing. File names do not matter. Takes a while with a large collection.")).clicked() {
                                act = Some(Act::Content);
                            }
                            let done = self.saved.is_some_and(|t| t.elapsed().as_secs() < 3);
                            if button(ui, if done { ico::DONE } else { ico::SAVE }, if done { tr!("Uloženo", "Saved") } else { tr!("Uložit do TXT…", "Save as TXT…") }) {
                                export = true;
                            }
                        } else if p == 4 {
                            if ui.button(tr!("Vrátit vše", "Restore all")).clicked() {
                                change = Some((false, shown.iter().filter(|t| t.part == 4).flat_map(|t| t.keys.clone()).collect()));
                            }
                        } else if !mine.is_empty() {
                            let on = !mine.iter().all(|t| self.picked(*t));
                            if ui.button(if on { tr!("Vybrat vše ({})", "Select all ({})", mine.len()) } else { tr!("Zrušit výběr", "Clear selection") }).clicked() {
                                mine.iter().for_each(|t| self.pick(*t, on));
                            }
                        }
                    });
                });
            }
            Ok(t) => {
                let was = self.picked(t.item);
                let ask = t.item == Item::Firmware && !safe;
                let own = t.part == 3;
                let off = t.part == 4;
                let hit = row(ui, 38.0, was, |ui| {
                    cell(ui, w * if own { 0.27 } else { 0.32 }, |ui| {
                        if !own && !ask && !off {
                            let mut on = was;
                            if ui.checkbox(&mut on, "").changed() {
                                self.pick(t.item, on);
                            }
                        }
                        cut(ui, if off { dim(&t.name) } else { RichText::new(&t.name) });
                    });
                    cell(ui, w * 0.09, |ui| chip(ui, t.kind.clone(), [ACCENT, WARN, NEW, DIM, DIM][t.part]));
                    cell(ui, w * if own { 0.25 } else if ask { 0.4 } else { 0.48 }, |ui| {
                        if let Some(f) = t.free { chip(ui, missing::licence(f), if f { GOOD } else { DIM }); }
                        ui.add(egui::Label::new(dim(&t.info).small()).truncate()); });
                    if own {
                        more(ui, w * 0.12, tr!("Kde to vzít", "Where to get it"));
                        let (label, a) = match (t.item, &gone) {
                            (Item::Bios(k), Some(m)) => {
                                let r = &m.system[k].1;
                                if m.packed.contains_key(&r.file) { (tr!("Rozbalit", "Unpack"), Act::Unpack(k)) }
                                else if r.source.is_some() { (tr!("Stáhnout", "Download"), Act::Download(k)) }
                                else { (tr!("Zkontrolovat", "Check"), Act::Check(Check::Bios(r.file.clone()))) }
                            }
                            (Item::Zip(k), Some(m)) if m.zips[k].link.is_some() => (tr!("Stáhnout", "Download"), Act::Detail(k)),
                            (Item::Zip(k), Some(m)) => (tr!("Zkontrolovat", "Check"), Act::Check(Check::Game(m.zips[k].files.clone()))),
                            _ => return,
                        };
                        cell(ui, w * 0.13, |ui| if small(ui, idle, label, !matches!(a, Act::Check(_))) { act = Some(a) });
                    } else if ask {
                        more(ui, w * 0.14, tr!("Vybrat verzi", "Choose version"));
                    }
                    if !t.keys.is_empty() {
                        cell(ui, w * 0.11, |ui| {
                            let label = if off { tr!("Vrátit", "Restore") } else { tr!("Nechci", "Not wanted") };
                            if small(ui, idle, label, off) { change = Some((!off, t.keys.clone())); }
                        });
                    }
                });
                if hit {
                    match t.item {
                        Item::Zip(k) => { self.checked = None; self.agreed = false; self.detail = self.gone.as_ref().and_then(|g| g.2.zips.get(k).cloned()) }
                        Item::Bios(_) => { self.tab = Tab::Missing; self.part = 1; }
                        Item::Firmware if ask => self.tab = Tab::Overview,
                        Item::Hidden => {}
                        x => self.pick(x, !was),
                    }
                }
            }
        });
        if export {
            self.save_get();
        }
        if let Some((add, keys)) = change {
            self.ignore(add, keys);
        }
        if let Some(a) = act {
            self.act(ctx, a);
        }
    }

    /// Schová položky, které uživatel nechce, nebo je vrátí. Schované se ani nezapíšou.
    fn ignore(&mut self, add: bool, keys: Vec<String>) {
        for k in keys {
            if add { self.settings.ignored.insert(k); } else { self.settings.ignored.remove(&k); }
        }
        self.drop_ignored();
        self.save();
        self.checked = None;
        self.gone = None;
        self.refresh_missing();
    }

    fn drop_ignored(&mut self) {
        let (Some(l), ignored) = (&self.loaded, &self.settings.ignored) else { return };
        if ignored.is_empty() { return }
        let rows = &self.rows;
        self.sel.cores.retain(|i| !ignored.contains(&if rows.get(*i) == Some(&RowState::New) { missing::core_key(&l.cat.cores[*i]) } else { missing::files_key(&l.cat.cores[*i]) }) || rows.get(*i) == Some(&RowState::Update));
        self.sel.games.retain(|i| !matches!(l.states[*i], GameState::Ready(_)) || !ignored.contains(&missing::game_key(&l.cat.games[*i].file)));
    }

    /// Uloží jen to, co si uživatel musí obstarat jinde.
    fn save_get(&mut self) {
        let (Some(l), Some(g)) = (&self.loaded, &self.gone) else { return };
        let text = g.2.text(&l.cat, &self.fresh, true);
        let name = tr!("SiDi - co sehnat.txt", "SiDi - to get.txt");
        let Some(f) = rfd::FileDialog::new().set_file_name(name).add_filter(tr!("Text", "Text"), &["txt"]).save_file() else { return };
        match std::fs::write(&f, text) {
            Ok(()) => self.saved = Some(std::time::Instant::now()),
            Err(e) => self.error = Some(tr!("Seznam nejde uložit: {e}", "Cannot save the list: {e}")),
        }
    }

    fn notice(&self, ui: &mut egui::Ui, color: Color32, text: String) {
        egui::Frame::new().fill(color.gamma_multiply(0.12)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).color(color));
        });
    }

    fn welcome(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.label(bold(tr!("Vytvoř nebo aktualizuj kartu pro SiDi", "Create or update a card for SiDi"), 28.0));
            ui.add_space(4.0);
            ui.allocate_ui(vec2(620.0, 0.0), |ui| {
                ui.label(dim(tr!("Aplikace porovná kartu s nejnovějšími jádry na GitHubu. Prázdnou kartu naplní, používanou jen doplní. Při načítání se na kartu nic nezapisuje.",
                    "The app compares the card with the latest cores on GitHub. An empty card gets filled, a used one only gets updated. Nothing is written while reading.")));
            });
            ui.add_space(20.0);
            let t = self.target.clone();
            if self.job.is_some() {
                return;
            }
            match &t {
                None => { ui.label(tr!("Vlož SD kartu do čtečky, nebo nahoře vyber složku.", "Insert an SD card, or choose a folder above.")); }
                Some(t) => {
                    ui.label(bold(&t.label, 17.0));
                    ui.label(dim(tr!("Deska: {}", "Board: {}", self.board.name())));
                    ui.add_space(8.0);
                    if primary(ui, tr!("Načíst kartu", "Read card"), true) {
                        self.analyze(ctx);
                    }
                }
            }
            // Nenaformátovaná karta se hlásí jako jednotka bez systému souborů.
            for d in self.drives.iter().filter(|d| d.fs.is_empty() || !d.fs.to_uppercase().contains("FAT")) {
                ui.add_space(8.0);
                if ui.link(tr!("Formátovat jednotku {}: ve Windows…", "Format drive {}: in Windows…", d.letter)).on_hover_text(tr!("Otevře okno Windows. Formátování smaže celý obsah karty, zvol exFAT nebo FAT32.", "Opens the Windows dialog. Formatting erases the whole card; choose exFAT or FAT32.")).clicked() {
                    win::format_dialog(d.letter);
                }
            }
        });
    }

    fn search_box(&mut self, ui: &mut egui::Ui) {
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(tr!("Hledat", "Search")).desired_width(200.0).margin(Margin::symmetric(10, 6)));
    }

    fn cores(&mut self, ui: &mut egui::Ui) {
        let Some(l) = &self.loaded else { return };
        let (cat, card) = (l.cat.clone(), l.card.clone());
        title(ui, tr!("Jádra", "Cores"), String::new());
        ui.horizontal_wrapped(|ui| {
            self.search_box(ui);
            let mut groups: Vec<&str> = Vec::new();
            for c in &cat.cores {
                if !groups.contains(&c.group.as_str()) { groups.push(&c.group); }
            }
            let all = tr!("Vše", "All");
            for g in std::iter::once("").chain(groups) {
                let name = if g.is_empty() { all.clone() } else { group_name(g) };
                if ui.selectable_label(self.group == g, name).clicked() {
                    self.group = g.to_string();
                }
            }
        });
        let q = self.search.to_lowercase();
        let shown: Vec<usize> = (0..cat.cores.len()).filter(|i| {
            let c = &cat.cores[*i];
            (self.group.is_empty() || c.group == self.group) && (q.is_empty() || c.title.to_lowercase().contains(&q) || c.stem.contains(&q))
        }).collect();
        ui.horizontal(|ui| {
            ui.label(dim(tr!("Vybrat ze zobrazených:", "Select from the list:")));
            for (t, f) in [(tr!("aktualizace", "updates"), Some(RowState::Update)), (tr!("chybějící", "missing"), Some(RowState::New)), (tr!("nic", "none"), None)] {
                if ui.button(t).clicked() {
                    for i in &shown {
                        match f {
                            None => { self.sel.cores.remove(i); }
                            Some(s) if self.rows[*i] == s && (s != RowState::New || !cat.cores[*i].variant) => { self.sel.cores.insert(*i); }
                            _ => {}
                        }
                    }
                }
            }
        });
        let w = list_width(ui);
        head(ui, w, &[(0.36, tr!("Jádro", "Core")), (0.17, tr!("Stav", "State")), (0.2, tr!("Verze", "Version")), (0.27, tr!("Umístění", "Location"))]);
        list(ui, ("cores", &self.group), 38.0, shown.len(), |ui, k| {
            {
                let i = shown[k];
                let c = &cat.cores[i];
                let mine: Vec<_> = card.cores.iter().filter(|x| x.core == Some(i)).collect();
                let was = self.sel.cores.contains(&i);
                let hit = row(ui, 38.0, was, |ui| {
                    let mut on = was;
                    cell(ui, w * 0.36, |ui| {
                        if ui.checkbox(&mut on, "").changed() {
                            if on { self.sel.cores.insert(i); } else { self.sel.cores.remove(&i); }
                        }
                        if self.fresh.contains(&i) {
                            chip(ui, tr!("nové", "new"), ACCENT);
                        }
                        cut(ui, RichText::new(&c.title));
                    });
                    cell(ui, w * 0.17, |ui| match self.rows[i] {
                        RowState::New => chip(ui, tr!("není na kartě", "not on the card"), NEW),
                        RowState::Current => chip(ui, tr!("aktuální", "up to date"), GOOD),
                        RowState::Update => {
                            let old = mine.iter().any(|x| matches!(x.status, Status::Older(_)));
                            chip(ui, if old { tr!("starší verze", "older version") } else { tr!("jiná verze", "different version") }, WARN)
                        }
                    });
                    cell(ui, w * 0.2, |ui| {
                        let from = mine.iter().find_map(|x| match x.status { Status::Older(Some(d)) => Some(d), _ => None });
                        let t = match (from, c.date) {
                            (Some(a), Some(b)) => format!("{} → {}", human_date(a), human_date(b)),
                            (_, Some(b)) => human_date(b),
                            _ => String::new(),
                        };
                        cut(ui, dim(t));
                    });
                    cell(ui, w * 0.27, |ui| {
                        let t = match &mine[..] {
                            [] => format!("{}/{}", c.dest, c.file),
                            [x] => x.path.clone(),
                            [x, r @ ..] => tr!("{} a {} další", "{} and {} more", x.path, r.len()),
                        };
                        let r = ui.add(egui::Label::new(dim(t).small()).truncate());
                        if mine.len() > 1 {
                            r.on_hover_text(mine.iter().map(|x| x.path.as_str()).collect::<Vec<_>>().join("\n"));
                        }
                    });
                });
                if hit && !self.sel.cores.remove(&i) {
                    self.sel.cores.insert(i);
                }
            }
        });
    }

    fn add_folder(&mut self, ctx: &egui::Context) {
        if let Some(f) = rfd::FileDialog::new().pick_folder() {
            if !self.settings.rom_dirs.contains(&f) {
                self.settings.rom_dirs.push(f);
                self.rescan_games(ctx);
            }
        }
    }

    fn rom_folders(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let (mut changed, mut add) = (false, false);
        ui.horizontal_wrapped(|ui| {
            ui.label(dim(tr!("Složky s tvými ROM (zipy pro MAME):", "Folders with your ROMs (MAME zips):")));
            let mut drop = None;
            for (i, d) in self.settings.rom_dirs.iter().enumerate() {
                if ui.add_enabled(self.job.is_none(), egui::Button::new(format!("{}  ×", d.display()))).on_hover_text(tr!("Odebrat ze seznamu", "Remove from the list")).clicked() {
                    drop = Some(i);
                }
            }
            if let Some(i) = drop {
                self.settings.rom_dirs.remove(i);
                changed = true;
            }
            if ui.add_enabled(self.job.is_none(), egui::Button::new(with_icon(ico::ADD, &tr!("Přidat složku…", "Add folder…"), 14.5, TEXT))).clicked() {
                add = true;
            }
        });
        let bad = self.loaded.as_ref().map(|l| l.lib.problems.clone()).unwrap_or_default();
        if !bad.is_empty() {
            let more = if bad.len() > 3 { tr!(" … a další: {}", " … and {} more", bad.len() - 3) } else { String::new() };
            self.notice(ui, WARN, tr!("Archivy, které nejde přečíst: {}{more}", "Archives that cannot be read: {}{more}", bad[..bad.len().min(3)].join("; ")));
        }
        let (fakes, root) = self.loaded.as_ref().map(|l| (l.lib.fake_files.clone(), l.card.raw.root.clone())).unwrap_or_default();
        if !fakes.is_empty() {
            let dirs: BTreeSet<String> = fakes.iter().filter_map(|f| f.parent()).map(|d| d.display().to_string()).collect();
            let on_card = fakes.iter().any(|f| f.starts_with(&root));
            self.notice(ui, WARN, tr!("Vadné zipy: {}. Není v nich hra, jen chybová stránka webu, která se uložila při nepovedeném stahování. Jsou k ničemu a můžeš je smazat. Leží tady: {}", "Broken zips: {}. There is no game inside, only a website error page saved by a failed download. They are useless and you can delete them. They are here: {}", fakes.len(), dirs.iter().cloned().collect::<Vec<_>>().join(", ")));
            ui.horizontal(|ui| {
                if on_card {
                    if button(ui, ico::TRASH, tr!("Smazat z karty…", "Delete from card…")) {
                        (self.tab, self.kind) = (Tab::Remove, 4);
                        self.search.clear();
                    }
                } else if button(ui, ico::FOLDER, tr!("Otevřít složku", "Open the folder")) {
                    if let Some(d) = dirs.first() { win::open(d); }
                }
                let names: Vec<String> = fakes.iter().filter_map(|f| f.file_name()).map(|n| n.to_string_lossy().to_string()).collect();
                cut(ui, dim(names.join(", ")).small());
            });
        }
        if add {
            self.add_folder(ctx);
        } else if changed {
            self.rescan_games(ctx);
        }
    }

    fn arcade(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        title(ui, tr!("Arkádové hry", "Arcade games"), tr!("Aplikace složí hru ze zipů, které už máš. Prohledává vybrané složky včetně archivů 7z, rar a balíků zipů, a taky zipy ve složkách s jádry na kartě.", "The app builds games from zips you already have. It searches the chosen folders, including 7z and rar archives and packs of zips, and also zips in the core folders on the card."));
        self.rom_folders(ctx, ui);
        let Some(l) = &self.loaded else { return };
        let (cat, lib, cfg, n) = (l.cat.clone(), l.lib.clone(), l.cfg.clone(), l.lib.len());
        let states = l.states.clone();
        let kind = |s: &GameState| match s { GameState::Ready(_) => 1, GameState::Outdated { .. } => 2, GameState::Installed(_) => 3, GameState::Missing { .. } => 4 };
        let vis = |i: usize, a: bool| a || !cat.games[i].alternative;
        ui.horizontal_wrapped(|ui| {
            self.search_box(ui);
            let c = |k: usize| (0..states.len()).filter(|i| (k == 0 || kind(&states[*i]) == k) && vis(*i, self.alternatives)).count();
            for (k, t) in [(0, tr!("Vše", "All")), (1, tr!("Připravené", "Ready")), (2, tr!("K obnovení", "To refresh")), (3, tr!("Na kartě", "On the card")), (4, tr!("Chybí soubory", "Files missing"))] {
                if ui.selectable_label(self.game_filter == k, format!("{t} {}", c(k))).clicked() {
                    self.game_filter = k;
                }
            }
            ui.checkbox(&mut self.alternatives, tr!("i alternativní verze", "alternative versions too"));
        });
        let q = self.search.to_lowercase();
        let shown: Vec<usize> = (0..states.len()).filter(|i| {
            let g = &cat.games[*i];
            vis(*i, self.alternatives) && (self.game_filter == 0 || kind(&states[*i]) == self.game_filter)
                && (q.is_empty() || g.mra.title(&g.file).to_lowercase().contains(&q) || g.mra.setname.as_deref().unwrap_or("").to_lowercase().contains(&q))
        }).collect();
        ui.horizontal(|ui| {
            ui.label(dim(tr!("Nalezených zipů: {n}. Vybrat ze zobrazených:", "Zips found: {n}. Select from the list:")));
            for (t, k) in [(tr!("připravené", "ready"), 1), (tr!("k obnovení", "to refresh"), 2), (tr!("nic", "none"), 0)] {
                if ui.button(t).clicked() {
                    for i in &shown {
                        if k == 0 { self.sel.games.remove(i); } else if kind(&states[*i]) == k { self.sel.games.insert(*i); }
                    }
                }
            }
        });
        let w = list_width(ui);
        if self.game_filter == 2 {
            ui.label(dim(tr!("Tyhle hry na kartě jsou, jen jejich ROM má jinou velikost, než čeká nejnovější popis. Zipy k nim máš, takže nic nesháněj: vyber je, zapiš a aplikace ROM složí znovu. Původní se předtím zálohuje.",
                "These games are on the card, but their ROM size differs from the latest description. You already have the zips, so there is nothing to look for: select them, write, and the app rebuilds the ROM. The original is backed up first.")));
        }
        head(ui, w, &[(0.44, tr!("Hra", "Game")), (0.16, tr!("Stav", "State")), (0.26, tr!("Podrobnosti", "Details"))]);
        list(ui, ("games", self.game_filter), 38.0, shown.len(), |ui, k| {
            let i = shown[k];
            let g = &cat.games[i];
            let was = self.sel.games.contains(&i);
            // Už nainstalovanou hru jde složit znovu, bez podkladů ne.
            let can = !matches!(states[i], GameState::Missing { .. });
            let hit = row(ui, 38.0, was, |ui| {
                cell(ui, w * 0.44, |ui| {
                    let mut on = was;
                    if ui.add_enabled(can, egui::Checkbox::without_text(&mut on)).changed() {
                        if on { self.sel.games.insert(i); } else { self.sel.games.remove(&i); }
                    }
                    cut(ui, RichText::new(g.mra.title(&g.file)));
                });
                cell(ui, w * 0.16, |ui| match &states[i] {
                    GameState::Installed(_) => chip(ui, tr!("na kartě", "on the card"), GOOD),
                    GameState::Ready(_) => chip(ui, tr!("připravená", "ready"), NEW),
                    GameState::Outdated { .. } => chip(ui, tr!("k obnovení", "to refresh"), WARN),
                    GameState::Missing { .. } => chip(ui, tr!("chybí soubory", "files missing"), WARN),
                });
                cell(ui, w * if can { 0.4 } else { 0.26 }, |ui| {
                    let t = match &states[i] {
                        GameState::Missing { zips, .. } => {
                            let z: Vec<_> = zips.iter().filter(|z| !lib.has(z)).map(|z| z.as_str()).collect();
                            if z.is_empty() { tr!("jiná verze {}", "different version of {}", zips.join(", ")) } else { tr!("chybí {}", "needs {}", z.join(", ")) }
                        }
                        GameState::Outdated { .. } => tr!("nic nesháněj, zipy máš: zaškrtni a zapiš", "you have the zips: just tick it and write"),
                        _ => [g.mra.manufacturer.clone(), g.mra.year.clone()].into_iter().flatten().collect::<Vec<_>>().join(", "),
                    };
                    let r = ui.add(egui::Label::new(dim(t).small()).truncate());
                    if let GameState::Outdated { have, want } = &states[i] {
                        r.on_hover_text(tr!("ROM na kartě má {} bajtů, podle nejnovějšího popisu má mít {}.", "The ROM on the card has {} bytes, the latest description expects {}.", have, want));
                    }
                });
                if !can {
                    more(ui, w * 0.14, tr!("Kde to vzít", "Where to get it"));
                }
            });
            if hit {
                if !can {
                    self.detail = games::need_of(&cfg, g, &states[i], &lib);
                } else if !self.sel.games.remove(&i) {
                    self.sel.games.insert(i);
                }
            }
        });
    }

    fn files(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        title(ui, tr!("Hry pro počítače a konzole", "Computer and console games"), tr!("Vyber složku se svými hrami. Aplikace projde i podsložky a archivy zip, 7z a rar, hry rozdělí podle systému a ty zaškrtneš, které chceš.", "Choose a folder with your games. The app also reads subfolders and zip, 7z and rar archives, sorts the games by system and you tick the ones you want."));
        let Some(l) = &self.loaded else { return };
        let (cfg, root, idle) = (l.cfg.clone(), l.card.raw.root.clone(), self.job.is_none());
        let mut from = None;
        ui.horizontal(|ui| {
            if ui.add_enabled_ui(idle, |ui| button(ui, ico::FOLDER, tr!("Vybrat složku s hrami…", "Choose a game folder…"))).inner {
                from = rfd::FileDialog::new().pick_folder();
            }
            if self.import.is_some() { self.search_box(ui); }
        });
        if let Some(f) = from { self.find_games(ctx, f); }
        let Some(im) = &mut self.import else { return };
        ui.add_space(4.0);
        // Čeho se seznam netýká, aby bylo jasné, proč tam něco není.
        let mut skipped = Vec::new();
        let have = im.items.iter().filter(|x| x.present).count();
        if have > 0 { skipped.push(tr!("na kartě už je {have}", "{have} already on the card")); }
        if im.arcade > 0 { skipped.push(tr!("arkádových zipů {}, ty patří na stránku Arkádové hry", "{} arcade zips, these belong on the Arcade games page", im.arcade)); }
        if !im.unknown.is_empty() {
            let mut u: Vec<_> = im.unknown.iter().filter(|x| !x.0.is_empty()).collect();
            u.sort_by_key(|x| std::cmp::Reverse(*x.1));
            let more = if u.len() > 8 { "…" } else { "" };
            skipped.push(tr!("neznámé přípony {}{more}", "unknown extensions {}{more}", u.iter().take(8).map(|(e, n)| format!("{e} ({n})")).collect::<Vec<_>>().join(", ")));
        }
        if !skipped.is_empty() { ui.label(dim(tr!("Vynecháno: {}.", "Skipped: {}.", skipped.join("; "))).small()); }
        if !im.problems.is_empty() {
            let n = im.problems.len();
            ui.label(RichText::new(if n == 1 { im.problems[0].clone() } else { tr!("Nepovedlo se přečíst {n} souborů, najeď sem myší.", "{n} files could not be read, hover here.") }).color(WARN).small()).on_hover_text(im.problems.iter().take(30).cloned().collect::<Vec<_>>().join("\n"));
        }
        let mut pick = None;
        if !im.groups.is_empty() {
            ui.add_space(4.0);
            ui.horizontal(|ui| { ui.label(bold(tr!("Pro jaký systém to je?", "Which system are these for?"), 16.0)); ui.label(dim(tr!("tyhle přípony používá víc systémů", "several systems use these extensions"))); });
            scroll().id_salt("groups").max_height(132.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (k, g) in im.groups.iter().enumerate() {
                    ui.horizontal(|ui| {
                        cell(ui, 330.0, |ui| cut(ui, RichText::new(format!("{}: .{} ({})", g.place, g.ext, g.count))));
                        let now = g.pick.map_or(tr!("Vynechat", "Skip"), |s| cfg.game_systems[s].name.clone());
                        ui.add_enabled_ui(idle, |ui| egui::ComboBox::from_id_salt(("group", k)).selected_text(now).width(200.0).show_ui(ui, |ui| {
                            if ui.selectable_label(g.pick.is_none(), tr!("Vynechat", "Skip")).clicked() { pick = Some((k, None)); }
                            for s in &g.options {
                                if ui.selectable_label(g.pick == Some(*s), &cfg.game_systems[*s].name).clicked() { pick = Some((k, Some(*s))); }
                            }
                        }));
                    });
                }
            });
        }
        let open = |x: &import::Item| x.sys.is_some() && !x.present;
        let mut by: BTreeMap<usize, usize> = BTreeMap::new();
        im.items.iter().filter(|x| open(x)).for_each(|x| *by.entry(x.sys.unwrap()).or_default() += 1);
        if self.file_sys.is_some_and(|s| !by.contains_key(&s)) { self.file_sys = None; }
        let mut changed = false;
        if by.is_empty() {
            ui.add_space(6.0);
            ui.label(tr!("Nic nového k přidání tu není.", "There is nothing new to add here."));
        } else {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui.selectable_label(self.file_sys.is_none(), tr!("Vše  {}", "All  {}", by.values().sum::<usize>())).clicked() { self.file_sys = None; }
                for (s, n) in &by {
                    if ui.selectable_label(self.file_sys == Some(*s), format!("{}  {n}", cfg.game_systems[*s].name)).clicked() { self.file_sys = Some(*s); }
                }
            });
            let q = self.search.to_lowercase();
            let shown: Vec<usize> = (0..im.items.len()).filter(|i| { let x = &im.items[*i]; open(x) && self.file_sys.is_none_or(|s| x.sys == Some(s)) && (q.is_empty() || x.name.to_lowercase().contains(&q)) }).collect();
            let on = im.items.iter().filter(|x| open(x) && x.on);
            let (n, size) = on.fold((0, 0), |a, x| (a.0 + 1, a.1 + x.size()));
            ui.horizontal(|ui| {
                ui.label(bold(tr!("Vybráno {n}", "{n} selected"), 16.0));
                ui.label(dim(human_size(size)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(16.0);
                    let all = shown.iter().all(|i| im.items[*i].on);
                    if !shown.is_empty() && ui.button(if all { tr!("Zrušit výběr", "Clear selection") } else { tr!("Vybrat vše ({})", "Select all ({})", shown.len()) }).clicked() {
                        shown.iter().for_each(|i| im.items[*i].on = !all);
                        changed = true;
                    }
                });
            });
            let w = list_width(ui);
            list(ui, ("files", self.file_sys), 34.0, shown.len(), |ui, k| {
                let (dir, x) = (im.dir(im.items[shown[k]].sys.unwrap()).to_string(), &mut im.items[shown[k]]);
                let was = x.on;
                let hit = row(ui, 34.0, was, |ui| {
                    cell(ui, w * 0.5, |ui| {
                        if ui.checkbox(&mut x.on, "").changed() { changed = true; }
                        cut(ui, RichText::new(&x.name));
                    });
                    cell(ui, w * 0.17, |ui| chip(ui, cfg.game_systems[x.sys.unwrap()].name.clone(), ACCENT));
                    cell(ui, w * 0.1, |ui| cut(ui, dim(human_size(x.size())).small()));
                    cell(ui, w * 0.22, |ui| cut(ui, dim(if x.sub.is_empty() { dir } else { format!("{dir}/{}", x.sub) }).small()));
                });
                if hit { x.on = !was; changed = true; }
            });
        }
        if changed { self.sel.copies = im.copies(); }
        if let Some((k, s)) = pick {
            let mut im = im.clone();
            self.start(ctx, false, move |p| { im.choose(&cfg, k, s, &root, p)?; Ok(Msg::Import(im)) });
        }
    }

    fn find_games(&mut self, ctx: &egui::Context, from: PathBuf) {
        let Some(l) = &self.loaded else { return };
        let (cfg, cat, root, store) = (l.cfg.clone(), l.cat.clone(), l.card.raw.root.clone(), self.data.join("cache").join("hry"));
        self.file_sys = None;
        self.search.clear();
        self.start(ctx, false, move |p| Ok(Msg::Import(import::import(&cfg, &from, &root, &Library::wanted(&cat), &store, p)?)));
    }

    /// Obnoví soupis chybějícího, když se změnilo něco, na čem závisí.
    fn refresh_missing(&mut self) {
        let Some(l) = &self.loaded else { self.gone = None; return };
        if self.gone.as_ref().is_some_and(|g| g.0 == self.alternatives && g.1 == self.sel.cores) {
            return;
        }
        let m = missing::collect(&l.cfg, &l.cat, &l.card, &l.states, &l.lib, &self.sel.cores, self.alternatives, &self.settings.ignored);
        self.gone = Some((self.alternatives, self.sel.cores.clone(), Arc::new(m)));
    }

    fn missing(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let (Some(l), Some(g)) = (&self.loaded, &self.gone) else { return };
        let (cat, root, m) = (l.cat.clone(), l.card.raw.root.clone(), g.2.clone());
        if ui.link(tr!("‹ Zpět na Co řešit", "‹ Back to To do")).clicked() {
            self.tab = Tab::Todo;
            self.search.clear();
        }
        title(ui, tr!("Co chybí", "What is missing"), String::new());
        let mut export = false;
        ui.horizontal_wrapped(|ui| {
            let app = m.cores.len() + m.support.len() + m.unknown.len();
            for (k, t, n) in [(0, tr!("ROM pro hry", "Game ROMs"), m.zips.len()), (1, "BIOS".to_string(), m.system.len()), (2, tr!("Doplní aplikace", "Added by the app"), app)] {
                if ui.selectable_label(self.part == k, format!("{t}  {n}")).clicked() {
                    self.part = k;
                    self.search.clear();
                }
            }
            export = button(ui, ico::SAVE, tr!("Uložit seznam…", "Save the list…"));
        });
        ui.add_space(4.0);
        match self.part {
            0 => self.missing_zips(ctx, ui, &m),
            1 => {
                self.checked_notice(ui);
                if let Some(a) = Self::missing_bios(ui, &m, &root, self.job.is_none()) { self.act(ctx, a); }
            }
            _ => self.missing_app(ui, &m, &cat),
        }
        if export {
            if let Some(f) = rfd::FileDialog::new().set_file_name(tr!("SiDi - co chybí.txt", "SiDi - missing.txt")).add_filter(tr!("Text", "Text"), &["txt"]).add_filter(tr!("Tabulka CSV", "CSV table"), &["csv"]).save_file() {
                let table = f.extension().is_some_and(|e| e.eq_ignore_ascii_case("csv"));
                if let Err(e) = std::fs::write(&f, if table { m.csv(&cat) } else { m.text(&cat, &self.fresh, false) }) {
                    self.error = Some(tr!("Seznam nejde uložit: {e}", "Cannot save the list: {e}"));
                }
            }
        }
    }

    fn missing_zips(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, m: &Missing) {
        let steps = [
            (tr!("Sežeň zip", "Get the zip"), tr!("Klikni na řádek: uvidíš přesný název, co v něm má být a kde ho vzít.", "Click a row to see the exact name, its contents and where to get it.")),
            (tr!("Ulož ho do složky", "Put it in a folder"), tr!("Nerozbaluj ho, ani když je v něm víc her. Složku přidej tlačítkem níž.", "Do not unpack it, even if it holds many games. Then add the folder below.")),
            (tr!("Zapiš hru na kartu", "Write the game"), tr!("V Arkádových hrách vyber připravené a dej Zapsat.", "In Arcade games select the ready ones and write.")),
        ];
        ui.columns(3, |cols| {
            for (i, (a, b)) in steps.into_iter().enumerate() {
                boxed(PANEL).inner_margin(Margin::symmetric(14, 10)).show(&mut cols[i], |ui| ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.set_width(ui.available_width());
                    ui.set_min_height(62.0);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.horizontal(|ui| {
                        ui.label(bold((i + 1).to_string(), 17.0).color(ACCENT));
                        cut(ui, bold(a, 15.0));
                    });
                    ui.label(dim(b).small());
                }));
            }
        });
        self.rom_folders(ctx, ui);
        let mut shown: Vec<&Need> = vec![];
        ui.horizontal_wrapped(|ui| {
            self.search_box(ui);
            ui.checkbox(&mut self.alternatives, tr!("i alternativní verze", "alternative versions too"));
            let q = self.search.to_lowercase();
            shown = m.zips.iter().filter(|n| q.is_empty() || n.zip.to_lowercase().contains(&q) || n.games.iter().any(|g| g.to_lowercase().contains(&q))).collect();
            let done = self.copied.is_some_and(|t| t.elapsed().as_secs() < 3);
            if !shown.is_empty() {
                let t = if done { tr!("Zkopírováno", "Copied") } else { tr!("Zkopírovat všechny názvy ({})", "Copy all names ({})", shown.len()) };
                if button(ui, if done { ico::DONE } else { ico::COPY }, t) {
                    ui.ctx().copy_text(games::zip_names(&shown));
                    self.copied = Some(std::time::Instant::now());
                }
            }
        });
        let q = self.search.to_lowercase();
        if shown.is_empty() {
            ui.label(if q.is_empty() { tr!("Nic nechybí.", "Nothing is missing.") } else { tr!("Nic takového v seznamu není.", "Nothing like that is in the list.") });
            return;
        }
        let w = list_width(ui);
        head(ui, w, &[(0.22, tr!("Potřebný soubor", "File you need")), (0.36, tr!("Pro hru", "For the game")), (0.25, tr!("Kde ho vzít", "Where to get it"))]);
        list(ui, "zips", 50.0, shown.len(), |ui, k| {
            let n = shown[k];
            let hit = row(ui, 50.0, false, |ui| {
                two(ui, w * 0.22, bold(&n.zip, 15.0), if n.mame.is_empty() { String::new() } else { tr!("popis podle MAME {}", "described for MAME {}", n.mame) });
                let game = if n.games.len() > 1 { tr!("{} a {} další", "{} and {} more", n.games[0], n.games.len() - 1) } else { n.games[0].clone() };
                two(ui, w * 0.36, RichText::new(game), n.maker.clone());
                cell(ui, w * 0.25, |ui| {
                    if let Some(url) = &n.link {
                        if button(ui, ico::DOWNLOAD, tr!("Zdarma na webu MAME", "Free at the MAME site")) {
                            win::open(url);
                        }
                    } else if n.have {
                        chip(ui, tr!("máš jinou verzi", "you have another version"), WARN);
                    } else {
                        cut(ui, dim(tr!("vlastní deska, koupená sbírka", "own board, bought collection")).small());
                    }
                });
                more(ui, w * 0.17, tr!("Podrobnosti", "Details"));
            });
            if hit {
                self.detail = Some(n.clone());
            }
        });
    }

    fn missing_bios(ui: &mut egui::Ui, m: &Missing, root: &std::path::Path, idle: bool) -> Option<Act> {
        let mut act = None;
        if m.system.is_empty() {
            ui.label(tr!("Nic nechybí.", "Nothing is missing."));
            return None;
        }
        ui.horizontal(|ui| {
            ui.label(dim(tr!("Soubory patří do kořene karty, přesně pod tímhle názvem.", "The files go to the card root, under exactly this name.")));
            if button(ui, ico::OPEN, tr!("Otevřít kartu", "Open the card")) {
                win::open(&root.to_string_lossy());
            }
        });
        scroll().id_salt("bios").auto_shrink(false).show(ui, |ui| {
            scroll_keys(ui);
            for (k, (core, r)) in m.system.iter().enumerate() {
                boxed(PANEL).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(bold(&r.file, 17.0));
                        chip(ui, core.title.clone(), NEW);
                    });
                    ui.label(r.what.get());
                    ui.label(dim(tr!("Kde to vzít: {}", "Where to get it: {}", r.get.get())));
                    if let Some(z) = m.packed.get(&r.file) {
                        ui.label(RichText::new(tr!("Na kartě je zabalený v {z}. Jádro potřebuje rozbalený soubor.", "It is on the card inside {z}. The core needs the unpacked file.")).color(WARN));
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.add_enabled_ui(idle, |ui| {
                            if m.packed.contains_key(&r.file) {
                                if button(ui, ico::OPEN, tr!("Rozbalit na kartu", "Unpack to card")) { act = Some(Act::Unpack(k)); }
                            } else if r.source.is_some() && button(ui, ico::DOWNLOAD, tr!("Stáhnout na kartu", "Download to card")) {
                                act = Some(Act::Download(k));
                            }
                            if button(ui, ico::RELOAD, tr!("Zkontrolovat", "Check")) { act = Some(Act::Check(Check::Bios(r.file.clone()))); }
                            if button(ui, ico::FOLDER, tr!("Vybrat soubor…", "Choose a file…")) { act = Some(Act::Choose(k)); }
                        });
                        if let Some(url) = first_url(r.get.get()) {
                            if button(ui, ico::DOWNLOAD, tr!("Otevřít stránku ke stažení", "Open the download page")) {
                                win::open(url);
                            }
                        }
                        if !core.url.is_empty() && button(ui, ico::OPEN, tr!("Návod k jádru", "Core readme")) {
                            win::open(&core.url);
                        }
                        if button(ui, ico::COPY, tr!("Zkopírovat název", "Copy the name")) {
                            ui.ctx().copy_text(r.file.clone());
                        }
                    });
                });
            }
        });
        act
    }

    fn missing_app(&mut self, ui: &mut egui::Ui, m: &Missing, cat: &Catalog) {
        ui.label(dim(tr!("Tohle stáhne aplikace sama. Vyber, co chceš, a dole klikni na „Zapsat na kartu…“.", "The app downloads these itself. Select what you want and click “Write to card…” below.")));
        scroll().id_salt("app").auto_shrink(false).show(ui, |ui| {
            scroll_keys(ui);
            let mut add = Vec::new();
            for (title, list) in [
                (tr!("Jádra, která na kartě nejsou", "Cores not on the card"), m.cores.iter().map(|i| (*i, String::new())).collect::<Vec<_>>()),
                (tr!("Systémové soubory, které jádrům na kartě chybí", "System files missing for cores on the card"), m.support.iter().map(|(i, f)| (*i, f.join(", "))).collect()),
            ] {
                if list.is_empty() {
                    continue;
                }
                boxed(PANEL).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(bold(format!("{title}: {}", list.len()), 17.0));
                        let on = list.iter().any(|x| !self.sel.cores.contains(&x.0));
                        if ui.add_enabled(on, egui::Button::new(if on { tr!("Vybrat k zápisu", "Select for writing") } else { tr!("Vybráno", "Selected") })).clicked() {
                            add.extend(list.iter().map(|x| x.0));
                        }
                    });
                    let names: Vec<_> = list.iter().map(|(i, f)| if f.is_empty() { cat.cores[*i].title.clone() } else { format!("{} ({f})", cat.cores[*i].title) }).collect();
                    ui.label(dim(names.join(", ")));
                });
            }
            self.sel.cores.extend(add);
            if !m.unknown.is_empty() {
                boxed(PANEL).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(bold(tr!("Jádra, u kterých aplikace neví, co potřebují", "Cores whose requirements the app does not know"), 17.0));
                    for i in &m.unknown {
                        if ui.link(tr!("{}: otevřít návod", "{}: open the readme", cat.cores[*i].title)).clicked() {
                            win::open(&cat.cores[*i].url);
                        }
                    }
                });
            }
        });
    }

    /// Okno s podrobnostmi o chybějícím zipu: co to je, kde ho vzít a kam patří.
    fn detail(&mut self, ctx: &egui::Context) {
        let Some(n) = self.detail.clone() else { return };
        let (mut close, mut add, mut check, mut get) = (false, false, false, None);
        let idle = self.job.is_none();
        let back = egui::Modal::new("detail".into()).frame(boxed(PANEL).stroke(Stroke::new(1.0_f32, LINE)).inner_margin(Margin::same(22))).show(ctx, |ui| {
            ui.set_width(620.0);
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label(bold(&n.games[0], 21.0));
            if !n.maker.is_empty() { ui.label(dim(&n.maker)); }
            let part = |ui: &mut egui::Ui, t: String| { ui.add_space(8.0); ui.label(bold(t, 15.0).color(ACCENT)); };
            part(ui, tr!("Co potřebuješ", "What you need"));
            ui.horizontal(|ui| {
                ui.label(bold(&n.zip, 18.0));
                if button(ui, ico::COPY, tr!("Zkopírovat název", "Copy the name")) {
                    ui.ctx().copy_text(n.zip.clone());
                }
            });
            if !n.mame.is_empty() {
                ui.label(dim(tr!("Popis hry vznikl podle MAME {}. Jiná verze zipu stačí taky, když v ní sedí soubory vypsané dole. Název může mít něco navíc na konci, třeba (1).", "The game description was made for MAME {}. A zip from another version works too, as long as the files listed below match. Its name may have something extra at the end, such as (1).", n.mame)));
            }
            if n.games[0].contains("(Hack") && !n.zip.starts_with("neo") {
                ui.label(dim(tr!("Je to úprava od fanoušků, v běžných sadách MAME nebývá. Autor ji může vydávat pod trochu jiným názvem zipu.", "This is a fan-made modification, usually not part of MAME sets. Its author may publish it under a slightly different zip name.")));
            }
            if n.broken {
                ui.label(RichText::new(tr!("Na kartě je neúplná ROM, hra s ní nejspíš nepoběží. Po doplnění zipu ji aplikace nahradí.", "The ROM on the card is incomplete, the game will probably not run with it. Once you add the zip, the app replaces it.")).color(WARN));
            }
            if n.have {
                ui.label(RichText::new(tr!("Zip s tímhle názvem máš, ale chybí v něm soubory vypsané níž. Nejspíš je z jiné verze MAME.", "You have a zip with this name, but it lacks the files listed below. It is probably from a different MAME version.")).color(WARN));
            }
            if !n.others.is_empty() {
                ui.label(dim(tr!("Soubory mohou být i v: {}", "The files may also be in: {}", n.others.join(", "))));
            }
            if n.games.len() > 1 {
                ui.label(dim(tr!("Stejný zip použijí i: {}", "The same zip is used by: {}", n.games[1..].join(", "))));
            }
            part(ui, tr!("Kde to vzít", "Where to get it"));
            if n.link.is_some() {
                ui.label(tr!("Tuhle hru její autoři uvolnili a zdarma ji nabízí web projektu MAME.", "Its owners released this game and the MAME project site offers it for free."));
                ui.checkbox(&mut self.agreed, tr!("Rozumím, že ROM je jen pro nekomerční použití.", "I understand that the ROM is for non-commercial use only."));
            } else {
                ui.label(tr!("ROM je komerční, takže ji aplikace nestahuje ani na ni neodkazuje. Použij výpis z vlastní desky, nebo ROM ze sbírky, kterou máš koupenou.", "This is a commercial ROM, so the app neither downloads nor links to it. Use a dump of your own board, or ROMs from a collection you bought."));
            }
            ui.horizontal(|ui| {
                if let Some(url) = &n.link {
                    if ui.add_enabled_ui(idle && self.agreed, |ui| button(ui, ico::DOWNLOAD, tr!("Stáhnout", "Download"))).inner { get = Some(url.clone()); }
                    if button(ui, ico::OPEN, tr!("Otevřít stránku hry", "Open the game page")) { win::open(url); }
                }
                if button(ui, ico::OPEN, tr!("Co jsou sady ROM (anglicky)", "What ROM sets are")) {
                    win::open("https://docs.mamedev.org/usingmame/aboutromsets.html");
                }
            });
            part(ui, tr!("Kam to patří", "Where it goes"));
            if n.link.is_some() {
                ui.label(tr!("Stažený zip si aplikace uloží a najde sama. Vlastní dej do své složky s hrami.", "The app stores and finds the downloaded zip itself. Put your own zip into your game folder."));
            } else if let Some(d) = self.settings.rom_dirs.first() {
                ui.label(tr!("Do složky {}. Zip nerozbaluj a pak klikni na „Zkontrolovat“.", "To the folder {}. Do not unpack the zip, then click “Check”.", d.display()));
                if button(ui, ico::FOLDER, tr!("Otevřít složku", "Open the folder")) { win::open(&d.to_string_lossy()); }
            } else {
                ui.label(tr!("Do libovolné složky v počítači. Zip nerozbaluj a složku přidej tady:", "To any folder on this computer. Do not unpack the zip and add the folder here:"));
                add = button(ui, ico::ADD, tr!("Přidat složku…", "Add folder…"));
            }
            part(ui, tr!("Soubory, které ještě chybí: {}", "Files still missing: {}", n.parts.len()));
            scroll().max_height(110.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 1.0;
                for p in &n.parts { ui.label(dim(p).small()); }
            });
            ui.add_space(6.0);
            self.checked_notice(ui);
            // Chyba stahování by jinak zůstala schovaná za tímhle oknem.
            if let (true, Some(e)) = (n.link.is_some(), &self.error) { self.notice(ui, BAD, e.clone()); }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = primary(ui, tr!("Zavřít", "Close"), true);
                check = ui.add_enabled(idle, egui::Button::new(if idle { tr!("Zkontrolovat", "Check") } else { tr!("Kontroluju…", "Checking…") }).min_size(vec2(130.0, 38.0))).clicked();
            });
        });
        if let Some(url) = get {
            self.error = None;
            self.check(ctx, Check::Game(n.files.clone()), Supply::Free(url));
        } else if check {
            self.check(ctx, Check::Game(n.files.clone()), Supply::Nothing);
        }
        if add || close || back.should_close() {
            self.detail = None;
        }
        if add {
            self.add_folder(ctx);
        }
    }

    /// Karta se změnila, seznam na stránce Smazat z karty už neplatí.
    fn forget_contents(&mut self) {
        self.contents = None;
        self.contents_asked = false;
        self.removing = None;
        self.picked.clear();
    }

    /// Přečte, co je na kartě. Samo jen jednou, po zrušení nebo chybě počká na tlačítko.
    fn read_contents(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let Some(l) = &self.loaded else { return };
        if self.job.is_some() { return }
        if (!self.contents_asked && self.error.is_none()) || button(ui, ico::RELOAD, tr!("Načíst obsah karty", "Read the card contents")) {
            self.contents_asked = true;
            let (cfg, cat, card, fakes) = (l.cfg.clone(), l.cat.clone(), l.card.clone(), l.lib.fake_files.clone());
            self.start(ctx, false, move |p| Ok(Msg::Contents(remove::list(&cfg, &cat, &card, &fakes, p)?)));
        }
    }

    /// Kolik her pro konzole a počítače na kartě je, po systémech.
    fn game_counts(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        boxed(PANEL).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(bold(tr!("Hry pro konzole a počítače", "Console and computer games"), 17.0));
            let Some(c) = &self.contents else {
                if self.job.is_some() { ui.label(dim(tr!("Počítám hry na kartě…", "Counting games on the card…"))); }
                self.read_contents(ctx, ui);
                return;
            };
            if c.systems.is_empty() {
                ui.label(dim(tr!("Ve složkách her na kartě zatím nic není.", "There is nothing in the game folders on the card yet.")));
                return;
            }
            for (computer, name) in [(false, tr!("Konzole", "Consoles")), (true, tr!("Počítače", "Computers"))] {
                let n: usize = c.systems.iter().filter(|s| s.1 == computer).map(|s| s.2).sum();
                if n == 0 { continue }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(bold(thousands(n), 20.0).color(GOOD));
                    ui.label(dim(name));
                });
                ui.horizontal_wrapped(|ui| for s in c.systems.iter().filter(|s| s.1 == computer) {
                    // Tlačítko bez reakce: na rozdíl od rámečku se celé zalomí na další řádek.
                    let color = if computer { NEW } else { ACCENT };
                    let text = RichText::new(format!("{}  {}", s.0, thousands(s.2))).color(color).size(12.5);
                    ui.add(egui::Button::new(text).wrap_mode(egui::TextWrapMode::Extend).fill(color.gamma_multiply(0.16)).stroke(Stroke::NONE).corner_radius(CornerRadius::same(9)).sense(Sense::hover()));
                });
            }
            ui.add_space(4.0);
            ui.label(dim(tr!("Počítají se soubory: hra na dvou disketách nebo ve dvou verzích je tu dvakrát.", "Files are counted: a game on two disks or in two versions counts twice.")).small());
        });
    }

    fn remove_page(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        title(ui, tr!("Smazat z karty", "Delete from card"), tr!("Zaškrtni, co už na kartě nechceš. Před smazáním uvidíš přesný seznam a všechno se nejdřív zkopíruje do zálohy v počítači.", "Tick what you no longer want on the card. You will see the exact list first, and everything is copied to a backup on this computer before it is deleted."));
        if let Some((c, t, b)) = self.removed.clone() {
            self.notice(ui, c, t);
            if let Some(b) = b {
                ui.horizontal(|ui| {
                    if button(ui, ico::FOLDER, tr!("Otevřít zálohu", "Open the backup")) { win::open(&b.to_string_lossy()); }
                    ui.label(dim(tr!("Chceš něco vrátit? Zkopíruj to ze zálohy zpátky na kartu do stejné složky.", "Want something back? Copy it from the backup to the same folder on the card.")).small());
                });
            }
        }
        if self.contents.is_none() {
            self.read_contents(ctx, ui);
            return;
        }
        let c = self.contents.take().unwrap();
        let kinds = [
            (None, tr!("Vše", "All")), (Some(remove::Kind::Arcade), tr!("Arkádové hry", "Arcade games")), (Some(remove::Kind::Game), tr!("Ostatní hry", "Other games")),
            (Some(remove::Kind::Core), tr!("Jádra", "Cores")), (Some(remove::Kind::Broken), tr!("Vadné zipy", "Broken zips")),
        ];
        ui.horizontal_wrapped(|ui| {
            for (k, (kind, name)) in kinds.iter().enumerate() {
                let n = c.things.iter().filter(|t| kind.is_none_or(|x| t.kind == x)).count();
                if ui.selectable_label(self.kind == k, format!("{name}  {n}")).clicked() { self.kind = k; }
            }
            self.search_box(ui);
        });
        let q = self.search.to_lowercase();
        let kind = kinds[self.kind.min(4)].0;
        let shown: Vec<usize> = (0..c.things.len()).filter(|i| { let t = &c.things[*i]; kind.is_none_or(|x| t.kind == x) && (q.is_empty() || t.matches(&q)) }).collect();
        ui.horizontal(|ui| {
            ui.label(dim(match kind {
                Some(remove::Kind::Broken) => tr!("Uvnitř není hra, jen chybová stránka webu uložená při stahování. Můžeš je klidně smazat.", "There is no game inside, only a website error page saved during the download. You can safely delete them."),
                Some(remove::Kind::Core) => tr!("Bez jádra nejdou spustit jeho hry. Menu a firmware tu schválně nejsou.", "Games do not start without their core. The menu and firmware are left out on purpose."),
                _ => tr!("Uložené pozice, rekordy, nastavení a systémové soubory se nemažou.", "Saves, high scores, settings and system files are not deleted."),
            }).small());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(16.0);
                // „Vybrat vše“ jen pro zúžený seznam, ne pro celou kartu.
                let all = !shown.is_empty() && shown.iter().all(|i| self.picked.contains(i));
                if all || !self.picked.is_empty() && kind.is_none() && q.is_empty() {
                    if ui.button(tr!("Zrušit výběr", "Clear selection")).clicked() { shown.iter().for_each(|i| { self.picked.remove(i); }); }
                } else if (kind.is_some() || !q.is_empty()) && !shown.is_empty() && ui.button(tr!("Vybrat vše ({})", "Select all ({})", shown.len())).clicked() {
                    self.picked.extend(&shown);
                }
            });
        });
        let w = list_width(ui);
        let picked = &mut self.picked;
        list(ui, ("remove", self.kind), 34.0, shown.len(), |ui, k| {
            let i = shown[k];
            let t = &c.things[i];
            let was = picked.contains(&i);
            let mut on = was;
            let hit = row(ui, 34.0, was, |ui| {
                cell(ui, w * 0.5, |ui| {
                    ui.checkbox(&mut on, "");
                    cut(ui, RichText::new(&t.name));
                });
                cell(ui, w * 0.17, |ui| match t.kind {
                    remove::Kind::Arcade => chip(ui, tr!("arkáda", "arcade"), NEW),
                    remove::Kind::Core => chip(ui, tr!("jádro", "core"), GOOD),
                    remove::Kind::Game => chip(ui, t.system.clone(), ACCENT),
                    remove::Kind::Broken => chip(ui, tr!("vadný zip", "broken zip"), WARN),
                });
                cell(ui, w * 0.1, |ui| cut(ui, dim(human_size(c.size(t))).small()));
                cell(ui, w * 0.22, |ui| cut(ui, dim(&t.place).small()));
            });
            if hit { on = !was; }
            if on { picked.insert(i); } else { picked.remove(&i); }
        });
        self.contents = Some(c);
    }

    fn confirm_remove(&mut self, ctx: &egui::Context) {
        let Some(pl) = &self.removing else { return };
        let (mut go, mut close) = (false, false);
        let backup = self.data.join("backup");
        egui::Modal::new("remove".into()).frame(boxed(PANEL).stroke(Stroke::new(1.0_f32, LINE)).inner_margin(Margin::same(22))).show(ctx, |ui| {
            ui.set_width(600.0);
            ui.label(bold(tr!("Opravdu smazat z karty?", "Really delete from the card?"), 21.0));
            ui.label(self.target.as_ref().map(|t| t.label.clone()).unwrap_or_default());
            ui.add_space(4.0);
            ui.label(tr!("Smažou se tyhle soubory: {} ({})", "These files will be deleted: {} ({})", pl.files.len(), human_size(pl.bytes())));
            for n in &pl.notes { ui.label(RichText::new(n).color(WARN)); }
            boxed(CARD).inner_margin(Margin::same(10)).show(ui, |ui| scroll().id_salt("remove-files").max_height(230.0).show_rows(ui, 18.0, pl.files.len(), |ui, range| {
                ui.set_width(ui.available_width());
                for (f, n) in &pl.files[range] { cut(ui, dim(format!("{f}  ({})", human_size(*n))).small()); }
            }));
            ui.add_space(4.0);
            if !pl.keys.is_empty() { ui.checkbox(&mut self.forget, tr!("Už mi je nenabízet (přidat mezi Nechci)", "Do not offer them again (add to Not wanted)")); }
            ui.label(dim(tr!("Každý soubor se nejdřív zkopíruje do počítače a teprve potom smaže. Záloha: {}", "Each file is first copied to this computer and only then deleted. Backup: {}", backup.display())));
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                go = danger(ui, tr!("Smazat", "Delete"), !pl.files.is_empty());
                close = ui.add_sized([100.0, 36.0], egui::Button::new(tr!("Zpět", "Back"))).clicked();
            });
        });
        if go {
            let pl = self.removing.take().unwrap();
            self.remove(ctx, pl);
        } else if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.removing = None;
        }
    }

    fn remove(&mut self, ctx: &egui::Context, pl: remove::Plan) {
        if self.job.is_some() { return }
        let Some(l) = &self.loaded else { return };
        let (cfg, cat, card, data) = (l.cfg.clone(), l.cat.clone(), l.card.clone(), self.data.clone());
        let dirs = with_free(&data, self.settings.rom_dirs.clone());
        self.forget_keys = if self.forget { pl.keys.clone() } else { vec![] };
        self.removed = None;
        self.start(ctx, true, move |p| {
            let root = card.raw.root.clone();
            let done = plan::remove(&data, &root, &pl.files, p)?;
            // Přerušené mazání už něco smazalo, karta se proto načte znovu i tak.
            let p = &if done.cancelled { Progress::silent() } else { p.clone() };
            let card = card::compare(card::read(&root, Some(&card.raw), p)?, &cat);
            let lib = Library::scan(&dirs, Some(&card), &data.join("cache").join("archivy"), &Library::wanted(&cat), p)?;
            let states = games::evaluate(&cat, Some(&card), &lib, p)?;
            Ok(Msg::Removed(Box::new(Loaded { cfg, cat, card: Arc::new(card), lib: Arc::new(lib), states: Arc::new(states) }), done))
        });
    }

    fn report(&mut self, ui: &mut egui::Ui) {
        let Some(r) = &self.report else { return };
        let ok = r.errors.is_empty() && !r.cancelled;
        let title = if r.cancelled { tr!("Zápis byl zrušen", "Writing was cancelled") } else if ok { tr!("Hotovo", "Done") } else { tr!("Hotovo, ale s chybami", "Done, with errors") };
        ui.label(bold(title, 24.0).color(if ok { GOOD } else { WARN }));
        ui.label(tr!("Zapsané soubory: {}, složené hry: {}, zkopírované hry: {}", "Files written: {}, games built: {}, games copied: {}", r.written, r.games, r.copied));
        if ok {
            ui.label(dim(tr!("Než kartu vytáhneš, odeber ji ve Windows přes „Bezpečně odebrat hardware“.", "Before removing the card, use “Safely Remove Hardware” in Windows.")));
        }
        if let Some(b) = &r.backup {
            ui.horizontal(|ui| {
                ui.label(dim(tr!("Původní verze přepsaných souborů jsou v počítači.", "The original versions of replaced files are on this computer.")));
                if ui.button(tr!("Otevřít zálohu", "Open the backup")).clicked() {
                    win::open(&b.to_string_lossy());
                }
            });
        }
        scroll().auto_shrink(false).show(ui, |ui| {
            for (v, c) in [(&r.errors, BAD), (&r.warnings, WARN)] {
                for e in v {
                    ui.label(RichText::new(e).color(c));
                }
            }
        });
    }

    fn confirm(&mut self, ctx: &egui::Context) {
        let Some(pl) = &self.confirm else { return };
        let (mut go, mut close) = (false, false);
        let free = self.loaded.as_ref().map_or(0, |l| l.card.raw.free);
        egui::Modal::new("confirm".into()).frame(boxed(PANEL).stroke(Stroke::new(1.0_f32, LINE)).inner_margin(Margin::same(22))).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.label(bold(tr!("Zapsat na kartu?", "Write to the card?"), 21.0));
            ui.label(self.target.as_ref().map(|t| t.label.clone()).unwrap_or_default());
            ui.add_space(4.0);
            let over = pl.writes.iter().filter(|w| w.overwrites || w.replaces.is_some()).count();
            let mut line = |a: String, b: String| {
                ui.horizontal(|ui| {
                    cell(ui, 250.0, |ui| cut(ui, dim(a)));
                    ui.label(b);
                });
            };
            line(tr!("Nové soubory", "New files"), (pl.writes.len() - over).to_string());
            line(tr!("Nahrazené soubory", "Replaced files"), over.to_string());
            if pl.games.len() > pl.refreshed { line(tr!("Složené arkádové hry", "Arcade games to build"), (pl.games.len() - pl.refreshed).to_string()); }
            if pl.refreshed > 0 { line(tr!("Hry obnovené kvůli novému jádru", "Games refreshed for a new core"), pl.refreshed.to_string()); }
            if !pl.copies.is_empty() { line(tr!("Zkopírované soubory her", "Game files to copy"), pl.copies.len().to_string()); }
            line(tr!("Velikost", "Size"), tr!("{} (volných {})", "{} ({} free)", human_size(pl.bytes()), human_size(free)));
            scroll().max_height(190.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for n in &pl.notes {
                    ui.label(RichText::new(n).color(WARN).small());
                }
                for w in &pl.writes {
                    let t = match &w.replaces { Some(o) => format!("{o} → {}", w.dest), None => w.dest.clone() };
                    ui.label(RichText::new(t).small().color(if w.overwrites || w.replaces.is_some() { WARN } else { DIM }));
                }
            });
            ui.add_space(4.0);
            ui.label(dim(tr!("Nahrazované soubory se nejdřív zálohují do počítače. Tvoje hry, uložené pozice a disky zůstanou, jak jsou.", "Replaced files are first backed up to this computer. Your games, saves and disk images stay as they are.")));
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                go = primary(ui, tr!("Zapsat", "Write"), !pl.is_empty());
                close = ui.add_sized([100.0, 36.0], egui::Button::new(tr!("Zpět", "Back"))).clicked();
            });
        });
        if go {
            let pl = self.confirm.take().unwrap();
            self.write(ctx, pl);
        } else if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.confirm = None;
        }
    }
}

fn target_of(d: &win::Drive) -> Target {
    let name = if d.label.is_empty() { tr!("SD karta", "SD card") } else { d.label.clone() };
    let size = if d.total == 0 { tr!("prázdná čtečka nebo nenaformátováno", "empty reader or not formatted") } else { human_size(d.total) };
    Target { root: d.root(), label: format!("{}: {name} ({size})", d.letter), letter: Some(d.letter) }
}

impl eframe::App for App {
    #[cfg(feature = "snapshot")]
    fn raw_input_hook(&mut self, _: &egui::Context, raw: &mut egui::RawInput) {
        self.snap.turn(raw);
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.receive(ctx);
        if self.job.is_none() && self.drives_at.elapsed().as_secs() >= 3 && self.target.as_ref().map_or(true, |t| t.letter.is_some()) {
            self.refresh_drives();
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(3));
        // Při zápisu nejde okno zavřít, soubor na kartě by zůstal nedopsaný.
        if ctx.input(|i| i.viewport().close_requested()) && self.job.as_ref().is_some_and(|j| j.writing) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.error = Some(tr!("Počkej na dokončení zápisu, nebo ho nejdřív zruš.", "Wait for writing to finish, or cancel it first."));
        }
        self.refresh_missing();
        self.top(ctx);
        self.side(ctx);
        self.bottom(ctx);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(24, 18))).show(ctx, |ui| {
            if let Some(e) = self.error.clone() {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("×").clicked() { self.error = None; }
                        self.notice(ui, BAD, e);
                    });
                });
            }
            ui.add_enabled_ui(!self.job.as_ref().is_some_and(|j| j.writing), |ui| match self.tab {
                Tab::Report => self.report(ui),
                _ if self.loaded.is_none() => self.welcome(ctx, ui),
                Tab::Overview => { scroll().auto_shrink(false).show(ui, |ui| self.overview(ctx, ui)); }
                Tab::Todo => self.todo_page(ctx, ui),
                Tab::Cores => self.cores(ui),
                Tab::Arcade => self.arcade(ctx, ui),
                Tab::Files => self.files(ctx, ui),
                Tab::Remove => self.remove_page(ctx, ui),
                Tab::Missing => self.missing(ctx, ui),
            });
        });
        self.confirm(ctx);
        self.confirm_remove(ctx);
        self.detail(ctx);
        #[cfg(feature = "snapshot")]
        self.snapshot(ctx);
    }
}

/// Vývojářské snímky: SiDi-CardKit --target <složka> --tab <0-5> [--lang en] [--confirm] [--write] --snapshot <soubor.bmp>
#[cfg(feature = "snapshot")]
mod snapshot {
    use std::path::Path;
    use super::*;
    impl Snap {
        /// Zuby kolečka nad středem seznamu, jako od skutečné myši.
        pub fn turn(&mut self, raw: &mut egui::RawInput) {
            if let (Some((x, y)), 30 | 32) = (self.click.first().copied(), self.idle) {
                // Zip, který přibyl až po načtení karty: SIDI_LATE=odkud|kam.
                if let (30, Ok(v)) = (self.idle, std::env::var("SIDI_LATE")) {
                    let (from, to) = v.split_once('|').unwrap();
                    for e in std::fs::read_dir(from).unwrap().flatten() { std::fs::copy(e.path(), Path::new(to).join(e.file_name())).unwrap(); }
                }
                let pos = egui::pos2(x, y);
                raw.events.push(egui::Event::PointerMoved(pos));
                raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: self.idle == 30, modifiers: Default::default() });
                if self.idle == 32 { self.click.remove(0); if !self.click.is_empty() { self.idle = 10; } }
            }
            if self.file.is_none() || self.idle < 8 || self.wheel == 0 { return; }
            self.wheel -= 1;
            raw.events.push(egui::Event::PointerMoved(egui::pos2(700.0, 560.0)));
            raw.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0.0, -1.0), modifiers: Default::default() });
        }
    }
    #[derive(Default)]
    pub struct Snap { file: Option<PathBuf>, idle: u32, confirm: bool, write: bool, tab: usize, welcome: bool, demo: bool, part: usize, filter: usize, detail: bool, pub wheel: u32, click: Vec<(f32, f32)>, folder: Option<PathBuf> }
    impl App {
        pub fn snapshot_args(&mut self, ctx: &egui::Context) {
            let a: Vec<String> = std::env::args().collect();
            let get = |k: &str| a.iter().position(|x| x == k).and_then(|i| a.get(i + 1)).cloned();
            self.snap.file = get("--snapshot").map(PathBuf::from);
            self.snap.confirm = a.iter().any(|x| x == "--confirm");
            self.snap.write = a.iter().any(|x| x == "--write");
            self.snap.welcome = a.iter().any(|x| x == "--welcome");
            self.snap.tab = get("--tab").and_then(|t| t.parse().ok()).unwrap_or(0);
            let num = |k: &str| get(k).and_then(|t| t.parse().ok()).unwrap_or(0);
            (self.snap.part, self.snap.filter, self.snap.wheel) = (num("--part"), num("--filter"), num("--wheel") as u32);
            self.snap.click = get("--click").unwrap_or_default().split(';').filter_map(|t| { let (x, y) = t.split_once(',')?; Some((x.parse().ok()?, y.parse().ok()?)) }).collect();
            self.snap.folder = get("--folder").map(PathBuf::from);
            self.snap.detail = a.iter().any(|x| x == "--detail");
            self.snap.demo = a.iter().any(|x| x == "--demo");
            if let Some(l) = get("--lang") { cardkit::set_czech(l == "cs"); }
            if let Some(t) = get("--target") {
                assert!(Path::new(&t).parent().is_some() || !self.snap.write);
                self.target = Some(Target { root: t.clone().into(), label: t, letter: None });
                if !self.snap.welcome { self.analyze(ctx); }
            }
        }
        pub fn snapshot(&mut self, ctx: &egui::Context) {
            let Some(f) = self.snap.file.clone() else { return };
            ctx.request_repaint();
            if self.job.is_some() { self.snap.idle = 0; return; }
            self.snap.idle += 1;
            // Obrázky do návodu: místo pracovní složky ukázková karta 64 GB.
            if self.snap.demo {
                if let (Some(t), Some(l)) = (&mut self.target, &mut self.loaded) {
                    t.label = format!("E: SiDi128 ({})", cardkit::human_size(64_000_000_000));
                    let raw = &mut Arc::make_mut(&mut l.card).raw;
                    (raw.fs, raw.total, raw.free) = ("exFAT".into(), 64_000_000_000, 41_300_000_000);
                }
            }
            if self.snap.idle == 3 && self.report.is_none() {
                self.tab = [Tab::Overview, Tab::Cores, Tab::Arcade, Tab::Files, Tab::Missing, Tab::Report, Tab::Todo, Tab::Remove][self.snap.tab];
                self.kind = self.snap.filter.min(4);
                (self.part, self.game_filter, self.todo_part) = (self.snap.part, self.snap.filter, self.snap.filter);
                self.agreed = std::env::var("SIDI_AGREE").is_ok();
                if self.snap.detail { self.detail = self.gone.as_ref().and_then(|g| g.2.zips.iter().find(|n| std::env::var("SIDI_GAME").map_or(true, |t| n.games[0].contains(&t))).cloned()); }
                if let (Some(d), Tab::Files) = (self.snap.folder.clone(), self.tab) { self.snap.folder = None; self.find_games(ctx, d); return; }
                if let Some(d) = self.snap.folder.take() {
                    let want = self.gone.as_ref().map(|g| g.2.system.iter().map(|x| x.1.clone()).collect()).unwrap_or_default();
                    self.check(ctx, Check::Folder, Supply::Folder(d, want));
                    return;
                }
                if self.snap.confirm { self.confirm = self.plan(); }
                if self.snap.write { if let Some(p) = self.plan() { self.write(ctx, p); return; } }
            }
            if self.snap.idle == 60 { ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default())); }
            let img = ctx.input(|i| i.events.iter().find_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None }));
            if let Some(m) = img {
                let [w, h] = m.size;
                let row = (w * 3 + 3) / 4 * 4;
                let mut b = b"BM".to_vec();
                for v in [(54 + row * h) as u32, 0, 54, 40, w as u32, h as u32, 1 | 24 << 16, 0, 0, 0, 0, 0, 0] { b.extend(v.to_le_bytes()); }
                for y in (0..h).rev() {
                    let s = b.len();
                    for x in 0..w { let c = m.pixels[y * w + x]; b.extend([c.b(), c.g(), c.r()]); }
                    b.resize(s + row, 0);
                }
                std::fs::write(f, b).unwrap();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}
