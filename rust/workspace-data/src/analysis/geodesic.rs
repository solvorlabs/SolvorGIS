//! Geodesic distances on the WGS 84 ellipsoid (Karney's algorithm, accurate to nanometres).

use geographiclib_rs::{Geodesic, InverseGeodesic};

/// Distance in metres between two lon/lat points.
pub fn distance_m(lon1: f64, lat1: f64, lon2: f64, lat2: f64) -> f64 {
    let s12: f64 = Geodesic::wgs84().inverse(lat1, lon1, lat2, lon2);
    s12
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_reference_values() {
        // Karney (2013) test set: JFK to LHR is about 5 551 km.
        let d = distance_m(-73.7781, 40.6413, -0.4543, 51.4700);
        assert!((d - 5_554_000.0).abs() < 10_000.0, "{d}");
        // One degree of longitude at 80° N on WGS 84: 19 393.6 m.
        let d = distance_m(10.0, 80.0, 11.0, 80.0);
        assert!((d - 19_393.6).abs() < 1.0, "{d}");
    }
}
