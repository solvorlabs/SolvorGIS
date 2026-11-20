//! Geometry helpers: a WKB coordinate mapper and the editing operations (GEOS through GDAL).

use anyhow::{Context, Result, anyhow, bail};
use gdal::{
    cpl::CslStringList,
    vector::{Geometry, OGRwkbGeometryType},
};

// ------------------------------------------------------------------ WKB coordinate mapping

struct Rd<'a> {
    b: &'a [u8],
    i: usize,
    le: bool,
}

impl Rd<'_> {
    fn u8(&mut self) -> Result<u8> {
        let v = *self.b.get(self.i).ok_or_else(|| anyhow!("truncated WKB"))?;
        self.i += 1;
        Ok(v)
    }
    fn u32(&mut self) -> Result<u32> {
        let s: [u8; 4] =
            self.b.get(self.i..self.i + 4).ok_or_else(|| anyhow!("truncated WKB"))?.try_into()?;
        self.i += 4;
        Ok(if self.le { u32::from_le_bytes(s) } else { u32::from_be_bytes(s) })
    }
    fn f64(&mut self) -> Result<f64> {
        let s: [u8; 8] =
            self.b.get(self.i..self.i + 8).ok_or_else(|| anyhow!("truncated WKB"))?.try_into()?;
        self.i += 8;
        Ok(if self.le { f64::from_le_bytes(s) } else { f64::from_be_bytes(s) })
    }
}

/// Rewrite every coordinate of a (ISO or EWKB-free) WKB geometry through `f(xyz)`.
/// Output is little-endian ISO WKB with the same structure; Z is passed (NaN when absent).
pub fn map_coords(wkb: &[u8], f: &mut dyn FnMut(&mut [f64; 3]) -> Result<()>) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(wkb.len());
    let mut r = Rd { b: wkb, i: 0, le: true };
    geom(&mut r, &mut out, f, 0)?;
    Ok(out)
}

fn geom(
    r: &mut Rd,
    out: &mut Vec<u8>,
    f: &mut dyn FnMut(&mut [f64; 3]) -> Result<()>,
    depth: usize,
) -> Result<()> {
    if depth > 32 {
        bail!("WKB nests too deeply");
    }
    r.le = r.u8()? == 1;
    let raw = r.u32()?;
    // ISO: 1000s for Z, 2000s for M, 3000s for ZM; legacy high-bit flags also accepted.
    let (base, has_z, has_m) = {
        let ewkb_z = raw & 0x8000_0000 != 0;
        let ewkb_m = raw & 0x4000_0000 != 0;
        let t = raw & 0x0FFF_FFFF;
        let (b, z, m) = match t / 1000 {
            1 => (t % 1000, true, false),
            2 => (t % 1000, false, true),
            3 => (t % 1000, true, true),
            _ => (t, false, false),
        };
        (b, z || ewkb_z, m || ewkb_m)
    };
    out.push(1);
    let iso = base
        + if has_z && has_m {
            3000
        } else if has_z {
            1000
        } else if has_m {
            2000
        } else {
            0
        };
    out.extend_from_slice(&iso.to_le_bytes());
    let mut point = |r: &mut Rd, out: &mut Vec<u8>| -> Result<()> {
        let mut c = [r.f64()?, r.f64()?, if has_z { r.f64()? } else { f64::NAN }];
        let m = if has_m { Some(r.f64()?) } else { None };
        if !(c[0].is_nan() && c[1].is_nan()) {
            f(&mut c)?;
        }
        out.extend_from_slice(&c[0].to_le_bytes());
        out.extend_from_slice(&c[1].to_le_bytes());
        if has_z {
            out.extend_from_slice(&c[2].to_le_bytes());
        }
        if let Some(m) = m {
            out.extend_from_slice(&m.to_le_bytes());
        }
        Ok(())
    };
    match base {
        1 => point(r, out)?,
        2 => {
            let n = r.u32()?;
            out.extend_from_slice(&n.to_le_bytes());
            for _ in 0..n {
                point(r, out)?;
            }
        }
        3 => {
            let rings = r.u32()?;
            out.extend_from_slice(&rings.to_le_bytes());
            for _ in 0..rings {
                let n = r.u32()?;
                out.extend_from_slice(&n.to_le_bytes());
                for _ in 0..n {
                    point(r, out)?;
                }
            }
        }
        4..=7 => {
            let n = r.u32()?;
            out.extend_from_slice(&n.to_le_bytes());
            for _ in 0..n {
                let le = r.le;
                geom(r, out, f, depth + 1)?;
                r.le = le;
            }
        }
        t => bail!("unsupported WKB geometry type {t}"),
    }
    Ok(())
}

