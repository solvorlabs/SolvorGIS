//! PMTiles v3: reader (local file or HTTP ranges), writer and regional extraction.
//!
//! Extraction reads only the directory entries for the requested tiles, so the size of an
//! extract is known exactly before any tile data is transferred. That exact figure is what the
//! package planner reports.

use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

use anyhow::{Context, Result, anyhow, bail};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::net::{self, NetPolicy};

pub const HEADER_LEN: usize = 127;
const ROOT_MAX_ENTRIES: usize = 8192;
const LEAF_ENTRIES: usize = 4096;
pub const MAX_ZOOM: u8 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum TileType {
    Unknown,
    Mvt,
    Png,
    Jpeg,
    Webp,
    Avif,
}

impl TileType {
    fn from(v: u8) -> Self {
        match v {
            1 => Self::Mvt,
            2 => Self::Png,
            3 => Self::Jpeg,
            4 => Self::Webp,
            5 => Self::Avif,
            _ => Self::Unknown,
        }
    }
    fn code(self) -> u8 {
        match self {
            Self::Unknown => 0,
            Self::Mvt => 1,
            Self::Png => 2,
            Self::Jpeg => 3,
            Self::Webp => 4,
            Self::Avif => 5,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Mvt => "mvt",
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Webp => "webp",
            Self::Avif => "avif",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Header {
    pub root_offset: u64,
    pub root_length: u64,
    pub metadata_offset: u64,
    pub metadata_length: u64,
    pub leaf_offset: u64,
    pub leaf_length: u64,
    pub data_offset: u64,
    pub data_length: u64,
    pub addressed_tiles: u64,
    pub tile_entries: u64,
    pub tile_contents: u64,
    pub clustered: bool,
    pub internal_compression: u8,
    pub tile_compression: u8,
    pub tile_type: TileType,
    pub min_zoom: u8,
    pub max_zoom: u8,
    pub min_lon_e7: i32,
    pub min_lat_e7: i32,
    pub max_lon_e7: i32,
    pub max_lat_e7: i32,
    pub center_zoom: u8,
    pub center_lon_e7: i32,
    pub center_lat_e7: i32,
}

fn u64le(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().expect("8 bytes"))
}
fn i32le(b: &[u8], o: usize) -> i32 {
    i32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"))
}

impl Header {
    pub fn parse(b: &[u8]) -> Result<Self> {
        if b.len() < HEADER_LEN || &b[0..7] != b"PMTiles" {
            bail!("not a PMTiles archive");
        }
        if b[7] != 3 {
            bail!("PMTiles version {} is not supported (only v3)", b[7]);
        }
        Ok(Self {
            root_offset: u64le(b, 8),
            root_length: u64le(b, 16),
            metadata_offset: u64le(b, 24),
            metadata_length: u64le(b, 32),
            leaf_offset: u64le(b, 40),
            leaf_length: u64le(b, 48),
            data_offset: u64le(b, 56),
            data_length: u64le(b, 64),
            addressed_tiles: u64le(b, 72),
            tile_entries: u64le(b, 80),
            tile_contents: u64le(b, 88),
            clustered: b[96] == 1,
            internal_compression: b[97],
            tile_compression: b[98],
            tile_type: TileType::from(b[99]),
            min_zoom: b[100],
            max_zoom: b[101],
            min_lon_e7: i32le(b, 102),
            min_lat_e7: i32le(b, 106),
            max_lon_e7: i32le(b, 110),
            max_lat_e7: i32le(b, 114),
            center_zoom: b[118],
            center_lon_e7: i32le(b, 119),
            center_lat_e7: i32le(b, 123),
        })
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(HEADER_LEN);
        b.extend_from_slice(b"PMTiles");
        b.push(3);
        for v in [
            self.root_offset,
            self.root_length,
            self.metadata_offset,
            self.metadata_length,
            self.leaf_offset,
            self.leaf_length,
            self.data_offset,
            self.data_length,
            self.addressed_tiles,
            self.tile_entries,
            self.tile_contents,
        ] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.push(self.clustered as u8);
        b.push(self.internal_compression);
        b.push(self.tile_compression);
        b.push(self.tile_type.code());
        b.push(self.min_zoom);
        b.push(self.max_zoom);
        for v in [self.min_lon_e7, self.min_lat_e7, self.max_lon_e7, self.max_lat_e7] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.push(self.center_zoom);
        b.extend_from_slice(&self.center_lon_e7.to_le_bytes());
        b.extend_from_slice(&self.center_lat_e7.to_le_bytes());
        debug_assert_eq!(b.len(), HEADER_LEN);
        b
    }

    pub fn bounds(&self) -> [f64; 4] {
        [
            self.min_lon_e7 as f64 / 1e7,
            self.min_lat_e7 as f64 / 1e7,
            self.max_lon_e7 as f64 / 1e7,
            self.max_lat_e7 as f64 / 1e7,
        ]
    }
}

// ------------------------------------------------------------------ tile ids (Hilbert)

fn rotate(n: u64, x: &mut u64, y: &mut u64, rx: u64, ry: u64) {
    if ry == 0 {
        if rx == 1 {
            *x = n - 1 - *x;
            *y = n - 1 - *y;
        }
        std::mem::swap(x, y);
    }
}

pub fn zxy_to_id(z: u8, x: u32, y: u32) -> u64 {
    let mut acc: u64 = 0;
    for tz in 0..z {
        acc += (1u64 << tz) * (1u64 << tz);
    }
    let n: u64 = 1 << z;
    let (mut tx, mut ty) = (x as u64, y as u64);
    let mut d: u64 = 0;
    let mut s = n / 2;
    while s > 0 {
        let rx = u64::from(tx & s > 0);
        let ry = u64::from(ty & s > 0);
        d += s * s * ((3 * rx) ^ ry);
        rotate(n, &mut tx, &mut ty, rx, ry);
        s /= 2;
    }
    acc + d
}

pub fn id_to_zxy(id: u64) -> (u8, u32, u32) {
    let mut acc: u64 = 0;
    for z in 0..=MAX_ZOOM {
        let num = 1u64 << (2 * z as u64);
        if acc + num > id {
            let mut t = id - acc;
            let n: u64 = 1 << z;
            let (mut tx, mut ty) = (0u64, 0u64);
            let mut s = 1;
            while s < n {
                let rx = 1 & (t / 2);
                let ry = 1 & (t ^ rx);
                rotate(s, &mut tx, &mut ty, rx, ry);
                tx += s * rx;
                ty += s * ry;
                t /= 4;
                s *= 2;
            }
            return (z, tx as u32, ty as u32);
        }
        acc += num;
    }
    (MAX_ZOOM, 0, 0)
}

// ------------------------------------------------------------------ directories

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub tile_id: u64,
    pub offset: u64,
    pub length: u32,
    /// 0 = the entry points to a leaf directory.
    pub run_length: u32,
}

fn read_varint(b: &[u8], i: &mut usize) -> Result<u64> {
    let mut v: u64 = 0;
    let mut shift = 0;
    loop {
        let byte = *b.get(*i).ok_or_else(|| anyhow!("truncated PMTiles directory"))?;
        *i += 1;
        v |= ((byte & 0x7f) as u64) << shift;
        if byte & 0x80 == 0 {
            return Ok(v);
        }
        shift += 7;
        if shift > 63 {
            bail!("invalid varint");
        }
    }
}

fn write_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

pub fn decompress(kind: u8, b: &[u8]) -> Result<Vec<u8>> {
    match kind {
        0 | 1 => Ok(b.to_vec()),
        2 => {
            let mut out = Vec::new();
            GzDecoder::new(b).read_to_end(&mut out)?;
            Ok(out)
        }
        k => bail!("PMTiles compression {k} is not supported (gzip or none only)"),
    }
}

fn gzip(b: &[u8]) -> Result<Vec<u8>> {
    let mut e = GzEncoder::new(Vec::new(), Compression::default());
    e.write_all(b)?;
    Ok(e.finish()?)
}

pub fn decode_directory(b: &[u8]) -> Result<Vec<Entry>> {
    let mut i = 0;
    let n = read_varint(b, &mut i)? as usize;
    if n > 10_000_000 {
        bail!("PMTiles directory too large");
    }
    let mut e = vec![Entry { tile_id: 0, offset: 0, length: 0, run_length: 0 }; n];
    let mut last = 0u64;
    for x in e.iter_mut() {
        last += read_varint(b, &mut i)?;
        x.tile_id = last;
    }
    for x in e.iter_mut() {
        x.run_length = read_varint(b, &mut i)? as u32;
    }
    for x in e.iter_mut() {
        x.length = read_varint(b, &mut i)? as u32;
    }
    for k in 0..n {
        let v = read_varint(b, &mut i)?;
        e[k].offset =
            if v == 0 && k > 0 { e[k - 1].offset + e[k - 1].length as u64 } else { v.saturating_sub(1) };
    }
    Ok(e)
}

pub fn encode_directory(entries: &[Entry]) -> Vec<u8> {
    let mut out = Vec::new();
    write_varint(&mut out, entries.len() as u64);
    let mut last = 0u64;
    for e in entries {
        write_varint(&mut out, e.tile_id - last);
        last = e.tile_id;
    }
    for e in entries {
        write_varint(&mut out, e.run_length as u64);
    }
    for e in entries {
        write_varint(&mut out, e.length as u64);
    }
    for (k, e) in entries.iter().enumerate() {
        if k > 0 && e.offset == entries[k - 1].offset + entries[k - 1].length as u64 {
            write_varint(&mut out, 0);
        } else {
            write_varint(&mut out, e.offset + 1);
        }
    }
    out
}

fn find(entries: &[Entry], id: u64) -> Option<Entry> {
    // Last entry with tile_id <= id.
    let idx = entries.partition_point(|e| e.tile_id <= id);
    if idx == 0 {
        return None;
    }
    let e = entries[idx - 1];
    if e.run_length == 0 || id < e.tile_id + e.run_length as u64 { Some(e) } else { None }
}

// ------------------------------------------------------------------ reading

pub trait RangeSource {
    fn read(&mut self, offset: u64, len: u64) -> Result<Vec<u8>>;
}

impl RangeSource for File {
    fn read(&mut self, offset: u64, len: u64) -> Result<Vec<u8>> {
        self.seek(SeekFrom::Start(offset))?;
        let mut b = vec![0u8; len as usize];
        self.read_exact(&mut b)?;
        Ok(b)
    }
}

pub struct HttpSource {
    pub url: String,
    pub policy: NetPolicy,
    pub bytes_read: u64,
}

impl RangeSource for HttpSource {
    fn read(&mut self, offset: u64, len: u64) -> Result<Vec<u8>> {
        if len == 0 {
            return Ok(vec![]);
        }
        let mut r = net::get_range(&self.url, offset, Some(offset + len - 1), &self.policy)?;
        if r.status().as_u16() != 206 {
            bail!("{} ignored the byte-range request", net::short(&self.url));
        }
        let mut b = Vec::with_capacity(len as usize);
        r.read_to_end(&mut b)?;
        if b.len() as u64 != len {
            bail!("short range read from {}", net::short(&self.url));
        }
        self.bytes_read += len;
        Ok(b)
    }
}

pub struct Reader<S: RangeSource> {
    src: S,
    pub header: Header,
    root: Vec<Entry>,
    leaves: HashMap<u64, Vec<Entry>>,
}

impl Reader<File> {
    pub fn open(path: &Path) -> Result<Self> {
        Self::new(File::open(path).with_context(|| format!("open {}", path.display()))?)
    }
}

impl<S: RangeSource> Reader<S> {
    pub fn new(mut src: S) -> Result<Self> {
        let h = Header::parse(&src.read(0, HEADER_LEN as u64)?)?;
        let root =
            decode_directory(&decompress(h.internal_compression, &src.read(h.root_offset, h.root_length)?)?)?;
        Ok(Self { src, header: h, root, leaves: HashMap::new() })
    }

