use std::fs;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/mirukana.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let ico_path = Path::new("assets/mirukana.ico");
        if !ico_path.exists() {
            if let Some(parent) = ico_path.parent() {
                fs::create_dir_all(parent).expect("create assets directory");
            }
            let ico_bytes = generate_mirukana_ico();
            fs::write(ico_path, ico_bytes).expect("write assets/mirukana.ico");
        }

        compile_windows_resources();
    }
}

#[cfg(windows)]
fn compile_windows_resources() {
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/mirukana.ico");
    res.set("ProductName", "Mirukana");
    res.set("FileDescription", "Mirukana - Japanese Immersion Anime Streaming");
    res.set("CompanyName", "KikenZozo");
    res.set("LegalCopyright", "Copyright (c) 2026 KikenZozo (MIT License)");
    res.set("OriginalFilename", "Mirukana.exe");
    res.compile().expect("compile Windows resources");
}

#[cfg(not(windows))]
fn compile_windows_resources() {}

fn generate_mirukana_ico() -> Vec<u8> {
    const SIZES: [u32; 5] = [16, 32, 48, 64, 128];
    let count = SIZES.len() as u16;

    let mut images: Vec<(u32, Vec<u8>)> = Vec::with_capacity(SIZES.len());
    for &sz in &SIZES {
        images.push((sz, build_dib_bmp(sz)));
    }

    let mut out = Vec::new();
    // ICONDIR (6 bytes)
    out.extend_from_slice(&0u16.to_le_bytes()); // reserved
    out.extend_from_slice(&1u16.to_le_bytes()); // type = 1 (icon)
    out.extend_from_slice(&count.to_le_bytes());

    let mut offset: u32 = 6 + (SIZES.len() as u32) * 16;
    for (sz, data) in &images {
        let dim = if *sz >= 256 { 0u8 } else { *sz as u8 };
        out.push(dim); // bWidth
        out.push(dim); // bHeight
        out.push(0);   // bColorCount
        out.push(0);   // bReserved
        out.extend_from_slice(&1u16.to_le_bytes());  // wPlanes
        out.extend_from_slice(&32u16.to_le_bytes()); // wBitCount
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }

    for (_, data) in images {
        out.extend_from_slice(&data);
    }
    out
}

fn build_dib_bmp(size: u32) -> Vec<u8> {
    let and_stride = ((size.div_ceil(32)) * 4) as usize;
    let xor_bytes = (size * size * 4) as usize;
    let and_bytes = and_stride * (size as usize);

    let mut buf = Vec::with_capacity(40 + xor_bytes + and_bytes);
    // BITMAPINFOHEADER (40 bytes)
    buf.extend_from_slice(&40u32.to_le_bytes());
    buf.extend_from_slice(&(size as i32).to_le_bytes());
    buf.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // biHeight = 2 * size for XOR + AND
    buf.extend_from_slice(&1u16.to_le_bytes());                 // biPlanes
    buf.extend_from_slice(&32u16.to_le_bytes());                // biBitCount
    buf.extend_from_slice(&0u32.to_le_bytes());                 // biCompression (BI_RGB)
    buf.extend_from_slice(&((xor_bytes + and_bytes) as u32).to_le_bytes());
    buf.extend_from_slice(&0i32.to_le_bytes());
    buf.extend_from_slice(&0i32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());

    let scale = 64.0 / (size as f32);
    // Bottom-up BGRA pixels
    for y_rev in 0..size {
        let y = size - 1 - y_rev;
        for x in 0..size {
            let fx = (x as f32 + 0.5) * scale;
            let fy = (y as f32 + 0.5) * scale;
            let nx = fx / 64.0;
            let ny = fy / 64.0;

            let half = 28.0f32;
            let rad = 14.0f32;
            let dx = (fx - 32.0).abs() - (half - rad);
            let dy = (fy - 32.0).abs() - (half - rad);
            let outside = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - rad;
            let aa_px = scale.max(1.0) * 0.5;
            let alpha_bg = ((aa_px - outside) / (aa_px * 2.0)).clamp(0.0, 1.0);

            let t = (nx * 0.65 + ny * 0.55).clamp(0.0, 1.0);
            let mut r = 82.0 * (1.0 - t) + 232.0 * t;
            let mut g = 114.0 * (1.0 - t) + 104.0 * t;
            let mut b = 244.0 * (1.0 - t) + 148.0 * t;

            let in_play = point_in_triangle_aa(fx, fy, (24.0, 18.0), (24.0, 46.0), (47.0, 32.0), aa_px);
            if in_play > 0.0 {
                r = r * (1.0 - in_play) + 255.0 * in_play;
                g = g * (1.0 - in_play) + 255.0 * in_play;
                b = b * (1.0 - in_play) + 255.0 * in_play;
            }

            buf.push(b.round() as u8);
            buf.push(g.round() as u8);
            buf.push(r.round() as u8);
            buf.push((alpha_bg * 255.0).round() as u8);
        }
    }

    buf.resize(buf.len() + and_bytes, 0u8);
    buf
}

fn point_in_triangle_aa(
    px: f32,
    py: f32,
    a: (f32, f32),
    b: (f32, f32),
    c: (f32, f32),
    aa_px: f32,
) -> f32 {
    let edge = |p0: (f32, f32), p1: (f32, f32)| -> f32 {
        let ex = p1.0 - p0.0;
        let ey = p1.1 - p0.1;
        let len = ex.hypot(ey).max(1.0);
        ((px - p0.0) * ey - (py - p0.1) * ex) / len
    };
    let d1 = edge(a, b);
    let d2 = edge(b, c);
    let d3 = edge(c, a);
    let signed_dist = d1.min(d2).min(d3);
    (signed_dist + aa_px).clamp(0.0, 1.0)
}