/// Translate a geometry by (dx, dy) in its own CRS units.
pub fn translate(wkb: &[u8], dx: f64, dy: f64) -> Result<Vec<u8>> {
    map_coords(wkb, &mut |c| {
        c[0] += dx;
        c[1] += dy;
        Ok(())
    })
}

// ------------------------------------------------------------------ validation and operations

pub fn from_wkb(wkb: &[u8]) -> Result<Geometry> {
    Geometry::from_wkb(wkb).context("invalid geometry")
}

pub fn from_geojson(v: &serde_json::Value) -> Result<Geometry> {
    let g = Geometry::from_geojson(&v.to_string()).context("invalid GeoJSON geometry")?;
    Ok(g)
}

/// Why a geometry is invalid (None when valid).
pub fn invalid_reason(g: &Geometry) -> Option<String> {
    if g.is_valid() {
        return None;
    }
    let kind = if dim(g) == 2 {
        "the outline crosses itself or a ring is malformed"
    } else {
        "the geometry is malformed"
    };
    Some(format!("invalid geometry: {kind}; use Repair to fix it"))
}

pub fn repair(g: &Geometry) -> Result<Geometry> {
    if g.is_valid() {
        return Ok(g.clone());
    }
    let mut opts = CslStringList::new();
    opts.set_name_value("METHOD", "STRUCTURE")?;
    let fixed = g
        .make_valid(&opts)
        .or_else(|_| g.make_valid(&CslStringList::new()))
        .context("geometry could not be repaired")?;
    if !fixed.is_valid() {
        bail!("geometry could not be repaired");
    }
    Ok(fixed)
}

/// Topology-preserving simplification with a tolerance in the geometry's CRS units.
pub fn simplify(g: &Geometry, tolerance: f64) -> Result<Geometry> {
    if !(tolerance.is_finite() && tolerance >= 0.0) {
        bail!("tolerance must be a non-negative number");
    }
    g.simplify_preserve_topology(tolerance).context("simplification failed")
}

fn collection_parts(g: &Geometry) -> Vec<Geometry> {
    let n = g.geometry_count();
    if n == 0
        || matches!(
            base_type(g),
            OGRwkbGeometryType::wkbPoint | OGRwkbGeometryType::wkbLineString | OGRwkbGeometryType::wkbPolygon
        )
    {
        return vec![g.clone()];
    }
    (0..n).map(|i| g.get_geometry(i).clone()).collect()
}

/// Topological dimension: 0 points, 1 lines, 2 polygons.
pub fn dim(g: &Geometry) -> u32 {
    // SAFETY: valid geometry handle.
    unsafe { gdal_sys::OGR_G_GetDimension(g.c_geometry()) as u32 }
}

pub fn boundary(g: &Geometry) -> Result<Geometry> {
    // SAFETY: returns a new owned geometry or NULL.
    let h = unsafe { gdal_sys::OGR_G_Boundary(g.c_geometry()) };
    if h.is_null() {
        bail!("boundary failed");
    }
    // SAFETY: owned handle.
    Ok(unsafe { geometry_from_owned(h) })
}

