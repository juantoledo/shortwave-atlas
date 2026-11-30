//! Maidenhead grid locators (`FF46pn`) and the free-text location the QTH form accepts: a
//! locator, or decimal degrees (`-33.45, -70.67`, `33.45S 70.67W`).

use std::fmt;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::geo::LatLon;

/// Characters per pair, from the field down: `A..R`, `0..9`, `a..x`, `0..9`.
const BASES: [u32; 4] = [18, 10, 24, 10];
/// Size of one cell at each level, degrees of longitude (latitude is half).
const LON_SIZE: [f64; 4] = [20.0, 2.0, 2.0 / 24.0, 2.0 / 240.0];

/// The locator `pairs` pairs long (1..=4: `FF`, `FF46`, `FF46pn`, `FF46pn12`) of the cell that
/// holds `p`. Longitude wraps; latitude is clamped, so the poles and the antimeridian still have
/// a cell.
pub fn grid_of(p: LatLon, pairs: usize) -> String {
    let mut x = (p.lon + 180.0).rem_euclid(360.0);
    let mut y = (p.lat + 90.0).clamp(0.0, 180.0);
    let mut out = String::with_capacity(8);
    for (i, (&base, &w)) in BASES.iter().zip(&LON_SIZE).take(pairs.clamp(1, 4)).enumerate() {
        let h = w / 2.0;
        let xi = ((x / w).floor() as u32).min(base - 1);
        let yi = ((y / h).floor() as u32).min(base - 1);
        x -= f64::from(xi) * w;
        y -= f64::from(yi) * h;
        let zero = match i {
            0 => b'A',
            2 => b'a',
            _ => b'0',
        };
        out.push(char::from(zero + xi as u8));
        out.push(char::from(zero + yi as u8));
    }
    out
}

/// Why a text is not a locator or a position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GridError {
    /// Not 2, 4, 6 or 8 characters of a locator, nor two numbers.
    Unreadable,
    /// Two numbers, but past ±90° latitude or ±180° longitude.
    OutOfRange,
}

impl fmt::Display for GridError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            GridError::Unreadable => "not a grid locator (FF46pn) or coordinates (-33.45, -70.67)",
            GridError::OutOfRange => "coordinates out of range (latitude ±90, longitude ±180)",
        })
    }
}

impl std::error::Error for GridError {}

/// The centre of a locator's cell. Case does not matter.
pub fn grid_center(grid: &str) -> Result<LatLon, GridError> {
    let b = grid.trim().as_bytes();
    if b.is_empty() || !b.len().is_multiple_of(2) || b.len() > 8 {
        return Err(GridError::Unreadable);
    }
    let (mut lon, mut lat) = (0.0, 0.0);
    let mut w = LON_SIZE[0];
    for (i, pair) in b.chunks(2).enumerate() {
        let digit = |c: u8| -> Option<u32> {
            let v = match i {
                0 | 2 => u32::from(c.to_ascii_uppercase().checked_sub(b'A')?),
                _ => u32::from(c.checked_sub(b'0')?),
            };
            (v < BASES[i]).then_some(v)
        };
        let (Some(xi), Some(yi)) = (digit(pair[0]), digit(pair[1])) else {
            return Err(GridError::Unreadable);
        };
        w = LON_SIZE[i];
        lon += f64::from(xi) * w;
        lat += f64::from(yi) * w / 2.0;
    }
    Ok(LatLon { lat: lat + w / 4.0 - 90.0, lon: lon + w / 2.0 - 180.0 })
}

/// A position the QTH form understood, with its 6-character locator.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Location {
    pub lat: f64,
    pub lon: f64,
    pub grid: String,
}

impl Location {
    pub fn at(p: LatLon) -> Self {
        Self { lat: p.lat, lon: p.lon, grid: grid_of(p, 3) }
    }
}

/// A locator (its cell's centre) or a pair of decimal degrees: `-33.45, -70.67`,
/// `-33.45 -70.67`, `33.45S 70.67W`, `33.45° S, 70.67° W`.
pub fn parse_location(text: &str) -> Result<Location, GridError> {
    let t = text.trim();
    if t.len() <= 8 && t.bytes().all(|c| c.is_ascii_alphanumeric()) && t.bytes().any(|c| c.is_ascii_alphabetic()) {
        return grid_center(t).map(Location::at);
    }
    let (lat, lon) = parse_degrees(t).ok_or(GridError::Unreadable)?;
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return Err(GridError::OutOfRange);
    }
    Ok(Location::at(LatLon { lat, lon }))
}

