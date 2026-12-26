//! Úplný soupis toho, co na kartě chybí, pro okno i pro uložení do souboru.
use crate::card::Card;
use crate::catalog::{Catalog, Core};
use crate::config::{Config, Requirement};
use crate::games::{missing_system, needs, GameState, Library, Need};
use crate::plan::support_spot;
use crate::tr;
use std::collections::{BTreeSet, HashMap, HashSet};

pub struct Missing {
    /// Jádra, která na kartě nejsou.
    pub cores: Vec<usize>,
    /// Soubory z repozitáře, které chybí jádrům na kartě. Doplní je aplikace.
    pub support: Vec<(usize, Vec<String>)>,
    /// BIOSy a systémové soubory, které si musí obstarat uživatel.
    pub system: Vec<(Core, Requirement)>,
    /// Soubory ze `system`, které v kořeni karty leží zabalené: název -> zip.
    pub packed: HashMap<String, String>,
    /// Jádra, pro která aplikace nemá pravidla. Co potřebují, je v jejich návodu.
    pub unknown: Vec<usize>,
    pub zips: Vec<Need>,
    /// Co uživatel nechce řešit. V ostatních seznamech to není.
    pub hidden: Vec<Hidden>,
}

/// Štítek, jestli je soubor zdarma, nebo komerční.
pub fn licence(free: bool) -> String {
    if free { tr!("zdarma", "free") } else { tr!("komerční", "commercial") }
}

pub struct Hidden {
    pub key: String,
    pub kind: String,
    pub name: String,
}

/// Klíče, pod kterými se ukládají nechtěné položky.
pub fn core_key(c: &Core) -> String { format!("core:{}", c.id) }
pub fn files_key(c: &Core) -> String { format!("files:{}", c.id) }
pub fn bios_key(file: &str) -> String { format!("bios:{}", file.to_lowercase()) }
pub fn game_key(file: &str) -> String { format!("game:{}", file.to_lowercase()) }

pub fn collect(cfg: &Config, cat: &Catalog, card: &Card, states: &[GameState], lib: &Library, planned: &HashSet<usize>, alternatives: bool, ignored: &BTreeSet<String>) -> Missing {
    let mut hidden = Vec::new();
    let mut keep = |key: String, kind: &dyn Fn() -> String, name: &dyn Fn() -> String| {
        let on = !ignored.contains(&key);
        if !on { hidden.push(Hidden { key, kind: kind(), name: name() }); }
        on
    };
    let on_card: HashSet<usize> = card.cores.iter().filter_map(|x| x.core).collect();
    let used = |i: usize| on_card.contains(&i) || planned.contains(&i);
    let all = 0..cat.cores.len();
    let mut support = Vec::new();
    for x in card.cores.iter() {
        let Some(i) = x.core.filter(|i| !support.iter().any(|(k, _)| k == i)) else { continue };
        let dir = x.path.rsplit_once('/').map_or("", |p| p.0);
        let gone: Vec<String> = cat.cores[i].support.iter().filter(|s| support_spot(cfg, &card.raw.root, dir, &s.name).0.is_none()).map(|s| s.name.clone()).collect();
        if !gone.is_empty() && keep(files_key(&cat.cores[i]), &|| tr!("soubory", "files"), &|| cat.cores[i].title.clone()) {
            support.push((i, gone));
        }
    }
    let mut files = HashSet::new();
    let system: Vec<(Core, Requirement)> = missing_system(cfg, cat, Some(card), &used).into_iter().filter(|(_, r)| files.insert(r.file.to_lowercase()) && keep(bios_key(&r.file), &|| "BIOS".into(), &|| r.file.clone())).map(|(c, r)| (c.clone(), r.clone())).collect();
    let mut zips: Vec<&str> = card.raw.files.iter().filter(|(k, _)| !k.contains('/') && k.ends_with(".zip")).map(|(_, v)| v.0.as_str()).collect();
    zips.sort();
    let packed = system.iter().filter_map(|(_, r)| Some((r.file.clone(), crate::supply::packed(&card.raw.root, &zips, r)?))).collect();
    let cores = all.clone().filter(|i| !on_card.contains(i) && !cat.cores[*i].variant && keep(core_key(&cat.cores[*i]), &|| tr!("jádro", "core"), &|| cat.cores[*i].title.clone())).collect();
    for (g, s) in cat.games.iter().zip(states) {
        if matches!(s, GameState::Missing { .. } | GameState::Ready(_)) && (alternatives || !g.alternative) {
            keep(game_key(&g.file), &|| tr!("hra", "game"), &|| g.mra.title(&g.file));
        }
    }
    Missing {
        packed,
        cores,
        support,
        system,
        unknown: all.filter(|i| { let c = &cat.cores[*i]; !c.arcade && !c.variant && used(*i) && !cfg.names.contains_key(&c.folder) }).collect(),
        zips: needs(cfg, cat, states, lib, alternatives, ignored),
        hidden,
    }
}

impl Missing {
    fn place(c: &Core) -> String {
        format!("{}/{}", c.dest, c.file)
    }

