//! Décodage d'images (PNG, JPEG, GIF, BMP) vers des pixels 0xAARRGGBB.
//!
//! Les dimensions et le volume décodé sont bornés : une image trop grande
//! est réduite, une image trop lourde est refusée.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

pub const MAX_COTE: u32 = 1024;
pub const MAX_PIXELS: usize = 250_000;
pub const MAX_OCTETS: usize = 2 << 20;
pub const MAX_IMAGES: usize = 18;
/// Au-delà, on refuse avant d'allouer le tampon de décodage.
pub const MAX_DECODE_PIXELS: usize = 2_000_000;

#[derive(Clone)]
pub struct Image {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}

#[derive(Default)]
pub struct Catalogue {
    pub par_url: Vec<(String, Option<Arc<Image>>)>,
}

impl Catalogue {
    pub fn vide() -> Self {
        Self { par_url: Vec::new() }
    }

    pub fn trouver(&self, url: &str) -> Option<&Image> {
        self.par_url.iter().find(|(u, _)| u == url).and_then(|(_, i)| i.as_deref())
    }
}

pub fn est_image(d: &[u8]) -> bool {
    d.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
        || d.starts_with(&[0xFF, 0xD8, 0xFF])
        || d.starts_with(b"GIF87a")
        || d.starts_with(b"GIF89a")
        || d.starts_with(b"BM")
}

fn pixels_ok(w: u32, h: u32) -> bool {
    w > 0 && h > 0 && (w as usize).saturating_mul(h as usize) <= MAX_DECODE_PIXELS
}

fn tampon_u32(n: usize) -> Option<Vec<u32>> {
    let mut px = Vec::new();
    px.try_reserve_exact(n).ok()?;
    px.resize(n, 0);
    Some(px)
}

/// Première URL d'un attribut `src` ou `srcset`.
pub fn url_image(src: Option<&str>, srcset: Option<&str>) -> Option<String> {
    if let Some(s) = src.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(String::from(s));
    }
    let s = srcset?.trim();
    let premier = s.split(',').next()?.trim();
    let u = premier.split_whitespace().next()?.trim();
    if u.is_empty() { None } else { Some(String::from(u)) }
}

/// Extrait la première `url(...)` d'une valeur CSS.
pub fn url_css(v: &str) -> Option<String> {
    let i = v.find("url(")?;
    let reste = v[i + 4..].trim_start();
    let (q, corps) = match reste.as_bytes().first() {
        Some(b'"') => (Some(b'"'), &reste[1..]),
        Some(b'\'') => (Some(b'\''), &reste[1..]),
        _ => (None, reste),
    };
    let fin = if let Some(q) = q {
        corps.as_bytes().iter().position(|&c| c == q)?
    } else {
        corps.find(')')?
    };
    let u = corps[..fin].trim();
    if u.is_empty() || u.starts_with("data:") && u.len() > MAX_OCTETS {
        None
    } else {
        Some(String::from(u))
    }
}

pub fn decoder(d: &[u8]) -> Option<Image> {
    if d.len() < 8 || d.len() > MAX_OCTETS {
        return None;
    }
    let img = if d.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        decoder_png(d)?
    } else if d.starts_with(&[0xFF, 0xD8, 0xFF]) {
        decoder_jpeg(d)?
    } else if d.starts_with(b"GIF87a") || d.starts_with(b"GIF89a") {
        decoder_gif(d)?
    } else if d.starts_with(b"BM") {
        decoder_bmp(d)?
    } else {
        return None;
    };
    if img.w == 0 || img.h == 0 || img.px.len() != (img.w as usize) * (img.h as usize) {
        return None;
    }
    Some(reduire(img))
}