/// Two signed numbers, each optionally followed by its hemisphere (N/S, then E/W).
fn parse_degrees(t: &str) -> Option<(f64, f64)> {
    let clean: String = t.replace(['°', ','], " ").replace('\u{2212}', "-");
    let mut nums: Vec<f64> = Vec::new();
    let mut hemis: Vec<Option<char>> = Vec::new();
    for tok in clean.split_whitespace() {
        let up = tok.to_ascii_uppercase();
        let (num, hemi) = match up.chars().last()? {
            c @ ('N' | 'S' | 'E' | 'W') => (&up[..up.len() - 1], Some(c)),
            _ => (up.as_str(), None),
        };
        if num.is_empty() {
            // a lone hemisphere after its number: `33.45 S`
            let last = hemis.last_mut()?;
            if last.is_some() {
                return None;
            }
            *last = hemi;
            continue;
        }
        nums.push(num.parse().ok()?);
        hemis.push(hemi);
    }
    let [lat, lon] = nums[..] else { return None };
    let signed = |v: f64, h: Option<char>, pos: char, neg: char| -> Option<f64> {
        match h {
            None => Some(v),
            Some(c) if v < 0.0 => (c != pos && c != neg).then_some(v),
            Some(c) if c == pos => Some(v),
            Some(c) if c == neg => Some(-v),
            Some(_) => None,
        }
    };
    Some((signed(lat, hemis[0], 'N', 'S')?, signed(lon, hemis[1], 'E', 'W')?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: LatLon, lat: f64, lon: f64) -> bool {
        (a.lat - lat).abs() < 1e-9 && (a.lon - lon).abs() < 1e-9
    }

    #[test]
    fn known_locators() {
        // Munich, the example of the locator's own description
        assert_eq!(grid_of(LatLon { lat: 48.14666, lon: 11.60833 }, 3), "JN58td");
        // Santiago, Chile
        assert_eq!(grid_of(LatLon { lat: -33.45, lon: -70.67 }, 3), "FF46pn");
        // Washington, DC (W1AW's neighbour)
        assert_eq!(grid_of(LatLon { lat: 38.9, lon: -77.03 }, 2), "FM18");
        assert_eq!(grid_of(LatLon { lat: 48.14666, lon: 11.60833 }, 1), "JN");
        assert_eq!(grid_of(LatLon { lat: 48.14666, lon: 11.60833 }, 4).len(), 8);
    }

    #[test]
    fn edges_have_a_cell() {
        assert_eq!(grid_of(LatLon { lat: 90.0, lon: 180.0 }, 3), "AR09ax");
        assert_eq!(grid_of(LatLon { lat: -90.0, lon: -180.0 }, 3), "AA00aa");
        assert_eq!(grid_of(LatLon { lat: 89.999, lon: 179.999 }, 3), "RR99xx");
        assert_eq!(grid_of(LatLon { lat: 0.0, lon: 540.0 }, 2), grid_of(LatLon { lat: 0.0, lon: 180.0 }, 2));
    }

    #[test]
    fn centres() {
        assert!(near(grid_center("JJ").unwrap(), 5.0, 10.0));
        assert!(near(grid_center("JJ00").unwrap(), 0.5, 1.0));
        assert!(near(grid_center("jj00aa").unwrap(), 1.0 / 48.0, 1.0 / 24.0));
        let c = grid_center("FF46pn").unwrap();
        assert_eq!(grid_of(c, 3), "FF46pn");
        assert!((c.lat - -33.45).abs() < 0.05 && (c.lon - -70.67).abs() < 0.05);
    }

    #[test]
    fn round_trip() {
        for (lat, lon) in [(-33.45, -70.67), (51.48, -0.0015), (35.68, 139.69), (-54.8, -68.3), (64.1, -21.9)] {
            let p = LatLon { lat, lon };
            for pairs in 1..=4 {
                let g = grid_of(p, pairs);
                assert_eq!(grid_of(grid_center(&g).unwrap(), pairs), g, "{g}");
            }
        }
    }

    #[test]
    fn bad_locators() {
        for g in ["", "F", "ZZ99", "FF4", "FFAA", "FF46zz", "FF46pnab", "FF46pn12x", "FF46pn1234"] {
            assert_eq!(grid_center(g), Err(GridError::Unreadable), "{g}");
        }
    }

    #[test]
    fn free_text() {
        let santiago = |l: Location| (l.lat, l.lon, l.grid);
        let want = (-33.45, -70.67, "FF46pn".to_string());
        for t in [
            "-33.45, -70.67",
            "-33.45 -70.67",
            "33.45S 70.67W",
            "33.45° S, 70.67° W",
            "33.45s,70.67w",
            "\u{2212}33.45, \u{2212}70.67",
        ] {
            assert_eq!(santiago(parse_location(t).unwrap()), want, "{t}");
        }
        assert_eq!(parse_location(" ff46pn ").unwrap().grid, "FF46pn");
        assert_eq!(parse_location("FF46").unwrap().grid, "FF46mm");
        assert_eq!(parse_location("91, 0"), Err(GridError::OutOfRange));
        assert_eq!(parse_location("0, 181"), Err(GridError::OutOfRange));
        for t in ["", "Santiago", "1 2 3", "33.45E 70W", "-33.45S 70W", "33 S S 70 W", "N 70"] {
            assert_eq!(parse_location(t), Err(GridError::Unreadable), "{t}");
        }
    }
}