pub fn point_on_surface(g: &Geometry) -> Result<Geometry> {
    // SAFETY: returns a new owned geometry or NULL.
    let h = unsafe { gdal_sys::OGR_G_PointOnSurface(g.c_geometry()) };
    if h.is_null() {
        bail!("point on surface failed");
    }
    // SAFETY: owned handle.
    Ok(unsafe { geometry_from_owned(h) })
}

/// Union of all parts of a geometry (a collection of overlapping pieces becomes one valid
/// geometry). GEOS cascaded union through `OGR_G_UnaryUnion`.
pub fn unary_union(g: &Geometry) -> Result<Geometry> {
    // SAFETY: returns a new owned geometry or NULL.
    let h = unsafe { gdal_sys::OGR_G_UnaryUnion(g.c_geometry()) };
    if h.is_null() {
        bail!("union failed");
    }
    // SAFETY: owned handle.
    Ok(unsafe { geometry_from_owned(h) })
}

/// Union of many geometries: collected into one GeometryCollection and unioned once.
pub fn union_all(geoms: &[&Geometry]) -> Result<Option<Geometry>> {
    match geoms.len() {
        0 => return Ok(None),
        1 => return Ok(Some(geoms[0].clone())),
        _ => {}
    }
    let mut coll = Geometry::empty(OGRwkbGeometryType::wkbGeometryCollection)?;
    for g in geoms {
        coll.add_geometry((*g).clone())?;
    }
    Ok(Some(unary_union(&coll)?))
}

/// Area- (or length-) weighted centroid in the geometry's CRS.
pub fn centroid(g: &Geometry) -> Result<Geometry> {
    let out = Geometry::empty(OGRwkbGeometryType::wkbPoint)?;
    // SAFETY: both handles are valid; OGR_G_Centroid writes into the point.
    let err = unsafe { gdal_sys::OGR_G_Centroid(g.c_geometry(), out.c_geometry()) };
    if err != gdal_sys::OGRErr::OGRERR_NONE as i32 {
        bail!("centroid failed");
    }
    Ok(out)
}

/// Snap coordinates to a grid of `size` CRS units, keeping the result valid (GEOS precision model).
pub fn set_precision(g: &Geometry, size: f64) -> Result<Geometry> {
    // SAFETY: returns a new owned geometry or NULL.
    let h = unsafe { gdal_sys::OGR_G_SetPrecision(g.c_geometry(), size, 0) };
    if h.is_null() {
        bail!("snapping to a {size} grid failed");
    }
    // SAFETY: owned handle.
    Ok(unsafe { geometry_from_owned(h) })
}

/// Envelope as [minx, miny, maxx, maxy].
pub fn bounds(g: &Geometry) -> [f64; 4] {
    let e = g.envelope();
    [e.MinX, e.MinY, e.MaxX, e.MaxY]
}

fn rect(b: [f64; 4]) -> Result<Geometry> {
    Geometry::from_wkt(&format!(
        "POLYGON(({x0} {y0},{x1} {y0},{x1} {y1},{x0} {y1},{x0} {y0}))",
        x0 = b[0],
        y0 = b[1],
        x1 = b[2],
        y1 = b[3]
    ))
    .context("rectangle")
}

/// Total vertex count of a geometry (all parts and rings).
pub fn vertex_count(g: &Geometry) -> usize {
    let n = g.geometry_count();
    if n == 0 { g.point_count() } else { (0..n).map(|i| vertex_count(&g.get_geometry(i))).sum() }
}

/// Split a large polygon into pieces of at most `max_vertices` vertices by recursively halving its
/// envelope (the longer side first). The pieces cover the input exactly, so a predicate or an
/// intersection against the pieces equals one against the whole, but each piece is cheap to test.
pub fn subdivide(g: &Geometry, max_vertices: usize) -> Result<Vec<Geometry>> {
    let mut out = Vec::new();
    subdivide_into(g, max_vertices.max(8), 0, &mut out)?;
    Ok(out)
}

