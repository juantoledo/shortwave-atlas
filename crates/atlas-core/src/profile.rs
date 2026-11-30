//! The listener's profile beside the QTH: callsign (or SWL id), receiver and antenna, and
//! whether remote browsers see only the grid square. Saved in `profile.json`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::api::{Call, Qth};
use crate::country::{iso_of_itu, COUNTRIES};
use crate::maidenhead::{grid_center, grid_of};
use crate::net::country_spot;
use crate::source::Gazetteer;

pub const CALLSIGN_MAX: usize = 20;
pub const RECEIVER_MAX: usize = 120;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(default)]
#[ts(export)]
pub struct Profile {
    /// `CA3ABC`, or an SWL id such as `EA-1234`.
    pub callsign: Option<String>,
    /// Receiver and antenna, free text (`FTDX10, 20 m end-fed wire`).
    pub receiver: Option<String>,
    /// Remote browsers see only the 4-character grid square, not the exact QTH.
    pub private: bool,
}

impl Profile {
    /// Trimmed, the callsign upper-cased, empty fields `None`; or why it can't be saved.
    pub fn normalized(self) -> Result<Self, String> {
        let callsign = match self.callsign.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            None => None,
            Some(c) => {
                let c = c.to_ascii_uppercase();
                if c.chars().count() > CALLSIGN_MAX
                    || !c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '/' || ch == '-')
                {
                    return Err(format!(
                        "callsign: up to {CALLSIGN_MAX} letters, digits, '/' or '-'"
                    ));
                }
                Some(c)
            }
        };
        let receiver = match self.receiver.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            None => None,
            Some(r) if r.chars().count() > RECEIVER_MAX => {
                return Err(format!("receiver and antenna: up to {RECEIVER_MAX} characters"))
            }
            Some(r) => Some(r.to_string()),
        };
        Ok(Self { callsign, receiver, private: self.private })
    }
}

/// What a remote browser sees of `qth` while the profile is private: the centre of its 4-character
/// grid square (about 110 × 220 km), named by the square.
pub fn public_qth(qth: &Qth) -> Qth {
    let square = grid_of(qth.pos(), 2);
    let c = grid_center(&square).expect("a grid_of square parses");
    Qth { name: square, lat: c.lat, lon: c.lon }
}

/// Calls a remote browser may not make while the profile is private: it would save the rounded
/// QTH it was shown, or turn the privacy off.
pub fn refused_while_private(call: &Call) -> bool {
    matches!(call, Call::SetQth(_) | Call::SetProfile(_))
}

/// A reply as a remote browser sees it while the profile is private: every `qth` object becomes
/// `public` (see `public_qth`), `qth_grid` its square, and `Info` says so (`qth_hidden`).
/// Distances already worked out from the exact QTH stay as they are.
pub fn redact(v: &mut Value, public: &Qth) {
    match v {
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                match k.as_str() {
                    "qth" if x.is_object() => *x = serde_json::to_value(public).expect("Qth serialises"),
                    "qth_grid" if x.is_string() => *x = Value::String(public.name.clone()),
                    "qth_hidden" => *x = Value::Bool(true),
                    _ => redact(x, public),
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| redact(x, public)),
        _ => {}
    }
}

/// A country in the QTH form, with a rough spot to start from (a known site there; the listener
/// refines it with a grid, coordinates or a pick on the map).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct QthCountry {
    /// EiBi code.
    pub itu: String,
    pub flag: Option<String>,
    pub en: String,
    pub es: String,
    pub lat: f64,
    pub lon: f64,
}

/// Result of `Call::QthCountries`: every country with an ISO code and a known spot.
pub fn qth_countries(gaz: &Gazetteer) -> Vec<QthCountry> {
    COUNTRIES
        .iter()
        .filter(|c| iso_of_itu(c.itu).is_some())
        .filter_map(|c| {
            let p = country_spot(c.itu, gaz)?;
            Some(QthCountry {
                itu: c.itu.into(),
                flag: c.flag.map(Into::into),
                en: c.en.into(),
                es: c.es.into(),
                lat: p.lat,
                lon: p.lon,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(callsign: Option<&str>, receiver: Option<&str>) -> Profile {
        Profile { callsign: callsign.map(Into::into), receiver: receiver.map(Into::into), private: true }
    }

    #[test]
    fn normalizes() {
        let n = p(Some("  ca3abc "), Some("  FTDX10, 20 m EFHW  ")).normalized().unwrap();
        assert_eq!(n, Profile { callsign: Some("CA3ABC".into()), receiver: Some("FTDX10, 20 m EFHW".into()), private: true });
        assert_eq!(p(Some("   "), Some("")).normalized().unwrap(), Profile { private: true, ..Profile::default() });
        assert_eq!(p(Some("ea-1234"), None).normalized().unwrap().callsign.as_deref(), Some("EA-1234"));
        assert_eq!(p(Some("CE3/W1AW/P"), None).normalized().unwrap().callsign.as_deref(), Some("CE3/W1AW/P"));
    }

    #[test]
    fn rejects() {
        assert!(p(Some("CA3 ABC"), None).normalized().is_err());
        assert!(p(Some("CA3ÁBC"), None).normalized().is_err());
        assert!(p(Some(&"A".repeat(CALLSIGN_MAX + 1)), None).normalized().is_err());
        assert!(p(Some(&"A".repeat(CALLSIGN_MAX)), None).normalized().is_ok());
        assert!(p(None, Some(&"x".repeat(RECEIVER_MAX + 1))).normalized().is_err());
        assert!(p(None, Some(&"ñ".repeat(RECEIVER_MAX))).normalized().is_ok());
    }

    #[test]
    fn old_files_and_partial_json_load() {
        let p: Profile = serde_json::from_str("{}").unwrap();
        assert_eq!(p, Profile::default());
        let p: Profile = serde_json::from_str(r#"{"callsign":"CA3ABC"}"#).unwrap();
        assert!(!p.private);
    }

    #[test]
    fn redacts_every_qth() {
        let exact = Qth::default();
        let public = public_qth(&exact);
        let mut v = serde_json::json!({
            "qth": exact, "qth_grid": "FF46pn", "qth_hidden": false, "version": "1",
            "scans": [{ "id": "a", "qth": exact, "hits": [{ "km": 100.0 }] }],
        });
        redact(&mut v, &public);
        assert_eq!(v["qth"], serde_json::to_value(&public).unwrap());
        assert_eq!((v["qth_grid"].as_str(), v["qth_hidden"].as_bool()), (Some("FF46"), Some(true)));
        assert_eq!(v["scans"][0]["qth"]["name"], "FF46");
        assert_eq!((v["version"].as_str(), v["scans"][0]["hits"][0]["km"].as_f64()), (Some("1"), Some(100.0)));
        assert!(!v.to_string().contains("-33.45"), "{v}");
    }

    #[test]
    fn private_refuses_location_writes() {
        assert!(refused_while_private(&Call::SetQth(Qth::default())));
        assert!(refused_while_private(&Call::SetProfile(Profile::default())));
        assert!(!refused_while_private(&Call::SetLang { lang: None }));
        assert!(!refused_while_private(&Call::Info));
    }

    #[test]
    fn public_qth_is_the_square_centre() {
        let q = public_qth(&Qth::default());
        assert_eq!((q.name.as_str(), q.lat, q.lon), ("FF46", -33.5, -71.0));
        assert_eq!(public_qth(&q), q);
    }
}