fn reduire(img: Image) -> Image {
    let (w, h) = (img.w, img.h);
    if w <= MAX_COTE && h <= MAX_COTE && (w as usize) * (h as usize) <= MAX_PIXELS {
        return img;
    }
    let mut nw = w.min(MAX_COTE);
    let mut nh = h.min(MAX_COTE);
    if (nw as usize) * (nh as usize) > MAX_PIXELS {
        while (nw as usize) * (nh as usize) > MAX_PIXELS && (nw > 1 || nh > 1) {
            nw = (nw * 3 / 4).max(1);
            nh = (nh * 3 / 4).max(1);
        }
    }
    let Some(mut px) = tampon_u32((nw as usize) * (nh as usize)) else {
        return img;
    };
    for y in 0..nh {
        let sy = y * h / nh;
        for x in 0..nw {
            let sx = x * w / nw;
            px[(y * nw + x) as usize] = img.px[(sy * w + sx) as usize];
        }
    }
    Image { w: nw, h: nh, px }
}

fn decoder_jpeg(d: &[u8]) -> Option<Image> {
    let (w, h, px8) = {
        let mut dec = zune_jpeg::JpegDecoder::new(d);
        dec.decode_headers().ok()?;
        let info = dec.info()?;
        let w = info.width as u32;
        let h = info.height as u32;
        if !pixels_ok(w, h) {
            return None;
        }
        (w, h, dec.decode().ok()?)
    };
    let n = (w as usize) * (h as usize);
    let comps = px8.len() / n.max(1);
    let mut px = tampon_u32(n)?;
    match comps {
        1 => {
            for i in 0..n {
                let g = px8[i] as u32;
                px[i] = 0xFF00_0000 | (g << 16) | (g << 8) | g;
            }
        }
        3 => {
            for i in 0..n {
                let r = px8[i * 3] as u32;
                let g = px8[i * 3 + 1] as u32;
                let b = px8[i * 3 + 2] as u32;
                px[i] = 0xFF00_0000 | (r << 16) | (g << 8) | b;
            }
        }
        4 => {
            for i in 0..n {
                let r = px8[i * 4] as u32;
                let g = px8[i * 4 + 1] as u32;
                let b = px8[i * 4 + 2] as u32;
                let a = px8[i * 4 + 3] as u32;
                px[i] = (a << 24) | (r << 16) | (g << 8) | b;
            }
        }
        _ => return None,
    }
    Some(Image { w, h, px })
}

fn decoder_bmp(d: &[u8]) -> Option<Image> {
    if d.len() < 54 {
        return None;
    }
    let u16 = |o: usize| u16::from_le_bytes([d[o], d[o + 1]]);
    let i32 = |o: usize| i32::from_le_bytes(d[o..o + 4].try_into().unwrap());
    let u32 = |o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap());
    let off = u32(10) as usize;
    let w = i32(18);
    let hraw = i32(22);
    let bpp = u16(28);
    let comp = u32(30);
    if w <= 0 || hraw == 0 || (bpp != 24 && bpp != 32) || comp != 0 {
        return None;
    }
    let (w, h) = (w as u32, hraw.unsigned_abs());
    if !pixels_ok(w, h) {
        return None;
    }
    let stride = ((bpp as u32 * w + 31) / 32 * 4) as usize;
    let bas_haut = hraw > 0;
    let mut px = tampon_u32((w as usize) * (h as usize))?;
    for y in 0..h {
        let src_y = if bas_haut { h - 1 - y } else { y };
        let row = off + src_y as usize * stride;
        if row + (w as usize) * (bpp as usize / 8) > d.len() {
            return None;
        }
        for x in 0..w {
            let p = row + x as usize * (bpp as usize / 8);
            let b = d[p] as u32;
            let g = d[p + 1] as u32;
            let r = d[p + 2] as u32;
            let a = if bpp == 32 { d[p + 3] as u32 } else { 255 };
            px[(y * w + x) as usize] = (a << 24) | (r << 16) | (g << 8) | b;
        }
    }
    Some(Image { w, h, px })
}

// ---------------------------------------------------------------------------
// PNG
// ---------------------------------------------------------------------------

