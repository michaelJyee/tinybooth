//! Choosing which devices to record.
//!
//! People pick sources with short strings:
//!
//! | Input            | Meaning                                         |
//! |------------------|-------------------------------------------------|
//! | `cam:0` / `cam0` | the first camera                                |
//! | `mic:2`          | the third microphone                            |
//! | `cam:all` / `cam`| every camera                                    |
//! | `mic:shure`      | the microphone whose name contains "shure"      |
//! | `screen`         | every screen                                    |
//!
//! [`Selector`] is the parsed form, and [`resolve`] turns a list of selectors
//! into concrete [`DeviceInfo`]s.

use std::fmt;
use std::str::FromStr;

use crate::device::{DeviceInfo, DeviceKind};
use crate::error::{Error, Result};

/// One parsed source choice. See the [module docs](self).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selector {
    /// Every device of a kind.
    All(DeviceKind),
    /// The n-th device of a kind (0-based).
    Index(DeviceKind, usize),
    /// The single device of a kind whose name contains the text (any case).
    Name(DeviceKind, String),
}

impl FromStr for Selector {
    type Err = Error;

    fn from_str(input: &str) -> Result<Self> {
        let bad = |reason: &str| Error::BadSelector {
            input: input.to_string(),
            reason: reason.to_string(),
        };
        let s = input.trim();
        if s.is_empty() {
            return Err(bad("it is empty"));
        }

        // Split "cam:0" into ("cam", Some("0")). Also accept "cam0".
        let (kind_text, rest) = match s.split_once(':') {
            Some((k, r)) => (k, Some(r.trim())),
            None => {
                let digits_at = s.find(|c: char| c.is_ascii_digit()).unwrap_or(s.len());
                let (k, n) = s.split_at(digits_at);
                (k, (!n.is_empty()).then_some(n))
            }
        };

        let kind =
            DeviceKind::parse(kind_text).ok_or_else(|| bad("unknown device type; use cam, mic or screen"))?;

        Ok(match rest {
            None => Selector::All(kind),
            Some("") => return Err(bad("nothing after `:`")),
            Some(r) if r.eq_ignore_ascii_case("all") || r == "*" => Selector::All(kind),
            Some(r) if r.chars().all(|c| c.is_ascii_digit()) => {
                Selector::Index(kind, r.parse().map_err(|_| bad("number is too large"))?)
            }
            Some(r) => Selector::Name(kind, r.to_string()),
        })
    }
}

impl fmt::Display for Selector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Selector::All(k) => write!(f, "{}:all", k.short()),
            Selector::Index(k, i) => write!(f, "{}:{i}", k.short()),
            Selector::Name(k, n) => write!(f, "{}:{n}", k.short()),
        }
    }
}

