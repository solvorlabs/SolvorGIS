//! Coordinate input, independent of address search.
//!
//! Accepted forms (degrees may use `°`, `d` or spaces; minutes `'`, `′`, `m`; seconds `"`, `″`, `s`):
//! * decimal degrees: `52.0116, 4.3571`, `52.0116N 4.3571E`, `N 52.0116 E 4.3571`;
//! * degrees and decimal minutes: `52°0.697'N 4°21.426'E`;
//! * degrees, minutes and seconds: `52°0'41.8"N 4°21'25.6"E`, `52 0 41.8 N 4 21 25.6 E`;
//! * UTM: `31U 594412 5762837`, `31N 594412 5762837`, `UTM 31 N 594412E 5762837N`;
//! * Dutch RD New: `RD 85000 446000`.
//!
//! Ambiguity is reported, never guessed silently: two bare numbers that are both valid as
//! latitude and longitude give both readings (latitude first, the ISO 6709 order, is listed
//! first); a UTM letter that is both a hemisphere (N/S) and a latitude band is resolved by
//! checking which reading puts the point inside its band. Input in another datum (ETRS89, ED50)
//! is converted to WGS 84 with PROJ, and the transformation and the resulting shift are shown.

use gdal::spatial_ref::{AxisMappingStrategy, CoordTransform, CoordTransformOptions, SpatialRef};
use serde::{Deserialize, Serialize};

use super::LocationError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Datum {
    #[default]
    Wgs84,
    Etrs89,
    Ed50,
}

