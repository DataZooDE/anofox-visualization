//! Fonts embedded in a PowerPoint deck (#1545): a report's own fonts
//! (`fonts/`) that its template's theme names go into the .pptx, so the deck
//! shows them on a computer that lacks them. PowerPoint reads an embedded
//! font from `ppt/fonts/fontN.fntdata` as Embedded OpenType (EOT, the W3C
//! submission's version 0x00020001, uncompressed, not XOR-ed) when the
//! presentation sets `embedTrueTypeFonts="1"`.

/// One face of a font, ready to embed.
#[derive(Debug, Clone)]
pub struct Face {
    pub family: String,
    pub bold: bool,
    pub italic: bool,
    pub eot: Vec<u8>,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The table `tag` of an sfnt font.
fn table<'a>(font: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
    let n = u16_at(font, 4)? as usize;
    (0..n).find_map(|k| {
        let rec = 12 + k * 16;
        (font.get(rec..rec + 4)? == tag).then_some(())?;
        let off = u32_at(font, rec + 8)? as usize;
        let len = u32_at(font, rec + 12)? as usize;
        font.get(off..off + len)
    })
}

/// Name `id` from the `name` table: the Windows (UTF-16) English one, else
/// the Macintosh (Roman) one.
fn name(names: &[u8], id: u16) -> Option<String> {
    let count = u16_at(names, 2)? as usize;
    let strings = u16_at(names, 4)? as usize;
    let mut mac = None;
    for k in 0..count {
        let r = 6 + k * 12;
        let (platform, lang, nid) = (
            u16_at(names, r)?,
            u16_at(names, r + 4)?,
            u16_at(names, r + 6)?,
        );
        if nid != id {
            continue;
        }
        let len = u16_at(names, r + 8)? as usize;
        let off = strings + u16_at(names, r + 10)? as usize;
        let raw = names.get(off..off + len)?;
        if platform == 3 && (lang == 0x0409 || lang & 0xff == 0x09) {
            let units: Vec<u16> = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c))
                .collect();
            return String::from_utf16(&units).ok();
        }
        if platform == 1 && mac.is_none() {
            mac = Some(raw.iter().map(|&c| c as char).collect());
        }
    }
    mac
}

/// A TrueType/OpenType font as an embeddable face; an error when it can't be
/// read or its licence restricts embedding (OS/2 fsType bit 1).
pub fn face(font: &[u8]) -> Result<Face, String> {
    let names = table(font, b"name").ok_or("no name table")?;
    let os2 = table(font, b"OS/2").ok_or("no OS/2 table")?;
    let head = table(font, b"head").ok_or("no head table")?;
    let family = name(names, 1).ok_or("no family name")?;
    let style = name(names, 2).unwrap_or_else(|| "Regular".into());
    let full = name(names, 4).unwrap_or_else(|| format!("{family} {style}"));
    let version = name(names, 5).unwrap_or_default();
    let fs_type = u16_at(os2, 8).ok_or("short OS/2")?;
    if fs_type & 0x000f == 0x0002 {
        return Err(format!("{full}: its licence does not allow embedding"));
    }
    let weight = u16_at(os2, 4).unwrap_or(400) as u32;
    let fs_selection = u16_at(os2, 62).unwrap_or(0);
    let italic = fs_selection & 0x0001 != 0;
    let bold = fs_selection & 0x0020 != 0 || weight >= 600;
    let panose = os2.get(32..42).ok_or("short OS/2")?;
    let range = |at: usize| u32_at(os2, at).unwrap_or(0);
    let os2_version = u16_at(os2, 0).unwrap_or(0);
    let (cp1, cp2) = if os2_version >= 1 {
        (range(78), range(82))
    } else {
        (0, 0)
    };
    let checksum_adj = u32_at(head, 8).unwrap_or(0);

    let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let mut h: Vec<u8> = Vec::new();
    let le32 = |h: &mut Vec<u8>, v: u32| h.extend_from_slice(&v.to_le_bytes());
    let le16 = |h: &mut Vec<u8>, v: u16| h.extend_from_slice(&v.to_le_bytes());
    le32(&mut h, 0); // EOTSize, set below
    le32(&mut h, font.len() as u32);
    le32(&mut h, 0x0002_0001);
    le32(&mut h, 0); // flags: not compressed, not XOR-ed
    h.extend_from_slice(panose);
    h.push(1); // DEFAULT_CHARSET
    h.push(u8::from(italic));
    le32(&mut h, weight);
    le16(&mut h, fs_type);
    le16(&mut h, 0x504c);
    for at in [42, 46, 50, 54] {
        le32(&mut h, range(at));
    }
    le32(&mut h, cp1);
    le32(&mut h, cp2);
    le32(&mut h, checksum_adj);
    for _ in 0..4 {
        le32(&mut h, 0);
    }
    for s in [&family, &style, &version, &full] {
        le16(&mut h, 0); // padding
        let b = utf16(s);
        le16(&mut h, b.len() as u16);
        h.extend_from_slice(&b);
    }
    le16(&mut h, 0); // padding
    le16(&mut h, 0); // no root string
    h.extend_from_slice(font);
    let size = h.len() as u32;
    h[..4].copy_from_slice(&size.to_le_bytes());
    Ok(Face {
        family,
        bold,
        italic,
        eot: h,
    })
}