/// Resolve selectors against the connected devices.
///
/// The result keeps the order the selectors were given in and contains each
/// device at most once, even if several selectors match it.
pub fn resolve(selectors: &[Selector], devices: &[DeviceInfo]) -> Result<Vec<DeviceInfo>> {
    if selectors.is_empty() {
        return Err(Error::NothingSelected);
    }
    let mut chosen: Vec<DeviceInfo> = Vec::new();
    let mut add = |d: &DeviceInfo| {
        if !chosen.iter().any(|c| c.id == d.id && c.kind == d.kind) {
            chosen.push(d.clone());
        }
    };
    for selector in selectors {
        match selector {
            Selector::All(kind) => {
                let mut any = false;
                for d in devices.iter().filter(|d| d.kind == *kind) {
                    add(d);
                    any = true;
                }
                if !any {
                    return Err(Error::NoMatch {
                        kind: *kind,
                        query: "all".into(),
                    });
                }
            }
            Selector::Index(kind, index) => {
                let d = devices
                    .iter()
                    .find(|d| d.kind == *kind && d.index == *index)
                    .ok_or_else(|| Error::NoMatch {
                        kind: *kind,
                        query: index.to_string(),
                    })?;
                add(d);
            }
            Selector::Name(kind, query) => {
                let needle = query.to_lowercase();
                let matches: Vec<&DeviceInfo> = devices
                    .iter()
                    .filter(|d| d.kind == *kind && d.name.to_lowercase().contains(&needle))
                    .collect();
                match matches.as_slice() {
                    [] => {
                        return Err(Error::NoMatch {
                            kind: *kind,
                            query: query.clone(),
                        });
                    }
                    [one] => add(one),
                    many => {
                        // An exact (case-insensitive) name wins over partial matches.
                        if let Some(exact) = many.iter().find(|d| d.name.to_lowercase() == needle) {
                            add(exact);
                        } else {
                            return Err(Error::Ambiguous {
                                kind: *kind,
                                query: query.clone(),
                                candidates: many
                                    .iter()
                                    .map(|d| format!("{} {}", d.label(), d.name))
                                    .collect::<Vec<_>>()
                                    .join(", "),
                            });
                        }
                    }
                }
            }
        }
    }
    Ok(chosen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Backend;
    use crate::device::assign_indices;
    use crate::fake::FakeBackend;

    fn devices() -> Vec<DeviceInfo> {
        assign_indices(FakeBackend::demo().devices().unwrap())
    }

    fn sel(s: &str) -> Selector {
        s.parse().unwrap()
    }

    #[test]
    fn parses_all_forms() {
        assert_eq!(sel("cam:0"), Selector::Index(DeviceKind::Camera, 0));
        assert_eq!(sel("cam0"), Selector::Index(DeviceKind::Camera, 0));
        assert_eq!(sel("mic12"), Selector::Index(DeviceKind::Microphone, 12));
        assert_eq!(sel("Mic: 2 "), Selector::Index(DeviceKind::Microphone, 2));
        assert_eq!(sel("cam"), Selector::All(DeviceKind::Camera));
        assert_eq!(sel("cameras:all"), Selector::All(DeviceKind::Camera));
        assert_eq!(sel("screen:*"), Selector::All(DeviceKind::Screen));
        assert_eq!(
            sel("mic:Shure MV7"),
            Selector::Name(DeviceKind::Microphone, "Shure MV7".into())
        );
    }

    #[test]
    fn rejects_garbage_with_helpful_errors() {
        for input in ["", "   ", "speaker:0", "cam:", "42"] {
            let err = input.parse::<Selector>().unwrap_err();
            assert!(matches!(err, Error::BadSelector { .. }), "{input}: {err}");
            assert!(err.to_string().contains("cam:0"), "error should show an example");
        }
    }

    #[test]
    fn display_round_trips() {
        for s in ["cam:0", "mic:all", "screen:1", "mic:usb"] {
            assert_eq!(sel(s).to_string(), s);
            assert_eq!(sel(&sel(s).to_string()), sel(s));
        }
    }

    #[test]
    fn resolves_indices_in_given_order() {
        let chosen = resolve(&[sel("mic:1"), sel("cam:2"), sel("cam:0")], &devices()).unwrap();
        let labels: Vec<_> = chosen.iter().map(|d| d.label()).collect();
        assert_eq!(labels, ["mic1", "cam2", "cam0"]);
    }

    #[test]
    fn resolves_all_and_deduplicates() {
        let chosen = resolve(&[sel("cam:1"), sel("cam:all"), sel("cam1")], &devices()).unwrap();
        let labels: Vec<_> = chosen.iter().map(|d| d.label()).collect();
        assert_eq!(labels, ["cam1", "cam0", "cam2"]);
    }

    #[test]
    fn resolves_name_substring_case_insensitively() {
        let chosen = resolve(&[sel("mic:built-in")], &devices()).unwrap();
        assert_eq!(chosen[0].name, "Built-in Microphone");
    }

    #[test]
    fn ambiguous_name_lists_candidates() {
        let err = resolve(&[sel("cam:usb")], &devices()).unwrap_err();
        let msg = err.to_string();
        assert!(matches!(err, Error::Ambiguous { .. }));
        assert!(
            msg.contains("cam1 USB Camera A") && msg.contains("cam2 USB Camera B"),
            "{msg}"
        );
    }

    #[test]
    fn exact_name_beats_partial_matches() {
        let mut list = devices();
        list.push(DeviceInfo {
            index: 3,
            ..DeviceInfo::new("x", DeviceKind::Camera, "USB Camera")
        });
        let chosen = resolve(&[sel("cam:usb camera")], &list).unwrap();
        assert_eq!(chosen[0].id, "x");
    }

    #[test]
    fn missing_devices_are_errors() {
        let list = devices();
        assert!(matches!(
            resolve(&[sel("cam:9")], &list),
            Err(Error::NoMatch { .. })
        ));
        assert!(matches!(
            resolve(&[sel("mic:nope")], &list),
            Err(Error::NoMatch { .. })
        ));
        let no_screens: Vec<_> = list
            .into_iter()
            .filter(|d| d.kind != DeviceKind::Screen)
            .collect();
        assert!(matches!(
            resolve(&[sel("screen")], &no_screens),
            Err(Error::NoMatch { .. })
        ));
    }

    #[test]
    fn empty_selection_is_an_error() {
        assert!(matches!(resolve(&[], &devices()), Err(Error::NothingSelected)));
    }
}