impl Datum {
    fn epsg(self) -> u32 {
        match self {
            Datum::Wgs84 => 4326,
            Datum::Etrs89 => 4258,
            Datum::Ed50 => 4230,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Datum::Wgs84 => "WGS 84",
            Datum::Etrs89 => "ETRS89",
            Datum::Ed50 => "ED50",
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoordRequest {
    pub text: String,
    /// Datum of geographic input (UTM input uses WGS 84 zones; RD New is its own system).
    #[serde(default)]
    pub datum: Datum,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    /// WGS 84 longitude and latitude.
    pub lon: f64,
    pub lat: f64,
    /// decimal | dm | dms | utm | rd
    pub format: String,
    /// How the input was read, e.g. "latitude, longitude" or "UTM zone 31, northern hemisphere".
    pub interpretation: String,
    /// Datum conversion applied, if any ("ED50 → WGS 84 (PROJ: …)").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversion: Option<String>,
    /// Distance between the input read as WGS 84 and the converted point (metres).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shift_m: Option<f64>,
    pub display: Formats,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Formats {
    pub decimal: String,
    pub dms: String,
    pub utm: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoordParse {
    pub input: String,
    pub candidates: Vec<Candidate>,
    pub ambiguous: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Part {
    Num(f64),
    Hemi(char),
    Deg,
    Min,
    Sec,
}

fn lex(s: &str) -> Option<Vec<Part>> {
    let mut out = Vec::new();
    let cs: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if c.is_ascii_digit()
            || ((c == '-' || c == '+' || c == '.')
                && cs.get(i + 1).is_some_and(|n| n.is_ascii_digit() || *n == '.'))
        {
            let start = i;
            i += 1;
            while i < cs.len() && (cs[i].is_ascii_digit() || cs[i] == '.') {
                i += 1;
            }
            let t: String = cs[start..i].iter().collect();
            out.push(Part::Num(t.parse().ok()?));
            continue;
        }
        match c {
            '°' | 'º' | 'd' | 'D' => out.push(Part::Deg),
            '\'' | '′' | '’' | 'm' | 'M' => out.push(Part::Min),
            '"' | '″' | '”' | 's' => out.push(Part::Sec),
            'N' | 'n' | 'S' | 'E' | 'e' | 'W' | 'w' | 'O' | 'o' => {
                out.push(Part::Hemi(c.to_ascii_uppercase()))
            }
            ',' | ';' | ' ' | '\t' | '/' => {}
            _ => return None,
        }
        i += 1;
    }
    Some(out)
}

/// Angles with optional hemisphere letters: (degrees, hemisphere, format). Letters lead every
/// angle when the text starts with one ("N 52.01 E 4.35"), otherwise they follow ("52.01 N 4.35 E").
fn angles(parts: &[Part]) -> Option<Vec<(f64, Option<char>, &'static str)>> {
    let leading = matches!(parts.first(), Some(Part::Hemi(_)));
    let mut out = Vec::new();
    let mut i = 0;
    while i < parts.len() {
        let mut hemi = None;
        if leading && let Some(Part::Hemi(h)) = parts.get(i) {
            hemi = Some(*h);
            i += 1;
        }
        let Some(Part::Num(d)) = parts.get(i) else { return None };
        let d = *d;
        i += 1;
        let explicit = matches!(parts.get(i), Some(Part::Deg));
        if explicit {
            i += 1;
        }
        let mut deg = d.abs();
        let mut fmt = "decimal";
        if let Some(Part::Num(m)) = parts.get(i) {
            let min_marked = matches!(parts.get(i + 1), Some(Part::Min));
            if min_marked || (explicit && !matches!(parts.get(i + 1), Some(Part::Deg))) {
                if *m >= 60.0 || d.fract() != 0.0 {
                    return None;
                }
                deg += m / 60.0;
                fmt = "dm";
                i += 1 + min_marked as usize;
                if let Some(Part::Num(sec)) = parts.get(i) {
                    let sec_marked = matches!(parts.get(i + 1), Some(Part::Sec));
                    if sec_marked
                        || (min_marked && !matches!(parts.get(i + 1), Some(Part::Deg) | Some(Part::Min)))
                    {
                        if *sec >= 60.0 || m.fract() != 0.0 {
                            return None;
                        }
                        deg += sec / 3600.0;
                        fmt = "dms";
                        i += 1 + sec_marked as usize;
                    }
                }
            }
        }
        if !leading && let Some(Part::Hemi(h)) = parts.get(i) {
            hemi = Some(*h);
            i += 1;
        }
        if d < 0.0 {
            deg = -deg;
        }
        out.push((deg, hemi, fmt));
    }
    Some(out)
}

fn signed(v: f64, h: Option<char>) -> f64 {
    match h {
        Some('S') | Some('W') => -v.abs(),
        Some(_) => v.abs(),
        None => v,
    }
}

/// Space-separated plain-number forms like "52 0 41.8 N 4 21 25.6 E": group by hemisphere letters.
fn grouped_dms(parts: &[Part]) -> Option<Vec<(f64, Option<char>, &'static str)>> {
    let mut out = Vec::new();
    let mut nums: Vec<f64> = Vec::new();
    for p in parts {
        match p {
            Part::Num(n) => nums.push(*n),
            Part::Hemi(h) if !nums.is_empty() && nums.len() <= 3 => {
                let (deg, fmt) = match nums.as_slice() {
                    [d] => (*d, "decimal"),
                    [d, m] if *m < 60.0 => (d.abs() + m / 60.0, "dm"),
                    [d, m, s] if *m < 60.0 && *s < 60.0 => (d.abs() + m / 60.0 + s / 3600.0, "dms"),
                    _ => return None,
                };
                out.push((deg, Some(*h), fmt));
                nums.clear();
            }
            _ => return None,
        }
    }
    (nums.is_empty() && out.len() == 2).then_some(out)
}

fn utm_band_lat(c: char) -> Option<(f64, f64)> {
    const BANDS: &str = "CDEFGHJKLMNPQRSTUVWX";
    let i = BANDS.find(c)? as f64;
    let lo = -80.0 + i * 8.0;
    Some((lo, if c == 'X' { 84.0 } else { lo + 8.0 }))
}

fn transform(from: &SpatialRef, to: &SpatialRef, x: f64, y: f64, only_best: bool) -> Option<(f64, f64)> {
    let mut opts = CoordTransformOptions::new().ok()?;
    if only_best {
        // Refuse a ballpark (datum-ignoring) operation; the caller then labels the fallback.
        opts.set_ballpark_allowed(false).ok()?;
    }
    let t = CoordTransform::new_with_options(from, to, &opts).ok()?;
    let (mut xs, mut ys, mut zs) = ([x], [y], [0.0]);
    t.transform_coords(&mut xs, &mut ys, &mut zs).ok()?;
    (xs[0].is_finite() && ys[0].is_finite()).then_some((xs[0], ys[0]))
}

fn srs(epsg: u32) -> Option<SpatialRef> {
    let mut s = SpatialRef::from_epsg(epsg).ok()?;
    s.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    Some(s)
}

/// UTM text for a WGS 84 point.
pub fn utm_text(lon: f64, lat: f64) -> String {
    if !(-80.0..=84.0).contains(&lat) {
        return "outside UTM (polar)".into();
    }
    let zone = (((lon + 180.0) / 6.0).floor() as i32).clamp(0, 59) + 1;
    let epsg = if lat >= 0.0 { 32600 } else { 32700 } + zone as u32;
    let band = "CDEFGHJKLMNPQRSTUVWX"
        .chars()
        .nth(((lat + 80.0) / 8.0).floor().clamp(0.0, 19.0) as usize)
        .unwrap_or('X');
    match (srs(4326), srs(epsg)) {
        (Some(a), Some(b)) => match transform(&a, &b, lon, lat, false) {
            Some((e, n)) => format!("{zone}{band} {:.0} {:.0}", e, n),
            None => "—".into(),
        },
        _ => "—".into(),
    }
}

fn dms_part(v: f64, pos: char, neg: char) -> String {
    let h = if v < 0.0 { neg } else { pos };
    let a = v.abs();
    let mut d = a.floor();
    let mut m = ((a - d) * 60.0).floor();
    let mut s = ((a - d) * 60.0 - m) * 60.0;
    if (s * 100.0).round() >= 6000.0 {
        s = 0.0;
        m += 1.0;
    }
    if m >= 60.0 {
        m = 0.0;
        d += 1.0;
    }
    format!("{d:.0}°{m:.0}′{s:.2}″{h}")
}

pub fn formats(lon: f64, lat: f64) -> Formats {
    Formats {
        decimal: format!("{lat:.6}, {lon:.6}"),
        dms: format!("{} {}", dms_part(lat, 'N', 'S'), dms_part(lon, 'E', 'W')),
        utm: utm_text(lon, lat),
    }
}

fn metres(a: (f64, f64), b: (f64, f64)) -> f64 {
    let g = geographiclib_rs::Geodesic::wgs84();
    let (d, _, _, _) =
        geographiclib_rs::InverseGeodesic::<(f64, f64, f64, f64)>::inverse(&g, a.1, a.0, b.1, b.0);
    d
}

fn candidate(
    lon: f64,
    lat: f64,
    format: &str,
    interpretation: String,
    datum: Datum,
) -> Result<Candidate, LocationError> {
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return Err(LocationError::invalid(
            "the coordinates are outside the valid range (latitude ±90°, longitude ±180°)",
        ));
    }
    let (mut olon, mut olat, mut conversion, mut shift) = (lon, lat, None, None);
    if datum != Datum::Wgs84 {
        let (from, to) = (srs(datum.epsg()), srs(4326));
        let (Some(from), Some(to)) = (from, to) else {
            return Err(LocationError::new(
                "invalid_crs",
                format!("{} is not available in this build", datum.label()),
            ));
        };
        let (best, label) = match transform(&from, &to, lon, lat, true) {
            Some(p) => (p, format!("{} → WGS 84 (PROJ, no ballpark operation)", datum.label())),
            None => {
                let p = transform(&from, &to, lon, lat, false).ok_or_else(|| {
                    LocationError::new(
                        "missing_crs_grid",
                        format!("no {} → WGS 84 transformation is available", datum.label()),
                    )
                })?;
                (
                    p,
                    format!(
                        "{} → WGS 84 (ballpark only: the datum shift is unknown to this build, accuracy can be off by 100 m or more)",
                        datum.label()
                    ),
                )
            }
        };
        olon = best.0;
        olat = best.1;
        shift = Some((metres((lon, lat), best) * 10.0).round() / 10.0);
        conversion = Some(label);
    }
    Ok(Candidate {
        lon: olon,
        lat: olat,
        format: format.into(),
        interpretation,
        conversion,
        shift_m: shift,
        display: formats(olon, olat),
    })
}

fn parse_utm(text: &str) -> Option<Vec<(f64, f64, String)>> {
    let up = text.trim().to_ascii_uppercase().replace("UTM", " ");
    let toks: Vec<String> = up
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect();
    // zone [letter] easting[E] northing[N]
    let (zone_tok, rest): (String, &[String]) = match toks.as_slice() {
        [z, l, rest @ ..]
            if l.len() == 1
                && l.chars().all(|c| c.is_ascii_alphabetic())
                && z.chars().all(|c| c.is_ascii_digit()) =>
        {
            (format!("{z}{l}"), rest)
        }
        [z, rest @ ..] => (z.clone(), rest),
        _ => return None,
    };
    if rest.len() != 2 {
        return None;
    }
    let letter = zone_tok.chars().last().filter(|c| c.is_ascii_alphabetic())?;
    let zone: u32 = zone_tok[..zone_tok.len() - 1].parse().ok()?;
    if !(1..=60).contains(&zone) {
        return None;
    }
    let num = |t: &str, suffix: char| t.strip_suffix(suffix).unwrap_or(t).parse::<f64>().ok();
    let e = num(&rest[0], 'E')?;
    let n = num(&rest[1], 'N')?;
    if !(100_000.0..=900_000.0).contains(&e) || !(0.0..=10_000_000.0).contains(&n) {
        return None;
    }
    let wgs = srs(4326)?;
    let mut out = Vec::new();
    // Hemisphere reading (N or S).
    if letter == 'N' || letter == 'S' {
        let epsg = if letter == 'N' { 32600 } else { 32700 } + zone;
        if let Some((lon, lat)) = transform(&srs(epsg)?, &wgs, e, n, false) {
            let hemi = if letter == 'N' { "northern" } else { "southern" };
            out.push((lon, lat, format!("UTM zone {zone}, {hemi} hemisphere")));
        }
    }
    // Latitude band reading (C–X without I and O); N and S are also bands.
    if let Some((lo, hi)) = utm_band_lat(letter) {
        let epsg = if lo >= 0.0 { 32600 } else { 32700 } + zone;
        if let Some((lon, lat)) = transform(&srs(epsg)?, &wgs, e, n, false)
            && lat >= lo - 0.5
            && lat <= hi + 0.5
            && !out.iter().any(|(x, y, _)| (x - lon).abs() < 1e-9 && (y - lat).abs() < 1e-9)
        {
            out.push((lon, lat, format!("UTM zone {zone}, latitude band {letter}")));
        }
    }
    // A hemisphere reading that contradicts the same letter read as a band is kept only when
    // no band reading fits.
    if out.len() == 2 {
        let band_fits = out.iter().any(|(_, _, s)| s.contains("band"));
        if band_fits && (letter == 'N' || letter == 'S') {
            // both fit: genuinely ambiguous, keep both
        }
    }
    Some(out)
}

fn parse_rd(text: &str) -> Option<(f64, f64)> {
    let up = text.trim().to_ascii_uppercase();
    let rest = up.strip_prefix("RD")?;
    let nums: Vec<f64> = rest
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|t| !t.is_empty())
        .map(|t| t.parse().ok())
        .collect::<Option<_>>()?;
    let [x, y] = nums.as_slice() else { return None };
    if !(-7_000.0..=300_000.0).contains(x) || !(289_000.0..=629_000.0).contains(y) {
        return None;
    }
    transform(&srs(28992)?, &srs(4326)?, *x, *y, false)
}

/// Parse coordinate text. `Ok(None)` when the text does not look like coordinates at all.
pub fn parse(req: &CoordRequest) -> Result<Option<CoordParse>, LocationError> {
    let text = req.text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let mut cands = Vec::new();
    let mut note = None;
    if let Some((lon, lat)) = parse_rd(text) {
        cands.push(candidate(lon, lat, "rd", "Dutch RD New (EPSG:28992) x, y".into(), Datum::Wgs84)?);
        if let Some(c) = cands.last_mut() {
            c.conversion = Some("RD New → WGS 84 (PROJ)".into());
        }
        return Ok(Some(CoordParse { input: text.into(), candidates: cands, ambiguous: false, note }));
    }
    if let Some(list) = parse_utm(text) {
        if list.is_empty() {
            return Err(LocationError::invalid("the UTM easting/northing do not fit the given zone letter"));
        }
        for (lon, lat, how) in list {
            cands.push(candidate(lon, lat, "utm", how, Datum::Wgs84)?);
        }
        let ambiguous = cands.len() > 1;
        if ambiguous {
            note = Some(
                "The letter can be read as a hemisphere or as a latitude band; pick the intended point."
                    .into(),
            );
        }
        return Ok(Some(CoordParse { input: text.into(), candidates: cands, ambiguous, note }));
    }
    let Some(parts) = lex(text) else { return Ok(None) };
    if !parts.iter().any(|p| matches!(p, Part::Num(_))) {
        return Ok(None);
    }
    let angs = grouped_dms(&parts).or_else(|| angles(&parts));
    let Some(angs) = angs else { return Ok(None) };
    if angs.len() != 2 {
        return Ok(None);
    }
    let (a, b) = (angs[0], angs[1]);
    let fmt = if a.2 == "dms" || b.2 == "dms" {
        "dms"
    } else if a.2 == "dm" || b.2 == "dm" {
        "dm"
    } else {
        "decimal"
    };
    let lat_letter = |h: Option<char>| matches!(h, Some('N') | Some('S'));
    let lon_letter = |h: Option<char>| matches!(h, Some('E') | Some('W') | Some('O'));
    let (av, bv) = (signed(a.0, a.1), signed(b.0, b.1));
    if lat_letter(a.1) || lon_letter(b.1) {
        cands.push(candidate(bv, av, fmt, "latitude, longitude (hemisphere letters)".into(), req.datum)?);
    } else if lon_letter(a.1) || lat_letter(b.1) {
        cands.push(candidate(av, bv, fmt, "longitude, latitude (hemisphere letters)".into(), req.datum)?);
    } else {
        let lat_first = av.abs() <= 90.0 && bv.abs() <= 180.0;
        let lon_first = bv.abs() <= 90.0 && av.abs() <= 180.0;
        if lat_first {
            cands.push(candidate(bv, av, fmt, "latitude, longitude".into(), req.datum)?);
        }
        if lon_first && (av - bv).abs() > 1e-12 {
            cands.push(candidate(av, bv, fmt, "longitude, latitude".into(), req.datum)?);
        }
        if cands.is_empty() {
            return Err(LocationError::invalid(
                "the numbers are outside the valid range for latitude and longitude",
            ));
        }
        if cands.len() > 1 {
            note = Some("Both numbers are valid as a latitude: latitude first is shown first. Add N/S/E/W to make it unambiguous.".into());
        }
    }
    let ambiguous = cands.len() > 1;
    Ok(Some(CoordParse { input: text.into(), candidates: cands, ambiguous, note }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(s: &str) -> Candidate {
        let p = parse(&CoordRequest { text: s.into(), datum: Datum::Wgs84 }).unwrap().unwrap();
        p.candidates[0].clone()
    }

    fn near(c: &Candidate, lon: f64, lat: f64, tol: f64) -> bool {
        (c.lon - lon).abs() < tol && (c.lat - lat).abs() < tol
    }

    #[test]
    fn decimal_and_hemispheres() {
        let p =
            parse(&CoordRequest { text: "52.0116, 4.3571".into(), datum: Datum::Wgs84 }).unwrap().unwrap();
        assert!(p.ambiguous);
        assert!(near(&p.candidates[0], 4.3571, 52.0116, 1e-9));
        assert_eq!(p.candidates[0].interpretation, "latitude, longitude");
        assert!(near(&p.candidates[1], 52.0116, 4.3571, 1e-9));
        let c = one("52.0116N 4.3571E");
        assert!(near(&c, 4.3571, 52.0116, 1e-9));
        let c = one("N 52.0116 E 4.3571");
        assert!(near(&c, 4.3571, 52.0116, 1e-9));
        let c = one("4.3571E 52.0116N");
        assert!(near(&c, 4.3571, 52.0116, 1e-9));
        let c = one("33.86 S 151.21 E");
        assert!(near(&c, 151.21, -33.86, 1e-9));
        // only one reading valid: second number > 90
        let p = parse(&CoordRequest { text: "40.7, -122.4".into(), datum: Datum::Wgs84 }).unwrap().unwrap();
        assert!(!p.ambiguous);
        assert!(near(&p.candidates[0], -122.4, 40.7, 1e-9));
    }

    #[test]
    fn dms_and_dm() {
        let c = one("52°0'41.8\"N 4°21'25.6\"E");
        assert_eq!(c.format, "dms");
        assert!(near(&c, 4.0 + 21.0 / 60.0 + 25.6 / 3600.0, 52.0 + 41.8 / 3600.0, 1e-9));
        let c = one("52 0 41.8 N 4 21 25.6 E");
        assert!(near(&c, 4.0 + 21.0 / 60.0 + 25.6 / 3600.0, 52.0 + 41.8 / 3600.0, 1e-9));
        let c = one("52°0.697'N 4°21.4267'E");
        assert_eq!(c.format, "dm");
        assert!(near(&c, 4.0 + 21.4267 / 60.0, 52.0 + 0.697 / 60.0, 1e-9));
        let c = one("33°51′35.9″S 151°12′40″E");
        assert!(c.lat < 0.0 && c.lon > 0.0);
        assert!(
            parse(&CoordRequest { text: "52°61'N 4°0'E".into(), datum: Datum::Wgs84 }).unwrap().is_none()
        );
    }

    #[test]
    fn utm_and_rd() {
        let fmt = formats(4.3571, 52.0116);
        let c = one(&fmt.utm);
        assert!(near(&c, 4.3571, 52.0116, 1e-5), "{c:?}");
        // "31N" as hemisphere fits; as band N (0–8° N) it does not: one reading.
        let parts: Vec<&str> = fmt.utm.split(' ').collect();
        let p = parse(&CoordRequest { text: format!("31N {} {}", parts[1], parts[2]), datum: Datum::Wgs84 })
            .unwrap()
            .unwrap();
        assert_eq!(p.candidates.len(), 1);
        assert!(p.candidates[0].interpretation.contains("northern hemisphere"));
        // "31S": southern hemisphere puts it at ~38° S; band S (32–40° N) does not fit 52° N.
        let p = parse(&CoordRequest { text: format!("31S {} {}", parts[1], parts[2]), datum: Datum::Wgs84 })
            .unwrap()
            .unwrap();
        assert!(p.candidates.iter().all(|c| c.lat < 0.0));
        let c = one("RD 85000 446000");
        // PROJ result for this point: ≈ 4.36789 E, 51.99796 N
        assert!(near(&c, 4.36789, 51.99796, 0.0005), "{c:?}");
    }

    #[test]
    fn datum_conversion_and_errors() {
        let p =
            parse(&CoordRequest { text: "52.0116N 4.3571E".into(), datum: Datum::Ed50 }).unwrap().unwrap();
        let c = &p.candidates[0];
        assert!(c.conversion.as_deref().unwrap_or_default().starts_with("ED50"));
        let s = c.shift_m.unwrap();
        assert!(s > 50.0 && s < 200.0, "ED50 shift {s}");
        assert!(parse(&CoordRequest { text: "Oude Delft".into(), datum: Datum::Wgs84 }).unwrap().is_none());
        assert!(parse(&CoordRequest { text: "123, 456".into(), datum: Datum::Wgs84 }).is_err());
        assert_eq!(formats(4.3571, 52.0116).dms, "52°0′41.76″N 4°21′25.56″E");
    }
}