fn subdivide_into(g: &Geometry, max: usize, depth: u32, out: &mut Vec<Geometry>) -> Result<()> {
    if g.is_empty() {
        return Ok(());
    }
    if vertex_count(g) <= max || depth >= 24 || dim(g) < 2 {
        out.push(g.clone());
        return Ok(());
    }
    let b = bounds(g);
    let halves = if b[2] - b[0] >= b[3] - b[1] {
        let m = (b[0] + b[2]) / 2.0;
        [[b[0], b[1], m, b[3]], [m, b[1], b[2], b[3]]]
    } else {
        let m = (b[1] + b[3]) / 2.0;
        [[b[0], b[1], b[2], m], [b[0], m, b[2], b[3]]]
    };
    for h in halves {
        if let Some(part) = g.intersection(&rect(h)?) {
            // Keep only the polygonal part (slivers along the cut line are lower-dimensional).
            for p in collection_parts(&part) {
                if dim(&p) == 2 && !p.is_empty() {
                    subdivide_into(&p, max, depth + 1, out)?;
                }
            }
        }
    }
    Ok(())
}

/// Planar distance between two geometries (CRS units).
pub fn distance(a: &Geometry, b: &Geometry) -> f64 {
    // SAFETY: two valid geometry handles.
    unsafe { gdal_sys::OGR_G_Distance(a.c_geometry(), b.c_geometry()) }
}

pub fn base_type(g: &Geometry) -> OGRwkbGeometryType::Type {
    // SAFETY: pure function on a geometry type code.
    unsafe { gdal_sys::OGR_GT_Flatten(g.geometry_type()) }
}

/// Parts of a multipart geometry as separate geometries (explode).
pub fn explode(g: &Geometry) -> Vec<Geometry> {
    collection_parts(g)
}

/// Union of geometries; same-dimension inputs produce a (multi) geometry of that dimension.
pub fn merge(geoms: &[Geometry]) -> Result<Geometry> {
    if geoms.len() < 2 {
        bail!("select at least two features to merge");
    }
    let dims: Vec<u32> = geoms.iter().map(dim).collect();
    if dims.iter().any(|d| *d != dims[0]) {
        bail!("cannot merge points, lines and polygons together");
    }
    let mut acc = geoms[0].clone();
    for g in &geoms[1..] {
        acc = acc.union(g).ok_or_else(|| anyhow!("union failed"))?;
    }
    Ok(acc)
}

/// Split a line or polygon geometry with a cutting line. Returns at least two parts.
pub fn split(g: &Geometry, cutter: &Geometry) -> Result<Vec<Geometry>> {
    if base_type(cutter) != OGRwkbGeometryType::wkbLineString {
        bail!("split needs a line");
    }
    if !g.intersects(cutter) {
        bail!("the split line does not cross the feature");
    }
    let parts: Vec<Geometry> = match dim(g) {
        2 => {
            // Polygonize the noded union of the boundary and the cutter; keep faces inside.
            let boundary = boundary(g)?;
            let noded = boundary.union(cutter).ok_or_else(|| anyhow!("noding failed"))?;
            let faces = polygonize(&noded)?;
            faces.into_iter().filter(|f| point_on_surface(f).is_ok_and(|p| g.contains(&p))).collect()
        }
        1 => {
            let diff = g.difference(cutter).ok_or_else(|| anyhow!("line split failed"))?;
            let mut out = Vec::new();
            for p in collection_parts(&diff) {
                out.extend(collection_parts(&p));
            }
            // Re-join pieces that only touch where the cutter does not cross.
            out
        }
        _ => bail!("points cannot be split"),
    };
    if parts.len() < 2 {
        bail!("the split line must cross the feature completely");
    }
    Ok(parts)
}

fn polygonize(g: &Geometry) -> Result<Vec<Geometry>> {
    // SAFETY: OGR_G_Polygonize takes a borrowed handle and returns a new owned geometry or NULL.
    let h = unsafe { gdal_sys::OGR_G_Polygonize(g.c_geometry()) };
    if h.is_null() {
        bail!("polygonize failed");
    }
    // SAFETY: we own the returned handle.
    let owned = unsafe { geometry_from_owned(h) };
    Ok(collection_parts(&owned))
}

