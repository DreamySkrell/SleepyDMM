use std::fmt;
use std::sync::OnceLock;

use dmm_tools::dmm;

/// BYOND supports at most this many dictionary keys (indices `0..MAX_KEYS`).
/// <https://www.byond.com/forum/?post=2340796#comment23770802>
pub const MAX_KEYS: usize = 65534;

/// Longest key length in characters.
pub const MAX_KEY_LENGTH: u8 = 3;

const BASE_52: &[u8; 52] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// A dictionary key, stored as its numeric index (`"a"`, `"aa"` and `"aaa"` are all 0).
///
/// Its text depends on the map's key length, see [`TileKey::display`].
/// SpacemanDMM's `dmm::Key` is opaque, so we use this instead.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TileKey(pub u16);

impl TileKey {
    /// Formats the key with the given length, e.g. key 7 with length 3 is `"aah"`.
    ///
    /// Panics if the key does not fit in `key_length` characters.
    pub fn display(self, key_length: u8) -> impl fmt::Display {
        assert!(
            (1..=MAX_KEY_LENGTH).contains(&key_length),
            "invalid key length {key_length}"
        );
        assert!(
            key_length_for(self) <= key_length,
            "key {} does not fit in {key_length} characters",
            self.0
        );
        DisplayKey(self, key_length)
    }

    /// Parses a key's text, e.g. `"aah"` is key 7.
    pub fn parse(text: &str) -> Option<TileKey> {
        if text.is_empty() || text.len() > MAX_KEY_LENGTH as usize {
            return None;
        }
        let mut value: u32 = 0;
        for ch in text.bytes() {
            let digit = BASE_52.iter().position(|&c| c == ch)? as u32;
            value = value * 52 + digit;
        }
        u16::try_from(value).ok().map(TileKey)
    }

    /// Converts SpacemanDMM's opaque key into its index.
    pub(crate) fn from_dmm(key: dmm::Key) -> TileKey {
        let table = dmm_key_table();
        let index = table
            .binary_search(&key)
            .expect("every u16 value is in the key table");
        TileKey(index as u16)
    }
}

struct DisplayKey(TileKey, u8);

impl fmt::Display for DisplayKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let DisplayKey(TileKey(value), length) = *self;
        let mut divisor = 52usize.pow(length as u32 - 1);
        for _ in 0..length {
            let digit = (value as usize / divisor) % 52;
            write!(f, "{}", BASE_52[digit] as char)?;
            divisor /= 52;
        }
        Ok(())
    }
}

/// Shortest key length that can represent `max_key`.
pub fn key_length_for(max_key: TileKey) -> u8 {
    match max_key.0 {
        0..52 => 1,
        52..2704 => 2,
        _ => 3,
    }
}

/// Every `dmm::Key` in order, so that `table[i]` is the key with index `i`.
///
/// `dmm::Key` has no public way to read or build its index, but it is `Ord` by index,
/// starts at `Key::default()` (index 0), and has `next()`.
fn dmm_key_table() -> &'static [dmm::Key] {
    static TABLE: OnceLock<Vec<dmm::Key>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = Vec::with_capacity(u16::MAX as usize + 1);
        let mut key = dmm::Key::default();
        table.push(key);
        for _ in 0..u16::MAX {
            key = key.next();
            table.push(key);
        }
        table
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_pads_to_key_length() {
        assert_eq!(TileKey(7).display(3).to_string(), "aah");
        assert_eq!(TileKey(7).display(1).to_string(), "h");
        assert_eq!(TileKey(52).display(2).to_string(), "ba");
        assert_eq!(TileKey(51).display(1).to_string(), "Z");
    }

    #[test]
    #[should_panic]
    fn display_panics_when_key_does_not_fit() {
        let _ = TileKey(52).display(1);
    }

    #[test]
    fn parse_and_display_round_trip() {
        for value in [0u16, 1, 51, 52, 2703, 2704, 40000, 65533] {
            let key = TileKey(value);
            let length = key_length_for(key).max(2);
            let text = key.display(length).to_string();
            assert_eq!(TileKey::parse(&text), Some(key), "{text}");
        }
    }

    #[test]
    fn parse_rejects_garbage() {
        assert_eq!(TileKey::parse(""), None);
        assert_eq!(TileKey::parse("aaaa"), None);
        assert_eq!(TileKey::parse("a1"), None);
    }

    #[test]
    fn key_length_for_boundaries() {
        assert_eq!(key_length_for(TileKey(0)), 1);
        assert_eq!(key_length_for(TileKey(51)), 1);
        assert_eq!(key_length_for(TileKey(52)), 2);
        assert_eq!(key_length_for(TileKey(2703)), 2);
        assert_eq!(key_length_for(TileKey(2704)), 3);
    }

    #[test]
    fn from_dmm_matches_index() {
        let key = dmm::Key::default().next().next();
        assert_eq!(TileKey::from_dmm(key), TileKey(2));
        assert_eq!(TileKey::from_dmm(dmm::Key::invalid()), TileKey(u16::MAX));
    }
}
