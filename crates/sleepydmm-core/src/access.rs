//! Access lists (`req_access`, `req_one_access`): their ids, as the variables panel and the tile
//! inspector show them, and the edits they make. The ids mean the access datums of
//! [`AccessIds`](sleepydmm_env::AccessIds).

use sleepydmm_map::Constant;

/// The ids of an access list value: `null` has none, a lone number is one, and a list of whole
/// numbers is those, in its order. `None` for anything else (a list of other things, text), which
/// is then only edited as text.
pub fn access_ids(value: &Constant) -> Option<Vec<i32>> {
    let id = |value: &Constant| match value {
        Constant::Float(n) if n.fract() == 0.0 => Some(*n as i32),
        _ => None,
    };
    match value {
        Constant::Null(_) => Some(Vec::new()),
        Constant::List(entries) => entries
            .iter()
            .map(|(key, assoc)| match assoc {
                None => id(key),
                Some(_) => None,
            })
            .collect(),
        other => id(other).map(|id| vec![id]),
    }
}

/// The value of an access list with these ids: `list(...)` of them, or `null` without any.
pub fn access_value(ids: &[i32]) -> Constant {
    if ids.is_empty() {
        return Constant::Null(None);
    }
    let entries: Vec<(Constant, Option<Constant>)> = ids
        .iter()
        .map(|&id| (Constant::Float(id as f32), None))
        .collect();
    Constant::List(entries.into())
}

/// `ids` with `id` added at the end, unless it is there already.
pub fn with_id(ids: &[i32], id: i32) -> Vec<i32> {
    let mut ids = ids.to_vec();
    if !ids.contains(&id) {
        ids.push(id);
    }
    ids
}

/// `ids` without `id`.
pub fn without_id(ids: &[i32], id: i32) -> Vec<i32> {
    ids.iter().copied().filter(|&other| other != id).collect()
}

#[cfg(test)]
mod tests {
    use sleepydmm_map::{format_value, parse_value};

    use super::*;

    fn ids(text: &str) -> Option<Vec<i32>> {
        access_ids(&parse_value(text).unwrap())
    }

    #[test]
    fn values_as_ids() {
        assert_eq!(ids("null"), Some(vec![]));
        assert_eq!(ids("list()"), Some(vec![]));
        assert_eq!(ids("list(24,11,67)"), Some(vec![24, 11, 67]));
        assert_eq!(ids("67"), Some(vec![67]));
        assert_eq!(ids("\"67\""), None);
        assert_eq!(ids("list(1,\"a\")"), None);
        assert_eq!(ids("list(1 = 2)"), None);
        assert_eq!(ids("1.5"), None);
    }

    #[test]
    fn ids_as_values_as_maps_write_them() {
        assert_eq!(format_value(&access_value(&[24, 11, 67])), "list(24,11,67)");
        assert_eq!(format_value(&access_value(&[])), "null");
        let value = parse_value("list(24,11,67,73)").unwrap();
        assert_eq!(access_value(&access_ids(&value).unwrap()), value);
    }

    #[test]
    fn adding_and_removing() {
        assert_eq!(with_id(&[1, 2], 3), [1, 2, 3]);
        assert_eq!(with_id(&[1, 2], 2), [1, 2]);
        assert_eq!(without_id(&[1, 2, 1], 1), [2]);
        assert_eq!(without_id(&[1, 2], 5), [1, 2]);
    }
}