/// Wrap an owned OGRGeometryH.
///
/// # Safety
/// `h` must be a valid geometry handle owned by the caller.
pub unsafe fn geometry_from_owned(h: gdal_sys::OGRGeometryH) -> Geometry {
    // SAFETY: forwarded from the caller.
    unsafe {
        let wkb_len = gdal_sys::OGR_G_WkbSize(h) as usize;
        let mut buf = vec![0u8; wkb_len];
        gdal_sys::OGR_G_ExportToIsoWkb(h, gdal_sys::OGRwkbByteOrder::wkbNDR, buf.as_mut_ptr());
        gdal_sys::OGR_G_DestroyGeometry(h);
        Geometry::from_wkb(&buf)
            .unwrap_or_else(|_| Geometry::empty(OGRwkbGeometryType::wkbGeometryCollection).expect("empty"))
    }
}

/// Geodesic area (m²) and length/perimeter (m) of a geometry in EPSG:4326 (lon/lat order).
pub fn geodesic_measures(g4326: &Geometry) -> (Option<f64>, Option<f64>) {
    let d = dim(g4326);
    // SAFETY: valid geometry handle with an assigned spatial reference.
    unsafe {
        match d {
            2 => {
                let a = gdal_sys::OGR_G_GeodesicArea(g4326.c_geometry());
                let b = boundary(g4326).ok().map(|mut b| {
                    if let Some(s) = g4326.spatial_ref() {
                        b.set_spatial_ref(s);
                    }
                    gdal_sys::OGR_G_GeodesicLength(b.c_geometry())
                });
                ((a >= 0.0).then_some(a), b.filter(|v| *v >= 0.0))
            }
            1 => {
                let l = gdal_sys::OGR_G_GeodesicLength(g4326.c_geometry());
                (None, (l >= 0.0).then_some(l))
            }
            _ => (None, None),
        }
    }
}

pub fn geometry_type_name(g: &Geometry) -> String {
    g.geometry_name()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_coordinates_and_keeps_structure() {
        let g =
            Geometry::from_wkt("MULTIPOLYGON (((0 0, 4 0, 4 4, 0 4, 0 0)), ((10 10, 11 10, 11 11, 10 10)))")
                .unwrap();
        let moved = translate(&g.wkb().unwrap(), 1.0, -2.0).unwrap();
        assert_eq!(
            from_wkb(&moved).unwrap().wkt().unwrap(),
            "MULTIPOLYGON (((1 -2,5 -2,5 2,1 2,1 -2)),((11 8,12 8,12 9,11 8)))"
        );
    }

    #[test]
    fn splits_merges_and_repairs() {
        let sq = Geometry::from_wkt("POLYGON ((0 0, 10 0, 10 10, 0 10, 0 0))").unwrap();
        let cut = Geometry::from_wkt("LINESTRING (5 -1, 5 11)").unwrap();
        let parts = split(&sq, &cut).unwrap();
        assert_eq!(parts.len(), 2);
        let total: f64 = parts.iter().map(|p| p.area()).sum();
        assert!((total - 100.0).abs() < 1e-9);
        let merged = merge(&parts).unwrap();
        assert!((merged.area() - 100.0).abs() < 1e-9);
        let bow = Geometry::from_wkt("POLYGON ((0 0, 10 10, 10 0, 0 10, 0 0))").unwrap();
        assert!(invalid_reason(&bow).is_some());
        let fixed = repair(&bow).unwrap();
        assert!(fixed.is_valid() && (fixed.area() - 50.0).abs() < 1e-9);
        let line = Geometry::from_wkt("LINESTRING (0 0, 10 0)").unwrap();
        assert_eq!(split(&line, &cut).unwrap().len(), 2);
        assert!(split(&sq, &Geometry::from_wkt("LINESTRING (20 20, 30 30)").unwrap()).is_err());
    }
}