/// The faces of `fonts` whose family is one of `families` (without case),
/// and what could not be embedded.
pub fn faces_for(fonts: &[Vec<u8>], families: &[String]) -> (Vec<Face>, Vec<String>) {
    let (mut out, mut skipped) = (Vec::new(), Vec::new());
    for f in fonts {
        match face(f) {
            Ok(face)
                if families
                    .iter()
                    .any(|w| w.eq_ignore_ascii_case(&face.family)) =>
            {
                // one face per family and style
                if !out.iter().any(|o: &Face| {
                    o.family == face.family && o.bold == face.bold && o.italic == face.italic
                }) {
                    out.push(face);
                }
            }
            Ok(_) => {}
            Err(e) => skipped.push(e),
        }
    }
    (out, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A font becomes an EOT: its size, the font after the header, its
    /// family and weight; a font whose licence restricts embedding is refused.
    #[test]
    fn a_font_as_embedded_opentype() {
        let ttf = include_bytes!("../duckext/fonts/LiberationSans-Bold.ttf");
        let f = face(ttf).expect("a face");
        assert_eq!(f.family, "Liberation Sans");
        assert!(f.bold && !f.italic);
        let le32 = |at: usize| u32::from_le_bytes(f.eot[at..at + 4].try_into().unwrap());
        assert_eq!(le32(0) as usize, f.eot.len());
        assert_eq!(le32(4) as usize, ttf.len());
        assert_eq!(le32(8), 0x0002_0001);
        assert_eq!(u16::from_le_bytes([f.eot[34], f.eot[35]]), 0x504c);
        assert_eq!(&f.eot[f.eot.len() - ttf.len()..], &ttf[..]);
        // restricted (fsType 2): refused
        let mut r = ttf.to_vec();
        let os2 = (0..u16_at(&r, 4).unwrap() as usize)
            .map(|k| 12 + k * 16)
            .find(|&rec| &r[rec..rec + 4] == b"OS/2")
            .map(|rec| u32_at(&r, rec + 8).unwrap() as usize)
            .unwrap();
        r[os2 + 8..os2 + 10].copy_from_slice(&2u16.to_be_bytes());
        assert!(face(&r).unwrap_err().contains("licence"));
        let (faces, skipped) = faces_for(&[ttf.to_vec(), r], &["liberation sans".into()]);
        assert_eq!(faces.len(), 1);
        assert_eq!(skipped.len(), 1);
    }
}
