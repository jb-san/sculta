//! Calibrated front-elevation measurements for slatted, square produce stands.
//! The caller supplies one real dimension and the front face in pixels.
use crate::{Anchor, Asset, Model};
use anyhow::{ensure, Context, Result};
use image::{ImageReader, Limits};
use serde::Serialize;
use std::{collections::BTreeMap, fmt::Write, io::Cursor};

#[derive(Debug, Clone, Serialize)]
pub struct StandEstimate {
    pub width_mm: f64,
    pub height_mm: f64,
    pub kick_mm: f64,
    pub gap_mm: f64,
    pub rows: usize,
    pub board_rgb: [u8; 3],
    pub region: [u32; 4],
}

fn decode(bytes: &[u8]) -> Result<image::RgbImage> {
    ensure!(
        bytes.len() <= 16 * 1024 * 1024,
        "reference image exceeds 16 MiB"
    );
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(192 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode()?.into_rgb8())
}

/// The region is [left, top, width, height] in pixels from the top left.
/// Exclude perspective-visible top surfaces and the surrounding shop.
pub fn measure_stand(
    bytes: &[u8],
    width_mm: f64,
    region: Option<[u32; 4]>,
) -> Result<StandEstimate> {
    let img = decode(bytes)?;
    let [x, y, w, h] = region.unwrap_or([0, 0, img.width(), img.height()]);
    ensure!(
        w >= 64
            && h >= 64
            && x.checked_add(w).is_some_and(|v| v <= img.width())
            && y.checked_add(h).is_some_and(|v| v <= img.height()),
        "front rectangle is outside the image or below 64 pixels"
    );
    ensure!(
        (500.0..=3500.0).contains(&width_mm),
        "provide a measured width in mm (500..3500)"
    );
    let mut bands = Vec::new();
    let mut start = None;
    let mut rgb = [0u64; 3];
    let mut count = 0u64;
    // Scan the centre of each row. Reject isolated trim, thin horizontal seams
    // and isolated highlights using width and height relative to the crop.
    for i in 0..=h {
        let mut warm = 0;
        if i < h {
            for j in w / 6..w - w / 6 {
                let [r, g, b] = img.get_pixel(x + j, y + i).0;
                if r > 80 && r.saturating_sub(g) > 12 && g.saturating_sub(b) > 10 {
                    warm += 1;
                    count += 1;
                    for (sum, c) in rgb.iter_mut().zip([r, g, b]) {
                        *sum += u64::from(c);
                    }
                }
            }
        }
        if warm > w / 3 {
            start.get_or_insert(i);
        } else if let Some(first) = start.take() {
            if i - first >= h / 14 {
                bands.push((first, i));
            }
        }
    }
    ensure!(
        (2..=10).contains(&bands.len()),
        "could not identify 2–10 oak boards; provide a tighter front view"
    );
    let mut gaps: Vec<_> = bands.windows(2).map(|p| p[1].0 - p[0].1).collect();
    gaps.sort_unstable();
    let scale = width_mm / w as f64;
    let estimate = StandEstimate {
        width_mm,
        height_mm: (scale * h as f64).round(),
        kick_mm: (scale * (h - bands.last().context("missing base")?.1) as f64).round(),
        gap_mm: (scale * gaps[gaps.len() / 2] as f64).round(),
        rows: bands.len(),
        region: [x, y, w, h],
        board_rgb: rgb.map(|c| (c / count) as u8),
    };
    estimate.validate()?;
    Ok(estimate)
}

impl StandEstimate {
    fn validate(&self) -> Result<()> {
        ensure!(
            (2..=10).contains(&self.rows)
                && (500.0..=3500.0).contains(&self.width_mm)
                && (300.0..=2200.0).contains(&self.height_mm)
                && (1.0..=75.0).contains(&self.gap_mm)
                && (10.0..=450.0).contains(&self.kick_mm)
                && self.height_mm - self.kick_mm - 78. - self.gap_mm * (self.rows - 1) as f64
                    > self.rows as f64 * 20.,
            "implausible proportions; check crop or override the measurements"
        );
        Ok(())
    }
    /// Generate editable Sculta-Pipe with measured proportions. With no swatch
    /// the material uses the sampled wood colour. Never bake perspective into UVs.
    pub fn script(&self, textured: bool) -> Result<String> {
        self.validate()?;
        let source = include_str!("../templates/stand.sculta");
        let (head, rest) = source
            .split_once("inst(board(")
            .context("stand template rows")?;
        let (_, tray) = rest
            .split_once("# The removable liner")
            .context("stand template tray")?;
        let mut out = String::new();
        for line in head.lines() {
            let line = match line.split_once(" = ").map(|(key, _)| key) {
                Some("height") => format!("height = {}", self.height_mm),
                Some("width") => format!("width = {}", self.width_mm),
                Some("kick") => format!("kick = {}", self.kick_mm),
                Some("gap") => format!("gap = {}", self.gap_mm),
                Some("slat_h") => {
                    format!("slat_h = (top-kick-{}*gap)/{}", self.rows - 1, self.rows)
                }
                Some("def oak(m,a,b)") if !textured => {
                    let [r, g, b] = self.board_rgb.map(|v| f64::from(v) / 255.);
                    format!("def oak(m,a,b) = m | mat(\"Sampled oak\",color=({r},{g},{b}),roughness=0.48)")
                }
                _ => line.to_owned(),
            };
            writeln!(out, "{line}")?;
        }
        for i in 0..self.rows {
            let lo = i as f64 / self.rows as f64;
            let hi = (i + 1) as f64 / self.rows as f64;
            writeln!(out,"inst(board({lo},{hi}),name=\"board{i}\",at=row({i}),rot=turns(),group=\"Cladding\")")?;
        }
        write!(out, "\n# The removable liner{tray}")?;
        Ok(out)
    }
    pub fn asset(&self, wood: Option<&[u8]>) -> Result<Asset> {
        let mut inputs = BTreeMap::new();
        if let Some(bytes) = wood {
            inputs.insert("materials/honey-oak.png".into(), bytes.into());
        }
        let model = Model::script(&self.script(wood.is_some())?, &inputs)?
            .top_surface("ProductSurface", "Tray/liner")?
            .anchor(
                Anchor::point(
                    "PriceLabel",
                    [0., -self.width_mm / 2. + 10., self.height_mm - 65.],
                )
                .role("price_label")
                .rotation([90., 0., 0.]),
            );
        Ok(Asset::new("ProduceStand")
            .kind("produce_display")
            .metadata("source", "calibrated_front_view")
            .model(model))
    }
}

/// A sign or print with the reference image's exact aspect ratio.
pub fn panel(bytes: &[u8], width_mm: f64) -> Result<Asset> {
    ensure!(width_mm.is_finite() && width_mm > 0., "invalid width");
    let img = decode(bytes)?;
    let height = width_mm * img.height() as f64 / img.width() as f64;
    let input = BTreeMap::from([("artwork".to_owned(), bytes.into())]);
    let script=format!("units(\"mm\")\nsign = box({width_mm},4,{height},z0=0) | mat(\"Print\",texture=\"artwork\",projection=\"front\",unlit=true,faces=\"front\")\n");
    Ok(Asset::new("Sign")
        .category("sign")
        .kind("graphic")
        .model(Model::script(&script, &input)?))
}