    /// Postup, jak doplnit to, co chybí. Jen kroky, které se karty týkají.
    /// `get`: jen to, co musí obstarat uživatel.
    fn steps(&self, get: bool) -> Vec<String> {
        let mut v = Vec::new();
        if !get && !(self.cores.is_empty() && self.support.is_empty()) {
            v.push(tr!("Jádra a systémové soubory z repozitáře stáhne aplikace: na stránce „Co řešit“ dej v části Doplnit „Vybrat vše“ a pak „Zapsat na kartu…“.", "The app downloads cores and system files from the repository: on the “To do” page click “Select all” under Add, then “Write to card…”."));
        }
        if !self.system.is_empty() {
            v.push(tr!("BIOSy a obrazy disků zkopíruj do kořene karty přesně pod názvem, který je v seznamu. Co jde volně stáhnout, má u sebe odkaz, ostatní musí být z tvého vlastního zařízení nebo jiného zdroje, na který máš právo.", "Copy BIOS files and disk images to the card root under exactly the name shown in the list. Freely available ones have a link; the rest must come from your own device or another source you have the rights to."));
        }
        if !self.zips.is_empty() {
            v.push(tr!("Zipy pro arkády ulož do jedné složky v počítači. Nerozbaluj je a nepřejmenovávej. Verze MAME u zipu je jen vodítko: rozhoduje, jestli uvnitř sedí potřebné soubory, a to aplikace pozná sama.", "Put the arcade zips into one folder on your computer. Do not unpack or rename them. The MAME version next to a zip is only a hint: what counts is whether the files inside match, and the app checks that itself."));
            if self.zips.iter().any(|n| n.link.is_some()) {
                v.push(tr!("Zipy s označením „zdarma“ nabízí web projektu MAME a aplikace je umí stáhnout. Komerční hry potřebuješ z vlastního zdroje, třeba z vlastní desky nebo koupené sbírky.", "Zips marked “free” are offered by the MAME project website and the app can download them. Commercial games must come from your own source, such as your own board or a purchased collection."));
            } else {
                v.push(tr!("Komerční hry potřebuješ z vlastního zdroje, třeba z vlastní desky nebo koupené sbírky.", "Commercial games must come from your own source, such as your own board or a purchased collection."));
            }
            v.push(tr!("Klikni na „Přidat složku…“ a vyber složku se zipy. Aplikace zipy zkontroluje a hry, které jdou složit, označí jako připravené.", "Click “Add folder…” and choose the folder with the zips. The app checks the zips and marks the games it can build as ready."));
            v.push(tr!("Na stránce „Co řešit“ dej v části Doplnit „Vybrat vše“ a pak „Zapsat na kartu…“. ROM i ARC vytvoří aplikace sama.", "On the “To do” page click “Select all” under Add, then “Write to card…”. The app creates the ROM and ARC files itself."));
        }
        if !v.is_empty() {
            v.push(tr!("Klikni na „Načíst znovu“. Co je hotové, ze seznamu zmizí.", "Click “Reload”. Whatever is done disappears from the list."));
        }
        v
    }

