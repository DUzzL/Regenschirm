//! Coordinate transforms for providers that publish projected GeoJSON.
//!
//! GeoSphere Austria's WarnAPI sends municipality polygons in MGI /
//! EPSG:31287 (Austria Lambert, metres); the shared map needs WGS84.

/// EPSG:31287 inverse, Bessel ellipsoid.
pub(crate) fn lcc31287_inverse(x: f64, y: f64) -> (f64, f64) {
    let a: f64 = 6377397.155;
    let f: f64 = 1.0 / 299.1528128;
    let e2: f64 = f * (2.0 - f);
    let e: f64 = e2.sqrt();
    let lat1 = 46.0f64.to_radians();
    let lat2 = 49.0f64.to_radians();
    let lat0 = 47.5f64.to_radians();
    // Central meridian 31° Ferro = 13.3333° Greenwich.
    let lon0: f64 = (31.0f64 - 17.6666666667f64).to_radians();
    let (x0, y0) = (400_000.0, 400_000.0);
    let m = |phi: f64| phi.cos() / (1.0 - e2 * phi.sin().powi(2)).sqrt();
    let t = |phi: f64| {
        (std::f64::consts::FRAC_PI_4 - phi / 2.0).tan()
            / ((1.0 - e * phi.sin()) / (1.0 + e * phi.sin())).powf(e / 2.0)
    };
    let n = (m(lat1) / m(lat2)).ln() / (t(lat1) / t(lat2)).ln();
    let big_f = m(lat1) / (n * t(lat1).powf(n));
    let rho0 = a * big_f * t(lat0).powf(n);
    let rho = ((x - x0).powi(2) + (rho0 - (y - y0)).powi(2)).sqrt();
    let theta = (x - x0).atan2(rho0 - (y - y0));
    let tt = (rho / (a * big_f)).powf(1.0 / n);
    let mut phi = std::f64::consts::FRAC_PI_2 - 2.0 * tt.atan();
    for _ in 0..12 {
        phi = std::f64::consts::FRAC_PI_2
            - 2.0 * (tt * ((1.0 - e * phi.sin()) / (1.0 + e * phi.sin())).powf(e / 2.0)).atan();
    }
    (phi.to_degrees(), (lon0 + theta / n).to_degrees())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lcc31287_roundtrip_wien() {
        let (lat, lon) = lcc31287_inverse(625350.0, 482209.0);
        assert!((lat - 48.200).abs() < 0.01, "lat={lat}");
        assert!((lon - 16.367).abs() < 0.01, "lon={lon}");
    }
}
