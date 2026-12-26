//! Porovnání s výsledky oficiálního nástroje mra (soubory v tests/mra pocházejí z mist-devel/mra-tools-c).
use cardkit::mra::*;
use std::path::Path;

fn set_for(r: &Rom) -> RomSet {
    let mut s = RomSet::default();
    for z in &r.zips {
        if let Ok(v) = list_zip(Path::new("tests/mra").join(z).as_path()) {
            s.files.extend(v);
        }
    }
    s
}

fn check_rom(file: &str) {
    let m = Mra::parse(&std::fs::read(format!("tests/mra/{file}.mra")).unwrap()).unwrap();
    let r = m.roms.iter().find(|r| r.index == 0).unwrap();
    let (rom, _) = build_rom(r, &set_for(r)).unwrap();
    let want = std::fs::read(format!("tests/mra/results/{}.rom", m.rom_base(file))).unwrap();
    assert!(rom == want, "{file}: jiný obsah ({} proti {} bajtům)", rom.len(), want.len());
}

macro_rules! roms { ($($n:ident $f:literal),*) => { $(#[test] fn $n() { check_rom($f) })* } }
roms!(embedded "test_embedded_data", md5_mismatch "test_md5_mismatch", offset_length "test_offset_length", repeat "test_repeat",
      interleaved "test_interleaved_part", mister_interleave "test_mister_interleave", endianess "test_endianess",
      by_crc "test_select_by_crc", multi_zips "test_multi_zips", patch "test_patch");

#[test]
fn arcs() {
    let mut n = 0;
    for f in ["test_arc", "test_arc_page", "test_arc_no_rom", "test_arc_no_defaults"] {
        let m = Mra::parse(&std::fs::read(format!("tests/mra/{f}.mra")).unwrap()).unwrap();
        let want = std::fs::read_to_string(format!("tests/mra/results/{}", m.arc_file(f))).unwrap_or_else(|e| panic!("{f}: {} {e}", m.arc_file(f)));
        // Oficiální nástroj u chybného přepínače zapíše „(null)“, my ho vynecháme.
        let want: String = want.lines().filter(|l| !l.contains("(null)")).map(|l| format!("{l}\n")).collect();
        assert_eq!(m.arc(&m.rom_base(f), None), want, "{f}");
        n += 1;
    }
    assert_eq!(n, 4);
}
