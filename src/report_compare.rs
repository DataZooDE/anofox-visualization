//! `dashboard compare original.pptx rebuilt.pptx` (#1538): both decks
//! rendered (LibreOffice, then pdftoppm), each slide pair side by side as a
//! picture, all pairs on one sheet, and a difference per slide — so a round
//! of rebuilding a deck names the slides to fix.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A slide pair's difference: the mean absolute difference of the two
/// slides at 160 × 90, grey, in percent of full scale.
pub struct Pair {
    pub n: usize,
    pub diff: f64,
    pub file: PathBuf,
}

/// Render `deck` (a .pptx) into PNG pages in `work`, named `prefix-N.png`.
fn render(deck: &Path, work: &Path, prefix: &str) -> Result<Vec<PathBuf>, String> {
    // LibreOffice wants an absolute file URL: a relative one makes it hang
    let work_abs = std::path::absolute(work).map_err(|e| e.to_string())?;
    let profile = format!(
        "-env:UserInstallation=file://{}",
        work_abs.join("lo-profile").display()
    );
    let out = Command::new("soffice")
        .args([
            profile.as_str(),
            "--headless",
            "--convert-to",
            "pdf",
            "--outdir",
        ])
        .arg(work)
        .arg(deck)
        .output()
        .map_err(|e| format!("soffice (LibreOffice) is needed to render a deck: {e}"))?;
    let pdf = work
        .join(deck.file_stem().unwrap_or_default())
        .with_extension("pdf");
    if !pdf.exists() {
        return Err(format!(
            "LibreOffice could not render {}: {}",
            deck.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let target = work.join(prefix);
    Command::new("pdftoppm")
        .args(["-r", "60", "-png"])
        .arg(&pdf)
        .arg(&target)
        .status()
        .map_err(|e| format!("pdftoppm (poppler) is needed: {e}"))?;
    let mut pages: Vec<(usize, PathBuf)> = std::fs::read_dir(work)
        .map_err(|e| e.to_string())?
        .filter_map(|e| {
            let p = e.ok()?.path();
            let name = p.file_name()?.to_string_lossy().into_owned();
            let n = name
                .strip_prefix(&format!("{prefix}-"))?
                .strip_suffix(".png")?
                .parse::<usize>()
                .ok()?;
            Some((n, p))
        })
        .collect();
    pages.sort();
    Ok(pages.into_iter().map(|(_, p)| p).collect())
}

/// Compare two decks; the pictures go to `out`. Returns a pair per slide
/// (the shorter deck's count) and how many slides each has.
pub fn compare(a: &Path, b: &Path, out: &Path) -> Result<(Vec<Pair>, usize, usize), String> {
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let work = out.join(".render");
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    // the two decks may share a file name
    let copy = |p: &Path, name: &str| -> Result<PathBuf, String> {
        let t = work.join(name);
        std::fs::copy(p, &t).map_err(|e| format!("{}: {e}", p.display()))?;
        Ok(t)
    };
    let pa = render(&copy(a, "original.pptx")?, &work, "a")?;
    let pb = render(&copy(b, "rebuilt.pptx")?, &work, "b")?;
    let mut pairs = Vec::new();
    let mut thumbs = Vec::new();
    for (k, (fa, fb)) in pa.iter().zip(&pb).enumerate() {
        let ia = image::open(fa).map_err(|e| e.to_string())?;
        let ib = image::open(fb).map_err(|e| e.to_string())?;
        let small = |i: &image::DynamicImage| {
            i.resize_exact(160, 90, image::imageops::FilterType::Triangle)
                .to_luma8()
        };
        let (sa, sb) = (small(&ia), small(&ib));
        let sum: u64 = sa
            .pixels()
            .zip(sb.pixels())
            .map(|(x, y)| (x.0[0] as i64 - y.0[0] as i64).unsigned_abs())
            .sum();
        let diff = sum as f64 / (160.0 * 90.0 * 255.0) * 100.0;
        // side by side, the rebuilt slide scaled to the original's height
        let ib = ib.resize(u32::MAX, ia.height(), image::imageops::FilterType::Triangle);
        let gap = 12;
        let mut canvas = image::RgbImage::from_pixel(
            ia.width() + gap + ib.width(),
            ia.height(),
            image::Rgb([90, 90, 90]),
        );
        image::imageops::overlay(&mut canvas, &ia.to_rgb8(), 0, 0);
        image::imageops::overlay(&mut canvas, &ib.to_rgb8(), (ia.width() + gap) as i64, 0);
        let file = out.join(format!("slide-{:02}.png", k + 1));
        canvas.save(&file).map_err(|e| e.to_string())?;
        thumbs.push(
            image::DynamicImage::ImageRgb8(canvas)
                .resize(800, 800, image::imageops::FilterType::Triangle)
                .to_rgb8(),
        );
        pairs.push(Pair {
            n: k + 1,
            diff,
            file,
        });
    }
    // all pairs on one sheet, two pairs a row
    if !thumbs.is_empty() {
        let (tw, th) = (thumbs[0].width(), thumbs[0].height());
        let rows = thumbs.len().div_ceil(2) as u32;
        let mut sheet = image::RgbImage::from_pixel(
            tw * 2 + 24,
            rows * (th + 12) + 12,
            image::Rgb([60, 60, 60]),
        );
        for (k, t) in thumbs.iter().enumerate() {
            let (x, y) = (
                (k % 2) as u32 * (tw + 12) + 6,
                (k / 2) as u32 * (th + 12) + 6,
            );
            image::imageops::overlay(&mut sheet, t, x as i64, y as i64);
        }
        sheet
            .save(out.join("sheet.png"))
            .map_err(|e| e.to_string())?;
    }
    let _ = std::fs::remove_dir_all(&work);
    Ok((pairs, pa.len(), pb.len()))
}
