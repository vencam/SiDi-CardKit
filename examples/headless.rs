//! Zkouška bez okna: headless <analyze|create|verify> <SiDi|SiDi128> <složka karty> [složka s ROM]
//! `analyze` a `verify` jen čtou. `verify` složí hry ze zipů v paměti a porovná je s ROM na kartě.
use cardkit::{card, catalog, config::*, games::*, github::*, import::import, mra, plan::*, Progress};
use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    cardkit::set_czech(true);
    let a: Vec<String> = std::env::args().skip(1).collect();
    let board = if a[1] == "SiDi" { Board::SiDi } else { Board::SiDi128 };
    let root = PathBuf::from(&a[2]);
    let data = data_dir();
    let (cfg, p) = (Config::load(&data)?, Progress::silent());
    let hub = Hub::new(&data)?;
    let t = std::time::Instant::now();
    let cat = catalog::build(&cfg, &hub, board, &p)?;
    println!("katalog {:?}: jader {}, her {}, firmware {:?}, poznámky {:?}", t.elapsed(), cat.cores.len(), cat.games.len(),
        cat.firmware.as_ref().map(|f| (f.version, f.step.as_ref().map(|s| s.0))), cat.notes);
    let c = card::compare(card::read(&root, None, &p)?, &cat);
    println!("karta {:?}: deska {:?}, fs {}, souborů {}, jader {}, menu {:?}, firmware {:?}, bez atributu {:?}", t.elapsed(), c.raw.board, c.raw.fs,
        c.raw.files.len(), c.cores.len(), c.menu_ok, c.firmware, c.raw.hidden_dirs);
    let mut n = std::collections::BTreeMap::new();
    for x in &c.cores {
        *n.entry(format!("{:?}", x.status)).or_insert(0) += 1;
    }
    println!("stavy {n:?}");
    let folders: Vec<PathBuf> = a.get(3).map(PathBuf::from).into_iter().collect();
    let lib = Library::scan(&folders, Some(&c), &data.join("cache").join("archivy"), &Library::wanted(&cat), &p)?;
    if !lib.problems.is_empty() { println!("nečitelné: {:?}", lib.problems); }
    println!("falešné zipy {}: {:?}", lib.fakes.len(), lib.fakes);
    let st = evaluate(&cat, Some(&c), &lib, &p)?;
    let cnt = |f: fn(&GameState) -> bool| st.iter().filter(|s| f(s)).count();
    println!("zipů {}, hry: na kartě {}, vadné {}, připravené {}, chybí {}", lib.len(), cnt(|s| matches!(s, GameState::Installed(_))), cnt(|s| matches!(s, GameState::Outdated { .. })), cnt(|s| matches!(s, GameState::Ready(_))),
        cnt(|s| matches!(s, GameState::Missing { .. })));
    match a[0].as_str() {
        "analyze" => {
            for x in c.cores.iter().filter(|x| x.status != card::Status::Current).take(60) {
                println!("  {} {:?} -> {:?}", x.path, x.status, x.core.map(|i| &cat.cores[i].title));
            }
            let miss: Vec<_> = cat.cores.iter().enumerate().filter(|(i, k)| !k.variant && !c.cores.iter().any(|x| x.core == Some(*i))).map(|x| x.1.title.as_str()).collect();
            println!("nová: {miss:?}");
            for x in needs(&cfg, &cat, &st, &lib, false, &Default::default()).iter().take(8) {
                println!("  chybí {} (MAME {}) {:?} {:?} {:?}", x.zip, x.mame, x.games, x.parts.len(), x.link);
            }
            for (g, s) in cat.games.iter().zip(&st) { if let GameState::Outdated { have, want } = s { println!("  vadná {} {have} -> {want}", g.file); } }
            for (k, r) in missing_system(&cfg, &cat, Some(&c), &|_| true) {
                println!("  systém {}: {}", k.title, r.file);
            }
        }
        "verify" => {
            let (mut same, mut diff, mut err, mut arc_same, mut arc_diff) = (0, vec![], vec![], 0, vec![]);
            let mut rd = Reader::default();
            for (g, s) in cat.games.iter().zip(&st) {
                if !matches!(s, GameState::Installed(_)) || g.system { continue; }
                let set = rd.set(&lib, g);
                let Some(r) = g.mra.main_rom(&set) else { continue };
                if !mra::missing_parts(r, &set).is_empty() { continue; }
                let base = g.mra.rom_base(&g.file);
                let Some((rel, _)) = c.raw.files.get(&format!("arcade/{base}.rom").to_lowercase()) else { continue };
                match mra::build_rom(r, &set) {
                    Ok((d, _)) if git_sha(&d) == git_sha_file(&root.join(rel))? => same += 1,
                    Ok((d, _)) => diff.push(format!("{} {} {}", g.file, d.len(), root.join(rel).metadata()?.len())),
                    Err(e) => err.push(format!("{}: {e:#}", g.file)),
                }
                if let Some((rel, _)) = c.raw.files.get(&format!("arcade/{}", g.mra.arc_file(&g.file)).to_lowercase()) {
                    if std::fs::read_to_string(root.join(rel)).unwrap_or_default().replace("\r\n", "\n") == g.mra.arc(&base, None) { arc_same += 1 } else { arc_diff.push(rel.clone()) }
                }
            }
            println!("ROM stejných {same}, jiných {} {:#?}, chyb {} {:?}", diff.len(), &diff[..diff.len().min(12)], err.len(), &err[..err.len().min(12)]);
            println!("ARC stejných {arc_same}, jiných {} {:?}", arc_diff.len(), &arc_diff[..arc_diff.len().min(12)]);
        }
        "create" => {
            // Zápis jen do složky, nikdy do kořene jednotky.
            anyhow::ensure!(root.parent().is_some(), "create funguje jen na cvičné složce");
            let mut s = Selection { menu: true, firmware: FirmwareChoice::Latest, ini: Some(false), ..Default::default() };
            s.cores = (0..cat.cores.len()).filter(|i| !cat.cores[*i].variant && !["BBC", "QL"].contains(&cat.cores[*i].folder.as_str())
                && (c.cores.is_empty() || c.cores.iter().any(|x| x.core == Some(*i)))).collect();
            s.games = st.iter().enumerate().filter(|x| matches!(x.1, GameState::Ready(_))).map(|x| x.0).collect();
            let pl = make(&cfg, &cat, &c, &st, &s);
            println!("plán: zápisů {}, her {}, {} B, atributy {:?}, poznámky {:?}", pl.writes.len(), pl.games.len(), pl.bytes(), pl.system_dirs, pl.notes);
            for w in pl.writes.iter().filter(|w| w.overwrites || w.replaces.is_some()) { println!("  přepis {} (místo {:?})", w.dest, w.replaces); }
            println!("{:#?}", execute(&data, &hub, &cat, &c, &lib, &pl, &p)?);
        }
        // plan jen vypíše, co by se dělo. update aktualizuje cvičnou složku jako výchozí výběr v okně.
        "plan" | "update" => {
            let mut s = Selection { firmware: FirmwareChoice::Latest, ..Default::default() };
            s.cores = c.cores.iter().filter(|x| x.status != card::Status::Current).filter_map(|x| x.core).collect();
            let pl = make(&cfg, &cat, &c, &st, &s);
            println!("plán: jader {}, zápisů {}, her {} (obnovených {}), {} B, poznámky {:?}", s.cores.len(), pl.writes.len(), pl.games.len(), pl.refreshed, pl.bytes(), pl.notes);
            let known: std::collections::HashSet<String> = cat.games.iter().map(|g| g.mra.arc_file(&g.file).to_lowercase()).collect();
            let orphan: Vec<_> = c.raw.files.keys().filter(|k| k.ends_with(".arc") && !known.contains(k.rsplit('/').next().unwrap())).collect();
            println!("přejmenované: {} {:?}", pl.renamed.len(), pl.renamed.iter().take(6).map(|x| (&cat.games[x.0].file, &x.1)).collect::<Vec<_>>());
            println!("ARC, které katalog nezná: {} {:?}", orphan.len(), &orphan[..orphan.len().min(40)]);
            if a[0] == "update" {
                anyhow::ensure!(root.parent().is_some(), "update funguje jen na cvičné složce");
                for w in &pl.writes { println!("  {} (místo {:?}, přepis {})", w.dest, w.replaces, w.overwrites); }
                println!("{:#?}", execute(&data, &hub, &cat, &c, &lib, &pl, &p)?);
            }
        }
        // missing <deska> <karta> <výstup .txt nebo .csv>: kartu jen čte
        "broken" => for (g, s) in cat.games.iter().zip(&st) {
            if let GameState::Missing { broken: true, zips, parts } = s { println!("! {} ({}) alt {} {zips:?} chybí částí {}", g.file, g.mra.rom_base(&g.file), g.alternative, parts.len()); }
        },
        // Co by šlo smazat, jen výpis do souboru.
        "contents" => {
            let t = std::time::Instant::now();
            let k = cardkit::remove::list(&cfg, &cat, &c, &lib.fake_files, &p)?;
            println!("obsah {} za {:?}", k.things.len(), t.elapsed());
            let t = std::time::Instant::now();
            let pl = k.plan(&(0..k.things.len()).collect());
            println!("plán všeho {} souborů za {:?}", pl.files.len(), t.elapsed());
            let v: Vec<String> = k.things.iter().flat_map(|t| t.files.iter().map(move |f| format!("{:?}\t{}\t{}\t{}", t.kind, t.system, f.1, f.0))).collect();
            std::fs::write(&a[4], v.join("\n"))?;
        }
        "ready" => for (g, s) in cat.games.iter().zip(&st) {
            if let GameState::Ready(_) = s { println!("+ {}", g.file); }
            if let GameState::Outdated { .. } = s { println!("~ {}", g.file); }
        },
        "missing" => {
            let m = cardkit::missing::collect(&cfg, &cat, &c, &st, &lib, &Default::default(), false, &Default::default());
            println!("jádra {}, soubory {}, BIOSy {}, neznámá {}, zipy {}", m.cores.len(), m.support.len(), m.system.len(), m.unknown.len(), m.zips.len());
            std::fs::write(&folders[0], if a[3].ends_with(".csv") { m.csv(&cat) } else { m.text(&cat, &Default::default(), a[3].contains("sehnat")) })?;
        }
        // import <deska> <cvičná karta> <složka s hrami>
        "import" => {
            anyhow::ensure!(root.parent().is_some(), "import funguje jen na cvičné složce");
            let im = import(&cfg, &folders[0], &root, &Library::wanted(&cat), &data.join("cache").join("hry"), &p)?;
            let mut im = im;
            // Další parametry: přípona=systém pro soubory, které patří víc systémům.
            for a in &a[4.min(a.len())..] {
                let Some((e, s)) = a.split_once('=') else { continue };
                let s = cfg.game_systems.iter().position(|x| x.dir == s);
                for k in 0..im.groups.len() { if im.groups[k].ext == e { im.choose(&cfg, k, s, &root, &p)?; } }
            }
            for g in &im.groups { println!("? {}: .{} {}x, možnosti {:?}", g.place, g.ext, g.count, g.options.iter().map(|s| &cfg.game_systems[*s].dir).collect::<Vec<_>>()); }
            let copies = im.copies();
            for x in &copies { println!("  {} {}", x.rel, x.size); }
            println!("na kartě {}, arkády {}, nezařazené {:?}, potíže {:?}", im.items.iter().filter(|x| x.present).count(), im.arcade, im.unknown, im.problems);
            let pl = make(&cfg, &cat, &c, &st, &Selection { copies, ..Default::default() });
            println!("{:?}", execute(&data, &hub, &cat, &c, &lib, &pl, &p)?);
        }
        _ => anyhow::bail!("neznámý příkaz"),
    }
    println!("celkem {:?}", t.elapsed());
    Ok(())
}
