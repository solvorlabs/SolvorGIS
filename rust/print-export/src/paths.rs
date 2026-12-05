use std::{fmt, ops::Range};

use serde::{Deserialize, Deserializer, de};

use crate::PathItem;

/// Ordered scene paths with contiguous coordinates and shared paint for consecutive paths.
#[derive(Debug, Clone, Default)]
pub struct Paths {
    coordinates: Vec<[f64; 2]>,
    paths: Vec<PathSpan>,
    paints: Vec<Paint>,
}

#[derive(Debug, Clone, Copy)]
struct PathSpan {
    end: u32,
    paint: u32,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Paint {
    pub(crate) stroke: Option<[f64; 3]>,
    pub(crate) fill: Option<[f64; 4]>,
    pub(crate) width_mm: f64,
    pub(crate) closed: bool,
}

impl Paint {
    fn same_as(&self, other: &Self) -> bool {
        self.stroke.map(|rgb| rgb.map(f64::to_bits)) == other.stroke.map(|rgb| rgb.map(f64::to_bits))
            && self.fill.map(|rgba| rgba.map(f64::to_bits)) == other.fill.map(|rgba| rgba.map(f64::to_bits))
            && self.width_mm.to_bits() == other.width_mm.to_bits()
            && self.closed == other.closed
    }
}

pub(crate) struct PathView<'a> {
    pub(crate) coordinates: &'a [[f64; 2]],
    pub(crate) paint: Paint,
}

pub(crate) trait PathCollection {
    fn len(&self) -> usize;
    fn path(&self, index: usize) -> PathView<'_>;
}

pub(crate) fn iter_paths(
    paths: &impl PathCollection,
    range: Range<usize>,
) -> impl Iterator<Item = PathView<'_>> {
    range.map(|index| paths.path(index))
}

impl PathCollection for Paths {
    fn len(&self) -> usize {
        self.paths.len()
    }

    fn path(&self, index: usize) -> PathView<'_> {
        let start = if index == 0 { 0 } else { self.paths[index - 1].end } as usize;
        let span = self.paths[index];
        PathView {
            coordinates: &self.coordinates[start..span.end as usize],
            paint: self.paints[span.paint as usize],
        }
    }
}

impl PathCollection for Vec<PathItem> {
    fn len(&self) -> usize {
        self.len()
    }

    fn path(&self, index: usize) -> PathView<'_> {
        let p = &self[index];
        PathView {
            coordinates: &p.coords,
            paint: Paint { stroke: p.stroke, fill: p.fill, width_mm: p.width_mm, closed: p.closed },
        }
    }
}

impl<'de> Deserialize<'de> for Paths {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PathList;

        impl<'de> de::Visitor<'de> for PathList {
            type Value = Paths;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a sequence of paths")
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Paths, A::Error> {
                let mut output = Paths::default();
                while let Some(PathItem { coords, stroke, fill, width_mm, closed }) = seq.next_element()? {
                    let paint = Paint { stroke, fill, width_mm, closed };
                    if output.paints.last().is_none_or(|current| !current.same_as(&paint)) {
                        output.paints.push(paint);
                    }
                    output.coordinates.extend(coords);
                    output.paths.push(PathSpan {
                        end: u32::try_from(output.coordinates.len())
                            .map_err(|_| de::Error::custom("too many path coordinates"))?,
                        paint: u32::try_from(output.paints.len() - 1)
                            .map_err(|_| de::Error::custom("too many path styles"))?,
                    });
                }
                Ok(output)
            }
        }

        deserializer.deserialize_seq(PathList)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_keep_coordinates_and_paint_in_draw_order() {
        let paths: Paths = serde_json::from_str(
            r#"[
                {"coords": [[1, 2], [3, 4]], "stroke": [1, 0, 0]},
                {"coords": [], "stroke": [1, 0, 0]},
                {"coords": [[5, 6], [7, 8]], "fill": [0, 1, 0, 0.5], "width_mm": 2, "closed": true},
                {"coords": [[9, 10]], "stroke": [1, 0, 0]}
            ]"#,
        )
        .unwrap();

        let views: Vec<_> = iter_paths(&paths, 0..paths.len()).collect();
        assert_eq!(views[0].coordinates, [[1.0, 2.0], [3.0, 4.0]]);
        assert_eq!(views[0].paint.width_mm, 0.3);
        assert!(views[1].coordinates.is_empty());
        assert!(views[0].paint.same_as(&views[1].paint));
        assert_eq!(paths.paints.len(), 3);
        assert_eq!(views[2].coordinates, [[5.0, 6.0], [7.0, 8.0]]);
        assert_eq!(views[2].paint.fill, Some([0.0, 1.0, 0.0, 0.5]));
        assert_eq!(views[2].paint.width_mm, 2.0);
        assert!(views[2].paint.closed);

        let last = iter_paths(&paths, 3..4).next().unwrap();
        assert_eq!(last.coordinates, [[9.0, 10.0]]);
        assert_eq!(last.paint.stroke, views[0].paint.stroke);
    }
}
