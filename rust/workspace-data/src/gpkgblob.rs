//! GeoPackage geometry blobs (GPKG header + ISO WKB), see OGC 12-128r18 §2.1.3.

use anyhow::{Result, bail};
use gdal::vector::Geometry;

/// Envelope [minx, maxx, miny, maxy] (GeoPackage order).
pub type Envelope = [f64; 4];

pub fn envelope_of_wkb(wkb: &[u8]) -> Result<Option<Envelope>> {
    if Geometry::from_wkb(wkb)?.is_empty() {
        return Ok(None);
    }
    let mut any = false;
    crate::geom::map_coords(wkb, &mut |c| {
        any |= c[0].is_finite() && c[1].is_finite();
        Ok(())
    })?;
    if !any {
        return Ok(None);
    }
    let g = Geometry::from_wkb(wkb)?;
    let e = g.envelope();
    let env = [e.MinX, e.MaxX, e.MinY, e.MaxY];
    // POINT EMPTY is encoded as NaN coordinates in WKB.
    Ok(env.iter().all(|v| v.is_finite()).then_some(env))
}

/// Encode WKB as a GeoPackage blob with an XY envelope (none for empty geometries).
pub fn encode(wkb: &[u8], srs_id: i32) -> Result<Vec<u8>> {
    let env = envelope_of_wkb(wkb)?;
    let mut out = Vec::with_capacity(wkb.len() + 40);
    out.extend_from_slice(b"GP");
    out.push(0); // version 1.0
    let flags: u8 = match env {
        Some(_) => 0b0000_0011,    // little-endian header, envelope type 1 (xy)
        None => 0b0001_0001,       // little-endian header, no envelope, empty geometry
    };
    out.push(flags);
    out.extend_from_slice(&srs_id.to_le_bytes());
    if let Some(e) = env {
        for v in e {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out.extend_from_slice(wkb);
    Ok(out)
}

struct Header {
    envelope: Option<Envelope>,
    empty: bool,
    wkb_offset: usize,
}

fn header(blob: &[u8]) -> Result<Header> {
    if blob.len() < 8 || &blob[..2] != b"GP" {
        bail!("not a GeoPackage geometry blob");
    }
    let flags = blob[3];
    let le = flags & 1 == 1;
    let env_len = match (flags >> 1) & 0b111 {
        0 => 0,
        1 => 4,
        2 | 3 => 6,
        4 => 8,
        e => bail!("invalid GeoPackage envelope indicator {e}"),
    };
    let off = 8 + env_len * 8;
    if blob.len() < off {
        bail!("truncated GeoPackage geometry header");
    }
    let rd = |i: usize| -> f64 {
        let b: [u8; 8] = blob[8 + i * 8..16 + i * 8].try_into().unwrap_or([0; 8]);
        if le { f64::from_le_bytes(b) } else { f64::from_be_bytes(b) }
    };
    let envelope = (env_len >= 4).then(|| [rd(0), rd(1), rd(2), rd(3)]);
    Ok(Header { envelope, empty: flags & 0b1_0000 != 0, wkb_offset: off })
}

/// The WKB inside a GeoPackage blob.
pub fn decode(blob: &[u8]) -> Result<Vec<u8>> {
    let h = header(blob)?;
    Ok(blob[h.wkb_offset..].to_vec())
}

/// Envelope of a blob: from the header when present, else computed from the WKB.
pub fn blob_envelope(blob: &[u8]) -> Result<Option<Envelope>> {
    let h = header(blob)?;
    if h.empty {
        return Ok(None);
    }
    match h.envelope {
        Some(e) => Ok(Some(e)),
        None => envelope_of_wkb(&blob[h.wkb_offset..]),
    }
}

pub fn blob_is_empty(blob: &[u8]) -> Result<bool> {
    Ok(blob_envelope(blob)?.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_with_envelope() {
        let g = Geometry::from_wkt("LINESTRING (1 2, 3 5)").unwrap();
        let wkb = g.wkb().unwrap();
        let blob = encode(&wkb, 4326).unwrap();
        assert_eq!(decode(&blob).unwrap(), wkb);
        assert_eq!(blob_envelope(&blob).unwrap(), Some([1.0, 3.0, 2.0, 5.0]));
        let p = crate::import::iso_wkb(&Geometry::from_wkt("POINT EMPTY").unwrap()).unwrap();
        let blob = encode(&p, 4326).unwrap();
        assert!(blob_is_empty(&blob).unwrap(), "{:?} -> {:?}", p, blob);
    }
}
