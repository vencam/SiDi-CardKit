// Ikona aplikace: SD karta s herním ovladačem. Kreslí se výpočtem, aby byla ostrá v každé velikosti.
// Soubor používá okno aplikace i build.rs, proto na ničem nezávisí.

/// Čtvercový obrázek n × n v RGBA.
pub fn draw(n: usize) -> Vec<u8> {
    const S: usize = 6;
    let mut out = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let (mut c, mut a) = ([0f32; 3], 0f32);
            for k in 0..S * S {
                let at = |p: usize, s: usize| (p as f32 + (s as f32 + 0.5) / S as f32) / n as f32;
                if let Some(q) = point(at(x, k % S), at(y, k / S)) {
                    a += 1.0;
                    (0..3).for_each(|i| c[i] += q[i]);
                }
            }
            for v in c {
                out.push(if a > 0.0 { (v / a).round() as u8 } else { 0 });
            }
            out.push((a * 255.0 / (S * S) as f32).round() as u8);
        }
    }
    out
}

/// Leží bod v zaobleném obdélníku?
fn inside(x: f32, y: f32, (l, t, r, b): (f32, f32, f32, f32), round: f32) -> bool {
    let dx = (l + round - x).max(x - r + round).max(0.0);
    let dy = (t + round - y).max(y - b + round).max(0.0);
    dx * dx + dy * dy <= round * round
}

fn point(x: f32, y: f32) -> Option<[f32; 3]> {
    let cut = x - y > 0.61;
    if !inside(x, y, (0.12, 0.03, 0.88, 0.97), 0.09) || cut {
        return None;
    }
    if (0..4).any(|i| inside(x, y, (0.21 + 0.125 * i as f32, 0.11, 0.295 + 0.125 * i as f32, 0.29), 0.015)) {
        return Some([255.0, 205.0, 104.0]);
    }
    if inside(x, y, (0.2, 0.39, 0.8, 0.87), 0.08) {
        let pad = inside(x, y, (0.255, 0.585, 0.495, 0.675), 0.02) || inside(x, y, (0.33, 0.51, 0.42, 0.75), 0.02);
        let dot = |cx: f32, cy: f32| (x - cx).powi(2) + (y - cy).powi(2) <= 0.056f32.powi(2);
        return Some(if pad { [238.0, 243.0, 250.0] } else if dot(0.585, 0.695) { [255.0, 205.0, 104.0] } else if dot(0.695, 0.565) { [255.0, 122.0, 112.0] } else { [18.0, 26.0, 38.0] });
    }
    let k = y;
    Some([86.0 - 54.0 * k, 232.0 - 72.0 * k, 208.0 - 62.0 * k])
}
