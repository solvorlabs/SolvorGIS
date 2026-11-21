//! Sensor band mapping, reflectance scaling and quality masks.
//!
//! | Role | Sentinel-2 MSI | Landsat 8/9 OLI/TIRS (Collection 2 Level-2) |
//! | --- | --- | --- |
//! | blue / green / red | B02 / B03 / B04 | SR_B2 / SR_B3 / SR_B4 |
//! | nir | B08 (B8A when B08 is absent) | SR_B5 |
//! | swir1 / swir2 | B11 / B12 | SR_B6 / SR_B7 |
//! | thermal | — | ST_B10 |
//! | quality | SCL (scene classification) | QA_PIXEL (bit flags) |
//!
//! Generic names (`red`, `nir`, `swir16`…) used by other catalogues are accepted too.

use serde::{Deserialize, Serialize};

use super::{JobError, R, Raster};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Sensor {
    Sentinel2,
    Landsat,
    Generic,
}

impl Sensor {
    pub fn label(self) -> &'static str {
        match self {
            Sensor::Sentinel2 => "Sentinel-2 MSI",
            Sensor::Landsat => "Landsat 8/9 (Collection 2 Level-2)",
            Sensor::Generic => "multispectral",
        }
    }
}

/// Upper-case, without a resolution suffix (`B04_10m` → `B04`) and with zero-padded Sentinel-2
/// numbers (`B4` → `B04`).
pub fn normalize_band(name: &str) -> String {
    let mut s = name.trim().to_ascii_uppercase();
    for suf in ["_10M", "_20M", "_60M", "_30M"] {
        if let Some(x) = s.strip_suffix(suf) {
            s = x.to_string();
        }
    }
    if s.len() == 2 && s.starts_with('B') && s.as_bytes()[1].is_ascii_digit() {
        s = format!("B0{}", &s[1..]);
    }
    s
}

fn names(r: &Raster) -> Vec<String> {
    r.bands.iter().map(|b| normalize_band(&b.name)).collect()
}

/// Detect the sensor from band names.
pub fn detect(r: &Raster) -> Sensor {
    let n = names(r);
    let has = |x: &str| n.iter().any(|b| b == x);
    if has("SR_B4") || has("SR_B5") || has("ST_B10") || has("QA_PIXEL") {
        Sensor::Landsat
    } else if has("B04") || has("B08") || has("B8A") || has("SCL") {
        Sensor::Sentinel2
    } else {
        Sensor::Generic
    }
}

fn candidates(sensor: Sensor, role: &str) -> &'static [&'static str] {
    match (sensor, role) {
        (Sensor::Sentinel2, "blue") => &["B02", "BLUE"],
        (Sensor::Sentinel2, "green") => &["B03", "GREEN"],
        (Sensor::Sentinel2, "red") => &["B04", "RED"],
        (Sensor::Sentinel2, "nir") => &["B08", "B8A", "NIR", "NIR08"],
        (Sensor::Sentinel2, "swir1") => &["B11", "SWIR16", "SWIR1"],
        (Sensor::Sentinel2, "swir2") => &["B12", "SWIR22", "SWIR2"],
        (Sensor::Sentinel2, "qa") => &["SCL"],
        (Sensor::Landsat, "blue") => &["SR_B2", "BLUE"],
        (Sensor::Landsat, "green") => &["SR_B3", "GREEN"],
        (Sensor::Landsat, "red") => &["SR_B4", "RED"],
        (Sensor::Landsat, "nir") => &["SR_B5", "NIR08", "NIR"],
        (Sensor::Landsat, "swir1") => &["SR_B6", "SWIR16", "SWIR1"],
        (Sensor::Landsat, "swir2") => &["SR_B7", "SWIR22", "SWIR2"],
        (Sensor::Landsat, "thermal") => &["ST_B10", "LWIR11", "LWIR"],
        (Sensor::Landsat, "qa") => &["QA_PIXEL"],
        (_, "blue") => &["BLUE"],
        (_, "green") => &["GREEN"],
        (_, "red") => &["RED"],
        (_, "nir") => &["NIR", "NIR08"],
        (_, "swir1") => &["SWIR1", "SWIR16"],
        (_, "swir2") => &["SWIR2", "SWIR22"],
        (_, "thermal") => &["LWIR", "THERMAL", "ST_B10"],
        (_, "qa") => &["SCL", "QA_PIXEL"],
        _ => &[],
    }
}

/// The band index for a role, with an optional override (band name or index).
pub fn role(r: &Raster, sensor: Sensor, role: &str, over: Option<&str>) -> R<usize> {
    if let Some(o) = over {
        return r.band(o);
    }
    let n = names(r);
    for c in candidates(sensor, role) {
        if let Some(i) = n.iter().position(|b| b == c) {
            return Ok(i + 1);
        }
    }
    Err(JobError::new(
        "invalid_input",
        format!(
            "{} has no {role} band for {} (bands: {}); choose the band in the tool's band mapping",
            r.label,
            sensor.label(),
            r.bands
                .iter()
                .map(|b| if b.name.is_empty() { b.index.to_string() } else { b.name.clone() })
                .collect::<Vec<_>>()
                .join(", ")
        ),
    ))
}

pub fn qa_band(r: &Raster, sensor: Sensor) -> Option<usize> {
    role(r, sensor, "qa", None).ok()
}