fn decoder_png(d: &[u8]) -> Option<Image> {
    let mut i = 8;
    let mut w = 0u32;
    let mut h = 0u32;
    let mut depth = 0u8;
    let mut ctype = 0u8;
    let mut interlace = 0u8;
    let mut palette = Vec::new();
    let mut trns = Vec::new();
    let mut idat = Vec::new();
    while i + 12 <= d.len() {
        let n = u32::from_be_bytes(d[i..i + 4].try_into().ok()?) as usize;
        if i + 12 + n > d.len() {
            return None;
        }
        let typ = &d[i + 4..i + 8];
        let data = &d[i + 8..i + 8 + n];
        match typ {
            b"IHDR" if n == 13 => {
                w = u32::from_be_bytes(data[0..4].try_into().ok()?);
                h = u32::from_be_bytes(data[4..8].try_into().ok()?);
                depth = data[8];
                ctype = data[9];
                if data[10] != 0 || data[11] != 0 {
                    return None;
                }
                interlace = data[12];
            }
            b"PLTE" => palette = data.to_vec(),
            b"tRNS" => trns = data.to_vec(),
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        i += 12 + n;
    }
    if !pixels_ok(w, h) || w > 4096 || h > 4096 || idat.is_empty() {
        return None;
    }
    if interlace > 1 {
        return None;
    }
    let brut = miniz_oxide::inflate::decompress_to_vec_zlib(&idat).ok()?;
    let px = if interlace == 0 {
        png_pixels(&brut, w, h, depth, ctype, &palette, &trns)?
    } else {
        png_adam7(&brut, w, h, depth, ctype, &palette, &trns)?
    };
    Some(Image { w, h, px })
}

fn png_bpp(depth: u8, ctype: u8) -> Option<usize> {
    let canaux = match ctype {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return None,
    };
    Some(((canaux * depth as usize) + 7) / 8)
}

fn png_stride(w: u32, depth: u8, ctype: u8) -> Option<usize> {
    let canaux = match ctype {
        0 | 3 => 1usize,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return None,
    };
    Some(((w as usize) * canaux * depth as usize + 7) / 8)
}

fn png_unfilter(brut: &[u8], h: u32, stride: usize, bpp: usize) -> Option<Vec<u8>> {
    let attendu = (h as usize) * (stride + 1);
    if brut.len() < attendu || stride == 0 {
        return None;
    }
    let mut out = Vec::new();
    let n = (h as usize).saturating_mul(stride);
    out.try_reserve_exact(n).ok()?;
    out.resize(n, 0);
    for y in 0..h as usize {
        let filtre = brut[y * (stride + 1)];
        let src = &brut[y * (stride + 1) + 1..y * (stride + 1) + 1 + stride];
        for x in 0..stride {
            let a = if x >= bpp { out[y * stride + x - bpp] } else { 0 };
            let b = if y > 0 { out[(y - 1) * stride + x] } else { 0 };
            let c = if y > 0 && x >= bpp { out[(y - 1) * stride + x - bpp] } else { 0 };
            let v = src[x];
            out[y * stride + x] = match filtre {
                0 => v,
                1 => v.wrapping_add(a),
                2 => v.wrapping_add(b),
                3 => v.wrapping_add(((a as u16 + b as u16) / 2) as u8),
                4 => v.wrapping_add(paeth(a, b, c)),
                _ => return None,
            };
        }
    }
    Some(out)
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (ia, ib, ic) = (a as i16, b as i16, c as i16);
    let p = ia + ib - ic;
    let (pa, pb, pc) = ((p - ia).abs(), (p - ib).abs(), (p - ic).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

fn echantillon(row: &[u8], x: u32, depth: u8, canal: usize, canaux: usize) -> u8 {
    match depth {
        8 => row[x as usize * canaux + canal],
        16 => row[(x as usize * canaux + canal) * 2],
        1 | 2 | 4 => {
            let ppb = 8 / depth as usize;
            let i = x as usize;
            let octet = row[i / ppb];
            let decal = 8 - depth as usize * (i % ppb + 1);
            let masque = (1u8 << depth) - 1;
            let v = (octet >> decal) & masque;
            if depth == 8 { v } else { (v as u16 * 255 / masque as u16) as u8 }
        }
        _ => 0,
    }
}

fn png_pixels(brut: &[u8], w: u32, h: u32, depth: u8, ctype: u8, pal: &[u8], trns: &[u8]) -> Option<Vec<u32>> {
    if !matches!(depth, 1 | 2 | 4 | 8 | 16) {
        return None;
    }
    if depth < 8 && !matches!(ctype, 0 | 3) {
        return None;
    }
    if depth == 16 && ctype == 3 {
        return None;
    }
    let stride = png_stride(w, depth, ctype)?;
    let bpp = png_bpp(depth, ctype)?.max(1);
    let raw = png_unfilter(brut, h, stride, bpp)?;
    let mut px = tampon_u32((w as usize) * (h as usize))?;
    for y in 0..h {
        let row = &raw[(y as usize) * stride..(y as usize + 1) * stride];
        for x in 0..w {
            let i = (y * w + x) as usize;
            px[i] = match ctype {
                0 => {
                    let g = echantillon(row, x, depth, 0, 1) as u32;
                    let mut a = 255u32;
                    if trns.len() >= 2 {
                        let t = if depth == 16 {
                            u16::from_be_bytes([trns[0], trns[1]])
                        } else {
                            trns[1] as u16
                        };
                        let v = if depth == 16 {
                            u16::from_be_bytes([row[x as usize * 2], row[x as usize * 2 + 1]])
                        } else {
                            echantillon(row, x, depth, 0, 1) as u16
                        };
                        if v == t {
                            a = 0;
                        }
                    }
                    (a << 24) | (g << 16) | (g << 8) | g
                }
                2 => {
                    let r = echantillon(row, x, depth, 0, 3) as u32;
                    let g = echantillon(row, x, depth, 1, 3) as u32;
                    let b = echantillon(row, x, depth, 2, 3) as u32;
                    let mut a = 255u32;
                    if trns.len() >= 6 {
                        let tr = u16::from_be_bytes([trns[0], trns[1]]);
                        let tg = u16::from_be_bytes([trns[2], trns[3]]);
                        let tb = u16::from_be_bytes([trns[4], trns[5]]);
                        let vr = if depth == 16 { u16::from_be_bytes([row[x as usize * 6], row[x as usize * 6 + 1]]) } else { r as u16 };
                        let vg = if depth == 16 { u16::from_be_bytes([row[x as usize * 6 + 2], row[x as usize * 6 + 3]]) } else { g as u16 };
                        let vb = if depth == 16 { u16::from_be_bytes([row[x as usize * 6 + 4], row[x as usize * 6 + 5]]) } else { b as u16 };
                        if vr == tr && vg == tg && vb == tb {
                            a = 0;
                        }
                    }
                    (a << 24) | (r << 16) | (g << 8) | b
                }
                3 => {
                    let idx = echantillon_index(row, x, depth) as usize;
                    if pal.len() < (idx + 1) * 3 {
                        return None;
                    }
                    let r = pal[idx * 3] as u32;
                    let g = pal[idx * 3 + 1] as u32;
                    let b = pal[idx * 3 + 2] as u32;
                    let a = trns.get(idx).copied().unwrap_or(255) as u32;
                    (a << 24) | (r << 16) | (g << 8) | b
                }
                4 => {
                    let g = echantillon(row, x, depth, 0, 2) as u32;
                    let a = echantillon(row, x, depth, 1, 2) as u32;
                    (a << 24) | (g << 16) | (g << 8) | g
                }
                6 => {
                    let r = echantillon(row, x, depth, 0, 4) as u32;
                    let g = echantillon(row, x, depth, 1, 4) as u32;
                    let b = echantillon(row, x, depth, 2, 4) as u32;
                    let a = echantillon(row, x, depth, 3, 4) as u32;
                    (a << 24) | (r << 16) | (g << 8) | b
                }
                _ => return None,
            };
        }
    }
    Some(px)
}

fn echantillon_index(row: &[u8], x: u32, depth: u8) -> u8 {
    match depth {
        8 => row[x as usize],
        1 | 2 | 4 => {
            let ppb = 8 / depth as usize;
            let i = x as usize;
            let octet = row[i / ppb];
            let decal = 8 - depth as usize * (i % ppb + 1);
            (octet >> decal) & ((1u8 << depth) - 1)
        }
        _ => 0,
    }
}

fn png_adam7(brut: &[u8], w: u32, h: u32, depth: u8, ctype: u8, pal: &[u8], trns: &[u8]) -> Option<Vec<u32>> {
    const PASSES: [(u32, u32, u32, u32); 7] = [
        (0, 0, 8, 8),
        (4, 0, 8, 8),
        (0, 4, 4, 8),
        (2, 0, 4, 4),
        (0, 2, 2, 4),
        (1, 0, 2, 2),
        (0, 1, 1, 2),
    ];
    let mut px = tampon_u32((w as usize) * (h as usize))?;
    let mut off = 0usize;
    for &(x0, y0, dx, dy) in &PASSES {
        let pw = if w > x0 { (w - x0 + dx - 1) / dx } else { 0 };
        let ph = if h > y0 { (h - y0 + dy - 1) / dy } else { 0 };
        if pw == 0 || ph == 0 {
            continue;
        }
        let stride = png_stride(pw, depth, ctype)?;
        let taille = (ph as usize) * (stride + 1);
        if off + taille > brut.len() {
            return None;
        }
        let part = png_pixels(&brut[off..off + taille], pw, ph, depth, ctype, pal, trns)?;
        off += taille;
        for y in 0..ph {
            for x in 0..pw {
                let dxp = x0 + x * dx;
                let dyp = y0 + y * dy;
                px[(dyp * w + dxp) as usize] = part[(y * pw + x) as usize];
            }
        }
    }
    Some(px)
}

// ---------------------------------------------------------------------------
// GIF (première image)
// ---------------------------------------------------------------------------

fn decoder_gif(d: &[u8]) -> Option<Image> {
    if d.len() < 13 {
        return None;
    }
    let w = u16::from_le_bytes([d[6], d[7]]) as u32;
    let h = u16::from_le_bytes([d[8], d[9]]) as u32;
    if !pixels_ok(w, h) {
        return None;
    }
    let packed = d[10];
    let mut i = 13;
    let mut gpal = Vec::new();
    if packed & 0x80 != 0 {
        let n = 3 * (2 << (packed & 7));
        if i + n > d.len() {
            return None;
        }
        gpal = d[i..i + n].to_vec();
        i += n;
    }
    let mut trans: Option<u8> = None;
    loop {
        if i >= d.len() {
            return None;
        }
        match d[i] {
            0x21 => {
                if i + 2 > d.len() {
                    return None;
                }
                let label = d[i + 1];
                i += 2;
                if label == 0xF9 && i + 6 <= d.len() && d[i] == 4 {
                    if d[i + 1] & 1 != 0 {
                        trans = Some(d[i + 4]);
                    }
                    i += 6;
                } else {
                    i = gif_skip_sous_blocs(d, i)?;
                }
            }
            0x2C => {
                if i + 10 > d.len() {
                    return None;
                }
                let left = u16::from_le_bytes([d[i + 1], d[i + 2]]) as u32;
                let top = u16::from_le_bytes([d[i + 3], d[i + 4]]) as u32;
                let iw = u16::from_le_bytes([d[i + 5], d[i + 6]]) as u32;
                let ih = u16::from_le_bytes([d[i + 7], d[i + 8]]) as u32;
                let ip = d[i + 9];
                i += 10;
                let pal = if ip & 0x80 != 0 {
                    let n = 3 * (2 << (ip & 7));
                    if i + n > d.len() {
                        return None;
                    }
                    let p = d[i..i + n].to_vec();
                    i += n;
                    p
                } else {
                    gpal.clone()
                };
                if pal.is_empty() || iw == 0 || ih == 0 {
                    return None;
                }
                let min_code = *d.get(i)? as usize;
                i += 1;
                let (lzw, ni) = gif_donnees(d, i)?;
                i = ni;
                let indices = gif_lzw(&lzw, min_code, (iw * ih) as usize)?;
                let interlace = ip & 0x40 != 0;
                let mut px = tampon_u32((w as usize) * (h as usize))?;
                let mut k = 0usize;
                let lignes: Vec<u32> = if interlace {
                    let mut v = Vec::new();
                    for y in (0..ih).step_by(8) {
                        v.push(y);
                    }
                    for y in (4..ih).step_by(8) {
                        v.push(y);
                    }
                    for y in (2..ih).step_by(4) {
                        v.push(y);
                    }
                    for y in (1..ih).step_by(2) {
                        v.push(y);
                    }
                    v
                } else {
                    (0..ih).collect()
                };
                for &yy in &lignes {
                    for x in 0..iw {
                        if k >= indices.len() {
                            break;
                        }
                        let idx = indices[k] as usize;
                        k += 1;
                        let dx = left + x;
                        let dy = top + yy;
                        if dx >= w || dy >= h || pal.len() < (idx + 1) * 3 {
                            continue;
                        }
                        let a = if trans == Some(idx as u8) { 0 } else { 255 };
                        let r = pal[idx * 3] as u32;
                        let g = pal[idx * 3 + 1] as u32;
                        let b = pal[idx * 3 + 2] as u32;
                        px[(dy * w + dx) as usize] = (a << 24) | (r << 16) | (g << 8) | b;
                    }
                }
                let _ = i;
                return Some(Image { w, h, px });
            }
            0x3B => return None,
            _ => return None,
        }
    }
}

fn gif_skip_sous_blocs(d: &[u8], mut i: usize) -> Option<usize> {
    loop {
        let n = *d.get(i)? as usize;
        i += 1;
        if n == 0 {
            return Some(i);
        }
        i = i.checked_add(n)?;
        if i > d.len() {
            return None;
        }
    }
}

fn gif_donnees(d: &[u8], mut i: usize) -> Option<(Vec<u8>, usize)> {
    let mut out = Vec::new();
    loop {
        let n = *d.get(i)? as usize;
        i += 1;
        if n == 0 {
            return Some((out, i));
        }
        if i + n > d.len() {
            return None;
        }
        out.extend_from_slice(&d[i..i + n]);
        i += n;
    }
}

fn gif_lzw(data: &[u8], min_code: usize, attendu: usize) -> Option<Vec<u8>> {
    if min_code < 2 || min_code > 8 {
        return None;
    }
    let clear = 1usize << min_code;
    let eoi = clear + 1;
    let mut code_len = min_code + 1;
    let mut dict: Vec<Vec<u8>> = (0..clear).map(|i| vec![i as u8]).collect();
    dict.push(Vec::new());
    dict.push(Vec::new());
    let mut out = Vec::with_capacity(attendu);
    let mut bits = 0u32;
    let mut nbits = 0;
    let mut di = 0usize;
    let mut prev: Option<usize> = None;
    loop {
        while nbits < code_len {
            if di >= data.len() {
                return if out.len() >= attendu { Some(out) } else { None };
            }
            bits |= (data[di] as u32) << nbits;
            nbits += 8;
            di += 1;
        }
        let code = (bits as usize) & ((1 << code_len) - 1);
        bits >>= code_len;
        nbits -= code_len;
        if code == clear {
            dict.truncate(eoi + 1);
            code_len = min_code + 1;
            prev = None;
            continue;
        }
        if code == eoi {
            break;
        }
        let entry = if code < dict.len() {
            dict[code].clone()
        } else if code == dict.len() {
            let mut e = dict[prev?].clone();
            e.push(*e.first()?);
            e
        } else {
            return None;
        };
        out.extend_from_slice(&entry);
        if let Some(p) = prev {
            if dict.len() < 4096 {
                let mut n = dict[p].clone();
                n.push(*entry.first()?);
                dict.push(n);
                if dict.len() == (1 << code_len) && code_len < 12 {
                    code_len += 1;
                }
            }
        }
        prev = Some(code);
        if out.len() >= attendu {
            break;
        }
    }
    if out.len() < attendu {
        None
    } else {
        out.truncate(attendu);
        Some(out)
    }
}

/// Décode une URL `data:image/...;base64,...`.
pub fn decoder_data(u: &str) -> Option<Image> {
    let u = u.trim();
    let reste = u.strip_prefix("data:")?;
    let (meta, data) = reste.split_once(',')?;
    if !meta.contains("base64") {
        return None;
    }
    decoder(&base64(data)?)
}

fn base64(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u8> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    }
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut n = 0;
    for &c in s.as_bytes() {
        if c == b'=' || c.is_ascii_whitespace() {
            continue;
        }
        buf = (buf << 6) | val(c)? as u32;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((buf >> n) as u8);
            if out.len() > MAX_OCTETS {
                return None;
            }
        }
    }
    Some(out)
}