    /// Soupis do textového souboru. `get`: jen to, co musí obstarat uživatel.
    pub fn text(&self, cat: &Catalog, new: &HashSet<usize>, get: bool) -> String {
        let mut o = String::from("\u{feff}");
        let mut line = |s: String| { o += &s; o += "\r\n"; };
        line(if get { tr!("Co sehnat na kartu pro {}", "What to get for the {} card", cat.board.name()) } else { tr!("Co chybí na kartě pro {}", "What is missing on the {} card", cat.board.name()) });
        let steps = self.steps(get);
        if !steps.is_empty() {
            line(String::new());
            line(tr!("Jak pokračovat", "What to do next"));
            line("--------------".into());
            for (i, s) in steps.iter().enumerate() { line(format!("{}. {s}", i + 1)); }
        }
        let head = |line: &mut dyn FnMut(String), t: String, n: usize| {
            line(String::new());
            line(format!("{t} ({n})"));
            line("-".repeat(t.chars().count() + 5));
            if n == 0 { line(tr!("Nic nechybí.", "Nothing is missing.")); }
        };
        if get && !(self.system.is_empty() && self.zips.is_empty()) {
            // Nejdřív stručně, ať jde seznam odškrtávat. Podrobnosti jsou pod ním.
            head(&mut line, tr!("Seznam souborů", "List of files"), self.system.len() + self.zips.len());
            let w = self.system.iter().map(|x| x.1.file.chars().count()).chain(self.zips.iter().map(|n| n.zip.chars().count())).max().unwrap_or(0);
            let k = licence(true).chars().count().max(licence(false).chars().count());
            for (c, r) in &self.system { line(format!("[ ] {:w$}  {:k$}  BIOS, {}", r.file, licence(r.free), c.title)); }
            for n in &self.zips { line(format!("[ ] {:w$}  {:k$}  {}", n.zip, licence(n.link.is_some()), n.games.join(", "))); }
        }
        head(&mut line, tr!("BIOSy a systémové soubory, které si musíš obstarat", "BIOS and system files you have to supply"), self.system.len());
        for (c, r) in &self.system {
            line(format!("{}  ({})", r.file, c.title));
            line(format!("    {}", r.what.get()));
            if let Some(z) = self.packed.get(&r.file) { line(tr!("    Na kartě je zabalený v {z}, stačí ho v aplikaci rozbalit.", "    It is on the card inside {z}, just unpack it in the app.")); }
            line(tr!("    Kam: kořen karty", "    Goes to: card root"));
            line(tr!("    Kde to vzít: {}", "    Where to get it: {}", r.get.get()));
        }
        if !get && !self.unknown.is_empty() {
            head(&mut line, tr!("Jádra, u kterých aplikace neví, co potřebují", "Cores whose requirements the app does not know"), self.unknown.len());
            for i in &self.unknown { line(format!("{}  {}", cat.cores[*i].title, cat.cores[*i].url)); }
        }
        if !get {
            head(&mut line, tr!("Systémové soubory, které doplní aplikace", "System files the app can add"), self.support.len());
            for (i, f) in &self.support { line(format!("{}: {}", cat.cores[*i].title, f.join(", "))); }
            head(&mut line, tr!("Jádra, která doplní aplikace", "Cores the app can add"), self.cores.len());
            for i in &self.cores {
                let mark = if new.contains(i) { tr!("  [nové]", "  [new]") } else { String::new() };
                line(format!("{}  ->  {}{mark}", cat.cores[*i].title, Self::place(&cat.cores[*i])));
            }
        }
        head(&mut line, tr!("Zipy pro arkádové hry, patří do tvojí složky s ROM", "Arcade zips, they go to your ROM folder"), self.zips.len());
        for n in &self.zips {
            line(format!("{}{}", n.zip, if n.mame.is_empty() { String::new() } else { tr!("  (popis podle MAME {})", "  (described for MAME {})", n.mame) }));
            if n.have { line(tr!("    Tenhle zip máš, ale nejsou v něm všechny potřebné soubory (nejspíš jiná verze MAME).", "    You have this zip, but it lacks some of the files needed (probably a different MAME version).")); }
            if n.broken { line(tr!("    Na kartě je neúplná ROM, hra s ní nejspíš nepoběží.", "    The ROM on the card is incomplete, the game will probably not run with it.")); }
            line(tr!("    Hry: {}", "    Games: {}", n.games.join(", ")));
            line(tr!("    Chybí: {}", "    Missing: {}", n.parts.join(", ")));
            if !n.others.is_empty() { line(tr!("    Hledá se i v: {}", "    Also looked for in: {}", n.others.join(", "))); }
            if let Some(u) = &n.link { line(tr!("    Zdarma, aplikace ho umí stáhnout: {u}", "    Free, the app can download it: {u}")); } else { line(tr!("    Komerční, aplikace ho nestahuje.", "    Commercial, the app does not download it.")); }
        }
        o
    }

    pub fn csv(&self, cat: &Catalog) -> String {
        // Buňka začínající znakem vzorce by se v tabulce mohla spustit.
        let q = |s: &str| format!("\"{}{}\"", if s.starts_with(['=', '+', '-', '@']) { "'" } else { "" }, s.replace('"', "\"\""));
        let sep = if crate::is_czech() { ";" } else { "," };
        let mut o = String::from("\u{feff}");
        let mut row = |c: [String; 8]| o += &(c.iter().map(|x| q(x)).collect::<Vec<_>>().join(sep) + "\r\n");
        let e = String::new;
        let root = || tr!("kořen karty", "card root");
        row([tr!("Druh", "Kind"), tr!("Soubor", "File"), tr!("Potřebuje ho", "Needed by"), tr!("Popis podle MAME", "Described for MAME"), tr!("Podrobnosti", "Details"), tr!("Hledá se i v", "Also looked for in"), tr!("Kam patří", "Where it goes"), tr!("Kde to vzít", "Where to get it")]);
        for (c, r) in &self.system {
            row(["BIOS".into(), r.file.clone(), c.title.clone(), e(), r.what.get().into(), e(), root(), r.get.get().into()]);
        }
        let app = || tr!("doplní aplikace", "added by the app");
        for (i, f) in &self.support {
            for x in f { row([tr!("systémový soubor", "system file"), x.clone(), cat.cores[*i].title.clone(), e(), e(), e(), root(), app()]); }
        }
        for i in &self.cores {
            let c = &cat.cores[*i];
            row([tr!("jádro", "core"), c.file.clone(), c.title.clone(), e(), e(), e(), Self::place(c), app()]);
        }
        for i in &self.unknown {
            let c = &cat.cores[*i];
            row([tr!("neznámé požadavky", "unknown requirements"), e(), c.title.clone(), e(), tr!("viz návod jádra", "see the core's readme"), e(), e(), c.url.clone()]);
        }
        for n in &self.zips {
            row(["zip".into(), n.zip.clone(), n.games.join(", "), n.mame.clone(), n.parts.join(", "), n.others.join(", "), tr!("tvoje složka s ROM", "your ROM folder"), n.link.clone().unwrap_or_else(|| licence(false))]);
        }
        o
    }
}
