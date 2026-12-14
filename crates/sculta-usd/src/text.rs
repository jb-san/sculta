//! Keep generated syntax limited to checked identifiers, escaped strings,
//! finite numbers and relative asset paths.
use crate::{ExportProfile, Trs};
use anyhow::{ensure, Result};
use std::fmt::Write;

pub fn id(s: &str) -> Result<()> {
    ensure!(
        s.len() <= 128
            && s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
        "invalid USD identifier {s:?}"
    );
    Ok(())
}
pub fn relative(s: &str) -> Result<()> {
    ensure!(
        !s.is_empty()
            && s.split('/').all(|p| !matches!(p, "" | "." | "..")
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ' '))),
        "unsafe relative asset path {s:?}"
    );
    Ok(())
}
pub fn quote(s: &str) -> Result<String> {
    ensure!(
        !s.chars().any(char::is_control),
        "control character in metadata"
    );
    Ok(serde_json::to_string(s)?)
}
pub fn header(root: &str, profile: ExportProfile) -> String {
    format!("#usda 1.0\n(\n    defaultPrim = \"{root}\"\n    metersPerUnit = 1\n    upAxis = \"{}\"\n)\n\n",profile.axis())
}
pub fn vector([x, y, z]: [f64; 3]) -> String {
    format!("({x}, {y}, {z})")
}
pub fn transform(t: Trs) -> Result<String> {
    ensure!(
        t.translation
            .iter()
            .chain(&t.rotation)
            .chain(&t.scale)
            .all(|n| n.is_finite())
            && t.scale.iter().all(|n| *n > 0.)
            && (t.rotation.iter().map(|n| n * n).sum::<f64>() - 1.).abs() < 1e-6,
        "expected finite TRS, positive scale and unit quaternion"
    );
    let mut out = format!("double3 xformOp:translate = {}\n", vector(t.translation));
    let mut ops = vec!["xformOp:translate"];
    if t.has_rotation() {
        let [x, y, z, w] = t.rotation;
        writeln!(out, "quatd xformOp:orient = ({w}, {x}, {y}, {z})")?;
        ops.push("xformOp:orient");
    }
    if t.scale != [1.; 3] {
        writeln!(out, "double3 xformOp:scale = {}", vector(t.scale))?;
        ops.push("xformOp:scale");
    }
    writeln!(out, "uniform token[] xformOpOrder = {ops:?}")?;
    Ok(out)
}
pub fn indent(s: &str) -> String {
    s.lines().map(|l| format!("    {l}\n")).collect()
}