    pub fn into_source(self) -> S {
        self.src
    }

    pub fn metadata(&mut self) -> Result<Vec<u8>> {
        let h = self.header.clone();
        decompress(h.internal_compression, &self.src.read(h.metadata_offset, h.metadata_length)?)
    }

    fn leaf(&mut self, e: &Entry) -> Result<&Vec<Entry>> {
        if !self.leaves.contains_key(&e.offset) {
            let h = &self.header;
            let raw = self.src.read(h.leaf_offset + e.offset, e.length as u64)?;
            let d = decode_directory(&decompress(h.internal_compression, &raw)?)?;
            self.leaves.insert(e.offset, d);
        }
        Ok(&self.leaves[&e.offset])
    }

    /// The data-section entry (offset, length) for a tile id.
    pub fn locate(&mut self, id: u64) -> Result<Option<(u64, u32)>> {
        let mut dir = self.root.clone();
        for _ in 0..4 {
            match find(&dir, id) {
                None => return Ok(None),
                Some(e) if e.run_length > 0 => return Ok(Some((e.offset, e.length))),
                Some(e) => dir = self.leaf(&e)?.clone(),
            }
        }
        bail!("PMTiles directory nesting too deep")
    }

    pub fn tile(&mut self, z: u8, x: u32, y: u32) -> Result<Option<Vec<u8>>> {
        match self.locate(zxy_to_id(z, x, y))? {
            None => Ok(None),
            Some((o, l)) => Ok(Some(self.src.read(self.header.data_offset + o, l as u64)?)),
        }
    }

