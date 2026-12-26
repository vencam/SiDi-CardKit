//! Vloží do exe ikonu a údaje o verzi. Překladač zdrojů Windows není potřeba,
//! soubor .res se tu složí přímo a sestavovací program ho umí přečíst.
#[path = "src/icon.rs"]
mod icon;

fn u16s(v: &mut Vec<u8>, x: &[u16]) {
    x.iter().for_each(|n| v.extend(n.to_le_bytes()));
}
fn u32s(v: &mut Vec<u8>, x: &[u32]) {
    x.iter().for_each(|n| v.extend(n.to_le_bytes()));
}
fn align(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

fn resource(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    align(out);
    u32s(out, &[data.len() as u32, 32]);
    u16s(out, &[0xFFFF, kind, 0xFFFF, id]);
    u32s(out, &[0]);
    u16s(out, &[0x1030, 0x0409]);
    u32s(out, &[0, 0]);
    out.extend(data);
    align(out);
}

/// Obrázek ikony: hlavička BMP, řádky odspodu v BGRA a maska průhlednosti.
fn image(n: usize) -> Vec<u8> {
    let (px, mut v) = (icon::draw(n), Vec::new());
    u32s(&mut v, &[40, n as u32, 2 * n as u32, 1 | 32 << 16, 0, 0, 0, 0, 0, 0]);
    for y in (0..n).rev() {
        px[y * n * 4..(y + 1) * n * 4].chunks(4).for_each(|p| v.extend([p[2], p[1], p[0], p[3]]));
    }
    for y in (0..n).rev() {
        let mut row = vec![0u8; n.div_ceil(32) * 4];
        for x in (0..n).filter(|x| px[(y * n + x) * 4 + 3] == 0) {
            row[x / 8] |= 0x80 >> (x % 8);
        }
        v.extend(row);
    }
    v
}

/// Uzel údajů o verzi: délka, délka hodnoty, druh, název, hodnota, podřízené uzly.
fn node(name: &str, value: &[u8], text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let mut v = Vec::new();
    u16s(&mut v, &[0, if text { value.len() / 2 } else { value.len() } as u16, text as u16]);
    u16s(&mut v, &name.encode_utf16().chain([0]).collect::<Vec<_>>());
    align(&mut v);
    v.extend(value);
    for c in children {
        align(&mut v);
        v.extend(c);
    }
    let n = (v.len() as u16).to_le_bytes();
    v[..2].copy_from_slice(&n);
    v
}

fn version() -> Vec<u8> {
    let ver = std::env::var("CARGO_PKG_VERSION").unwrap();
    let n: Vec<u32> = ver.split('.').map(|x| x.parse().unwrap_or(0)).collect();
    let (hi, lo) = (n[0] << 16 | n[1], n[2] << 16);
    let mut fixed = Vec::new();
    u32s(&mut fixed, &[0xFEEF04BD, 0x10000, hi, lo, hi, lo, 0x3F, 0, 0x40004, 1, 0, 0, 0]);
    let text = |k: &str, t: &str| {
        let mut b = Vec::new();
        u16s(&mut b, &t.encode_utf16().chain([0]).collect::<Vec<_>>());
        node(k, &b, true, &[])
    };
    let strings = [text("CompanyName", "WMS"), text("FileDescription", "SiDi CardKit"), text("FileVersion", &ver), text("OriginalFilename", "SiDi-CardKit.exe"), text("ProductName", "SiDi CardKit"), text("ProductVersion", &ver)];
    let mut lang = Vec::new();
    u16s(&mut lang, &[0x0409, 1200]);
    node("VS_VERSION_INFO", &fixed, false, &[
        node("StringFileInfo", &[], true, &[node("040904B0", &[], true, &strings)]),
        node("VarFileInfo", &[], true, &[node("Translation", &lang, false, &[])]),
    ])
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon.rs");
    if std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    let mut res = Vec::new();
    // Povinný prázdný záznam na začátku.
    u32s(&mut res, &[0, 32, 0xFFFF, 0xFFFF, 0, 0, 0, 0]);
    let sizes = [16usize, 20, 24, 32, 40, 48, 64, 96, 128, 256];
    let mut group = Vec::new();
    u16s(&mut group, &[0, 1, sizes.len() as u16]);
    for (i, n) in sizes.into_iter().enumerate() {
        let img = image(n);
        // 256 se zapisuje jako nula.
        group.extend([n as u8, n as u8, 0, 0]);
        u16s(&mut group, &[1, 32]);
        u32s(&mut group, &[img.len() as u32]);
        u16s(&mut group, &[i as u16 + 1]);
        resource(&mut res, 3, i as u16 + 1, &img);
    }
    resource(&mut res, 14, 1, &group);
    resource(&mut res, 16, 1, &version());
    let file = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("aplikace.res");
    std::fs::write(&file, res).unwrap();
    println!("cargo:rustc-link-arg-bins={}", file.display());
}