/// How stored reflectance becomes physical reflectance when the file has no scale/offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scaling {
    /// Use the file's own scale/offset (fails when a reflectance band has none).
    File,
    /// Sentinel-2 L2A from processing baseline 04.00 (2022-01-25): value × 0.0001 − 0.1.
    S2L2a,
    /// Sentinel-2 L2A before baseline 04.00: value × 0.0001.
    S2L2aLegacy,
    /// Landsat Collection 2 Level-2: SR × 0.0000275 − 0.2; ST × 0.00341802 + 149.0 K.
    LandsatC2,
    /// Use the stored values as they are.
    AsStored,
}

pub const SCALING_CHOICES: [(&str, &str); 4] = [
    ("s2L2a", "Sentinel-2 L2A, baseline 04.00 or later: × 0.0001 − 0.1"),
    ("s2L2aLegacy", "Sentinel-2 L2A, before baseline 04.00: × 0.0001"),
    ("landsatC2", "Landsat Collection 2 Level-2: SR × 0.0000275 − 0.2, ST × 0.00341802 + 149"),
    ("asStored", "Use the stored values unchanged"),
];

/// [scale, offset] for a band under a scaling choice; `thermal` selects the Landsat ST constants.
/// Asks for `options.scaling` when the file has no scaling and none was chosen.
pub fn scale_offset(r: &Raster, band: usize, scaling: Option<Scaling>, thermal: bool) -> R<(f64, f64)> {
    let b = &r.bands[band - 1];
    let has_file = b.scale != 1.0 || b.offset != 0.0;
    match scaling {
        None | Some(Scaling::File) if has_file => Ok((b.scale, b.offset)),
        Some(Scaling::File) | None => Err(JobError::choice(
            "options.scaling",
            format!(
                "band {} of {} has no scale or offset; choose how its stored values become physical values",
                if b.name.is_empty() { b.index.to_string() } else { b.name.clone() },
                r.label
            ),
            &SCALING_CHOICES,
        )),
        Some(Scaling::S2L2a) => Ok((0.0001, -0.1)),
        Some(Scaling::S2L2aLegacy) => Ok((0.0001, 0.0)),
        Some(Scaling::LandsatC2) if thermal => Ok((0.003_418_02, 149.0)),
        Some(Scaling::LandsatC2) => Ok((0.000_027_5, -0.2)),
        Some(Scaling::AsStored) => Ok((1.0, 0.0)),
    }
}

/// Sentinel-2 SCL classes masked by default: 0 no data, 1 saturated or defective, 3 cloud
/// shadow, 8 cloud (medium probability), 9 cloud (high probability), 10 thin cirrus.
pub const SCL_DEFAULT: [u16; 6] = [0, 1, 3, 8, 9, 10];
/// Landsat QA_PIXEL bits masked by default: 0 fill, 1 dilated cloud, 2 cirrus, 3 cloud,
/// 4 cloud shadow.
pub const QA_PIXEL_DEFAULT_BITS: [u16; 5] = [0, 1, 2, 3, 4];

/// Which quality values to mask.
#[derive(Debug, Clone, PartialEq)]
pub enum QaRule {
    /// Sentinel-2 SCL: mask these classes.
    Classes(Vec<u16>),
    /// Landsat QA_PIXEL: mask when any of these bits is set.
    Bits(Vec<u16>),
}

impl QaRule {
    pub fn for_sensor(sensor: Sensor, classes: Option<&[u16]>) -> QaRule {
        match sensor {
            Sensor::Landsat => {
                QaRule::Bits(classes.map(<[u16]>::to_vec).unwrap_or(QA_PIXEL_DEFAULT_BITS.to_vec()))
            }
            _ => QaRule::Classes(classes.map(<[u16]>::to_vec).unwrap_or(SCL_DEFAULT.to_vec())),
        }
    }
    /// True when the pixel must be masked (a NoData quality value is masked too).
    pub fn masked(&self, qa: f64) -> bool {
        if !qa.is_finite() {
            return true;
        }
        let q = qa as i64;
        match self {
            QaRule::Classes(c) => c.iter().any(|x| *x as i64 == q),
            QaRule::Bits(b) => b.iter().any(|bit| (q >> bit) & 1 == 1),
        }
    }
    pub fn describe(&self) -> String {
        match self {
            QaRule::Classes(c) => {
                format!("SCL classes {}", c.iter().map(u16::to_string).collect::<Vec<_>>().join(", "))
            }
            QaRule::Bits(b) => {
                format!("QA_PIXEL bits {}", b.iter().map(u16::to_string).collect::<Vec<_>>().join(", "))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn band_names_normalise() {
        assert_eq!(normalize_band("B04_10m"), "B04");
        assert_eq!(normalize_band("b4"), "B04");
        assert_eq!(normalize_band("SR_B5"), "SR_B5");
        assert_eq!(normalize_band("B8A"), "B8A");
    }

    #[test]
    fn qa_rules() {
        let scl = QaRule::for_sensor(Sensor::Sentinel2, None);
        assert!(scl.masked(9.0) && scl.masked(3.0) && !scl.masked(4.0) && !scl.masked(6.0));
        assert!(scl.masked(f64::NAN));
        let qa = QaRule::for_sensor(Sensor::Landsat, None);
        assert!(qa.masked(f64::from(1u16 << 3)));
        assert!(!qa.masked(f64::from(21824u16))); // clear land, low confidence flags only
        assert!(qa.masked(f64::from(22280u16))); // cloud bit set
    }
}