    pub fn read_data(&mut self, offset: u64, len: u64) -> Result<Vec<u8>> {
        let o = self.header.data_offset + offset;
        self.src.read(o, len)
    }
}

// ------------------------------------------------------------------ writing

pub struct Writer {
    tiles: Vec<(u64, Vec<u8>)>,
}

impl Writer {
    pub fn new() -> Self {
        Self { tiles: vec![] }
    }
    pub fn add(&mut self, id: u64, data: Vec<u8>) {
        self.tiles.push((id, data));
    }
    pub fn len(&self) -> usize {
        self.tiles.len()
    }
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Write the archive; `template` supplies tile type/compression; bounds and zooms are computed.
    pub fn finish(
        mut self,
        path: &Path,
        template: &Header,
        metadata: &[u8],
        bounds: [f64; 4],
    ) -> Result<u64> {
        self.tiles.sort_by_key(|t| t.0);
        self.tiles.dedup_by_key(|t| t.0);
        let mut data: Vec<u8> = Vec::new();
        let mut seen: HashMap<[u8; 32], (u64, u32)> = HashMap::new();
        let mut entries: Vec<Entry> = Vec::new();
        for (id, bytes) in &self.tiles {
            let h: [u8; 32] = Sha256::digest(bytes).into();
            let (off, len) = *seen.entry(h).or_insert_with(|| {
                let o = data.len() as u64;
                data.extend_from_slice(bytes);
                (o, bytes.len() as u32)
            });
            if let Some(last) = entries.last_mut()
                && last.offset == off
                && last.length == len
                && last.tile_id + last.run_length as u64 == *id
            {
                last.run_length += 1;
                continue;
            }
            entries.push(Entry { tile_id: *id, offset: off, length: len, run_length: 1 });
        }
        let (root, leaves) = if entries.len() <= ROOT_MAX_ENTRIES {
            (gzip(&encode_directory(&entries))?, Vec::new())
        } else {
            let mut leaf_bytes = Vec::new();
            let mut root_entries = Vec::new();
            for chunk in entries.chunks(LEAF_ENTRIES) {
                let enc = gzip(&encode_directory(chunk))?;
                root_entries.push(Entry {
                    tile_id: chunk[0].tile_id,
                    offset: leaf_bytes.len() as u64,
                    length: enc.len() as u32,
                    run_length: 0,
                });
                leaf_bytes.extend_from_slice(&enc);
            }
            (gzip(&encode_directory(&root_entries))?, leaf_bytes)
        };
        let meta = gzip(metadata)?;
        let zooms: Vec<u8> = self.tiles.iter().map(|t| id_to_zxy(t.0).0).collect();
        let (minz, maxz) =
            (zooms.iter().copied().min().unwrap_or(0), zooms.iter().copied().max().unwrap_or(0));
        let mut h = template.clone();
        h.root_offset = HEADER_LEN as u64;
        h.root_length = root.len() as u64;
        h.metadata_offset = h.root_offset + h.root_length;
        h.metadata_length = meta.len() as u64;
        h.leaf_offset = h.metadata_offset + h.metadata_length;
        h.leaf_length = leaves.len() as u64;
        h.data_offset = h.leaf_offset + h.leaf_length;
        h.data_length = data.len() as u64;
        h.addressed_tiles = self.tiles.len() as u64;
        h.tile_entries = entries.len() as u64;
        h.tile_contents = seen.len() as u64;
        h.clustered = true;
        h.internal_compression = 2;
        h.min_zoom = minz;
        h.max_zoom = maxz;
        h.min_lon_e7 = (bounds[0] * 1e7) as i32;
        h.min_lat_e7 = (bounds[1] * 1e7) as i32;
        h.max_lon_e7 = (bounds[2] * 1e7) as i32;
        h.max_lat_e7 = (bounds[3] * 1e7) as i32;
        h.center_zoom = minz.max(((minz as u16 + maxz as u16) / 2) as u8);
        h.center_lon_e7 = (((bounds[0] + bounds[2]) / 2.0) * 1e7) as i32;
        h.center_lat_e7 = (((bounds[1] + bounds[3]) / 2.0) * 1e7) as i32;
        let mut f = File::create(path)?;
        f.write_all(&h.bytes())?;
        f.write_all(&root)?;
        f.write_all(&meta)?;
        f.write_all(&leaves)?;
        f.write_all(&data)?;
        f.flush()?;
        Ok(h.data_offset + h.data_length)
    }
}

impl Default for Writer {
    fn default() -> Self {
        Self::new()
    }
}

// ------------------------------------------------------------------ extraction

/// Tile x/y range covering a lon/lat box at zoom z (Web Mercator, XYZ scheme).
pub fn tile_range(b: [f64; 4], z: u8) -> (u32, u32, u32, u32) {
    let n = (1u64 << z) as f64;
    let lat_clamp = |l: f64| l.clamp(-85.051_128_78, 85.051_128_78);
    let tx = |lon: f64| (((lon + 180.0) / 360.0 * n).floor().clamp(0.0, n - 1.0)) as u32;
    let ty = |lat: f64| {
        let r = lat_clamp(lat).to_radians();
        (((1.0 - (r.tan() + 1.0 / r.cos()).ln() / std::f64::consts::PI) / 2.0 * n)
            .floor()
            .clamp(0.0, n - 1.0)) as u32
    };
    (tx(b[0]), ty(b[3]), tx(b[2]), ty(b[1]))
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExtractPlan {
    pub tiles: u64,
    pub bytes: u64,
    pub min_zoom: u8,
    pub max_zoom: u8,
}

/// A tile's id, data offset and length.
pub type TileRange = (u64, u64, u32);

/// Tiles that exist for a box and zoom range, with their data offsets (no tile data read).
pub fn plan<S: RangeSource>(
    r: &mut Reader<S>,
    b: [f64; 4],
    minz: u8,
    maxz: u8,
    max_tiles: u64,
) -> Result<(ExtractPlan, Vec<TileRange>)> {
    let (lo, hi) = (minz.max(r.header.min_zoom), maxz.min(r.header.max_zoom));
    let mut found = Vec::new();
    let mut considered = 0u64;
    for z in lo..=hi {
        let (x0, y0, x1, y1) = tile_range(b, z);
        considered += (x1 - x0 + 1) as u64 * (y1 - y0 + 1) as u64;
        if considered > max_tiles {
            bail!(
                "the area needs more than {max_tiles} tiles at zoom {z}; choose a smaller area or lower zoom"
            );
        }
        for x in x0..=x1 {
            for y in y0..=y1 {
                let id = zxy_to_id(z, x, y);
                if let Some((o, l)) = r.locate(id)? {
                    found.push((id, o, l));
                }
            }
        }
    }
    found.sort_by_key(|f| f.1);
    // Distinct contents are stored once in the output.
    let mut uniq: std::collections::HashSet<(u64, u32)> = std::collections::HashSet::new();
    let bytes = found.iter().filter(|f| uniq.insert((f.1, f.2))).map(|f| f.2 as u64).sum();
    Ok((ExtractPlan { tiles: found.len() as u64, bytes, min_zoom: lo, max_zoom: hi }, found))
}

/// Extract tiles for a box/zoom range into a new archive at `out`. Returns the plan executed.
pub fn extract<S: RangeSource>(
    r: &mut Reader<S>,
    b: [f64; 4],
    minz: u8,
    maxz: u8,
    out: &Path,
    max_tiles: u64,
) -> Result<ExtractPlan> {
    let (plan, found) = plan(r, b, minz, maxz, max_tiles)?;
    if found.is_empty() {
        bail!("the archive has no tiles in this area and zoom range");
    }
    let mut w = Writer::new();
    // Read coalesced ranges (adjacent tiles are usually contiguous in clustered archives).
    let mut i = 0;
    while i < found.len() {
        let start = found[i].1;
        let mut end = start + found[i].2 as u64;
        let mut j = i + 1;
        while j < found.len()
            && found[j].1 <= end + 65_536
            && found[j].1 + found[j].2 as u64 - start <= 16 << 20
        {
            end = end.max(found[j].1 + found[j].2 as u64);
            j += 1;
        }
        let chunk = r.read_data(start, end - start)?;
        for f in &found[i..j] {
            let a = (f.1 - start) as usize;
            w.add(f.0, chunk[a..a + f.2 as usize].to_vec());
        }
        i = j;
    }
    let meta = r.metadata().unwrap_or_else(|_| b"{}".to_vec());
    let hb = r.header.bounds();
    let bounds = [b[0].max(hb[0]), b[1].max(hb[1]), b[2].min(hb[2]), b[3].min(hb[3])];
    let template = r.header.clone();
    w.finish(out, &template, &meta, bounds)?;
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hilbert_ids_roundtrip_and_match_the_spec() {
        // Values from the PMTiles v3 specification.
        assert_eq!(zxy_to_id(0, 0, 0), 0);
        assert_eq!(zxy_to_id(1, 0, 0), 1);
        assert_eq!(zxy_to_id(1, 0, 1), 2);
        assert_eq!(zxy_to_id(1, 1, 1), 3);
        assert_eq!(zxy_to_id(1, 1, 0), 4);
        assert_eq!(zxy_to_id(2, 0, 0), 5);
        for (z, x, y) in [(3u8, 5u32, 2u32), (12, 2104, 1350), (16, 33677, 21612), (20, 1, 1048575)] {
            assert_eq!(id_to_zxy(zxy_to_id(z, x, y)), (z, x, y));
        }
    }

    #[test]
    fn directory_roundtrip() {
        let e = vec![
            Entry { tile_id: 5, offset: 0, length: 10, run_length: 1 },
            Entry { tile_id: 6, offset: 10, length: 20, run_length: 3 },
            Entry { tile_id: 20, offset: 0, length: 10, run_length: 1 },
        ];
        assert_eq!(decode_directory(&encode_directory(&e)).unwrap(), e);
    }
}
