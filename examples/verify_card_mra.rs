//! Složí hry podle popisů MRA uložených na kartě a porovná je s ROM a ARC tamtéž. Jen čte.
use cardkit::{github::*, mra::*};
use std::{collections::HashMap, path::PathBuf};
fn main() -> anyhow::Result<()> {
    let dir = PathBuf::from(std::env::args().nth(1).unwrap());
    let mut files = HashMap::new();
    let mut st = vec![dir];
    while let Some(d) = st.pop() {
        for e in std::fs::read_dir(d)?.flatten() {
            if e.file_type()?.is_dir() { st.push(e.path()) } else { files.entry(e.file_name().to_string_lossy().to_lowercase()).or_insert_with(Vec::new).push(e.path()); }
        }
    }
    let (mut same, mut diff, mut skip, mut arcs, mut arcd) = (0, vec![], 0, 0, vec![]);
    for (n, ps) in files.iter().filter(|x| x.0.ends_with(".mra")) {
        let p = &ps[0];
        let file = p.file_stem().unwrap().to_string_lossy().to_string();
        let Ok(m) = Mra::parse(&std::fs::read(p)?) else { println!("nečitelné {n}"); continue };
        let mut set = RomSet::default();
        for z in m.roms.iter().flat_map(|r| &r.zips) {
            if let Some(z) = files.get(&z.to_lowercase()) { set.files.extend(list_zip(z[0].as_path()).unwrap_or_default()) }
        }
        let base = m.rom_base(&file);
        let (Some(r), Some(have), Some(ha)) = (m.main_rom(&set), files.get(&format!("{base}.rom").to_lowercase()), files.get(&m.arc_file(&file).to_lowercase())) else { skip += 1; continue };
        if !missing_parts(r, &set).is_empty() { skip += 1; continue }
        match build_rom(r, &set) {
            Ok((d, w)) => { let s = git_sha(&d); if have.iter().any(|h| git_sha_file(h).ok().as_deref() == Some(&s)) { same += 1 } else { diff.push(format!("{file} [{base}] {} {:?} {w:?}", d.len(), have.iter().map(|h| h.metadata().unwrap().len()).collect::<Vec<_>>())) } }
            Err(e) => diff.push(format!("{file} CHYBA {e:#}")),
        }
        let a = m.arc(&base, None);
        let t: Vec<String> = ha.iter().map(|h| String::from_utf8_lossy(&std::fs::read(h).unwrap()).replace("\r\n", "\n")).collect();
        if t.contains(&a) { arcs += 1 } else { arcd.push((file, a, t[0].clone())) }
    }
    println!("ROM stejných {same}, jiných {}, bez podkladů {skip}\n{:#?}", diff.len(), &diff[..diff.len().min(40)]);
    println!("ARC stejných {arcs}, jiných {}", arcd.len());
    for (f, a, t) in arcd.iter().take(12) {
        println!("== {f}");
        let (x, y): (Vec<_>, Vec<_>) = (a.lines().collect(), t.lines().collect());
        for l in x.iter().filter(|l| !y.contains(l)) { println!("  my   {l}") }
        for l in y.iter().filter(|l| !x.contains(l)) { println!("  karta {l}") }
    }
    Ok(())
}
