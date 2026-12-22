//! Writing var values.
//!
//! SpacemanDMM's `Constant` `Display` has two problems for saving maps:
//! - Strings containing `"` are written as `{"..."}`, which SpacemanDMM's own map reader cannot
//!   read back (it takes the `"}` as the end of the var block and corrupts the prefab).
//! - Floats are rounded to 6 significant digits (`1234567` becomes `1.23457e+006`).
//!
//! [`format_value`] fixes both. On top of that, [`ValueSpellings`] remembers how each value was
//! written in the source file, so unchanged values are saved exactly as they were.

use std::collections::HashMap;
use std::fmt::Write;

use dreammaker::Location;
use dreammaker::constants::Constant;

use crate::Prefab;

/// A var value that could not be parsed.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("invalid value `{text}`: {message}")]
pub struct ParseValueError {
    pub text: String,
    pub message: String,
}

/// Parses a var value written as in a map file (`"text"`, `5`, `null`, `list(1, 2)`, `/obj/x`,
/// ...), with the same evaluation SpacemanDMM's map reader uses.
pub fn parse_value(text: &str) -> Result<Constant, ParseValueError> {
    let error = |message: &str| ParseValueError {
        text: text.to_owned(),
        message: message.to_owned(),
    };
    // `evaluate_str` ignores some trailing input (`5 6` reads as 5), so parse the value as the
    // first entry of `list(<text>, 0)`: anything left over then fails to parse or adds entries.
    let wrapped = format!("list({}, 0)", text.trim());
    let list = dreammaker::constants::evaluate_str(Location::default(), wrapped.as_bytes())
        .map_err(|e| error(e.description()))?;
    match list {
        Constant::List(entries) => match &entries[..] {
            [(value, None), (Constant::Float(0.0), None)] => Ok(value.clone()),
            _ => Err(error("expected exactly one value")),
        },
        _ => Err(error("expected exactly one value")),
    }
}

/// Parses the atoms of a tile on one line, as [`format_prefab`](crate::format_prefab) writes them:
/// `/obj/a{name = "x"; dir = 4},/turf/b`.
pub fn parse_prefabs(text: &str) -> Result<Vec<Prefab>, ParseValueError> {
    let error = |message: &str| ParseValueError {
        text: text.to_owned(),
        message: message.to_owned(),
    };
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    // In DM too these are paths with vars, so a list of them is a value.
    let Constant::List(entries) = parse_value(&format!("list({text})"))? else {
        return Err(error("expected types"));
    };
    entries
        .iter()
        .map(|entry| match entry {
            (Constant::Prefab(pop), None) => Ok(Prefab {
                path: pop.path.iter().flat_map(|part| ["/", part]).collect(),
                vars: (pop.vars.iter())
                    .map(|(name, value)| (name.to_string(), value.clone()))
                    .collect(),
            }),
            _ => Err(error("expected only types")),
        })
        .collect()
}

/// Formats a var value so that SpacemanDMM reads it back as the same value.
pub fn format_value(value: &Constant) -> String {
    let mut out = String::new();
    write_value(&mut out, value);
    out
}

fn write_value(out: &mut String, value: &Constant) {
    match value {
        // Strings are stored with escapes unparsed, so any `"` inside is already `\"`.
        Constant::String(s) if is_plain_string(s) => {
            let _ = write!(out, "\"{}\"", &**s);
        }
        Constant::Float(n) if is_exact_integer(*n) => {
            let _ = write!(out, "{}", *n as i64);
        }
        Constant::List(args) => {
            out.push_str("list(");
            // Same separators as SpacemanDMM: "," and ", " after an associated value.
            let mut previous_assoc = false;
            for (i, (key, val)) in args.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                    if previous_assoc {
                        out.push(' ');
                    }
                }
                write_value(out, key);
                previous_assoc = false;
                if let Some(val) = val {
                    out.push_str(" = ");
                    write_value(out, val);
                    previous_assoc = true;
                }
            }
            out.push(')');
        }
        Constant::Call(func, args) => {
            let _ = write!(out, "{func}(");
            write_args(out, args);
            out.push(')');
        }
        Constant::New {
            type_,
            args: Some(args),
        } => {
            out.push_str("new");
            if let Some(type_) = type_ {
                let _ = write!(out, " {type_}");
            }
            out.push('(');
            write_args(out, args);
            out.push(')');
        }
        other => {
            let _ = write!(out, "{other}");
        }
    }
}

fn write_args(out: &mut String, args: &[(Constant, Option<Constant>)]) {
    for (i, (key, val)) in args.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write_value(out, key);
        if let Some(val) = val {
            out.push_str(" = ");
            write_value(out, val);
        }
    }
}

/// True if `s` (escapes unparsed) can be written between plain double quotes.
fn is_plain_string(s: &str) -> bool {
    if s.contains('\n') {
        return false;
    }
    // Every `"` must be escaped by an odd number of backslashes.
    let bytes = s.as_bytes();
    bytes.iter().enumerate().all(|(i, &b)| {
        b != b'"' || bytes[..i].iter().rev().take_while(|&&c| c == b'\\').count() % 2 == 1
    })
}

/// True if `n` is a whole number that f32 represents exactly.
fn is_exact_integer(n: f32) -> bool {
    n.is_finite() && n.fract() == 0.0 && n.abs() <= 16_777_216.0
}

/// How each var value was spelled in the source file, so saving can write it the same way.
///
/// Keyed by var name and value: if a saved value equals a value from the file, the file's text is
/// used. Built from TGM var lines (`\tname = value` with an optional `;`); other formats get no
/// spellings and are written with [`format_value`].
#[derive(Clone, Debug, Default)]
pub struct ValueSpellings {
    by_value: HashMap<(String, String), Vec<(Constant, String)>>,
}

impl ValueSpellings {
    pub fn scan_tgm(text: &str) -> ValueSpellings {
        let mut seen = std::collections::HashSet::new();
        let mut spellings = ValueSpellings::default();
        for line in text.lines() {
            let Some(line) = line.strip_prefix('\t') else {
                continue;
            };
            if !seen.insert(line) {
                continue;
            }
            let line = line.strip_suffix(';').unwrap_or(line);
            let Some((name, raw)) = line.split_once(" = ") else {
                continue;
            };
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                continue;
            }
            // Same evaluation SpacemanDMM's map reader uses.
            let Ok(value) =
                dreammaker::constants::evaluate_str(Location::default(), raw.as_bytes())
            else {
                continue;
            };
            let entry = spellings
                .by_value
                .entry((name.to_owned(), format_value(&value)))
                .or_default();
            if !entry.iter().any(|(v, _)| *v == value) {
                entry.push((value, raw.to_owned()));
            }
        }
        spellings
    }

    /// The source file's spelling of `value` for var `name`, if it had one.
    pub fn get(&self, name: &str, value: &Constant) -> Option<&str> {
        self.by_value
            .get(&(name.to_owned(), format_value(value)))?
            .iter()
            .find(|(v, _)| v == value)
            .map(|(_, raw)| raw.as_str())
    }

    pub fn len(&self) -> usize {
        self.by_value.values().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.by_value.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(text: &str) -> Constant {
        dreammaker::constants::evaluate_str(Location::default(), text.as_bytes()).unwrap()
    }

    /// Formatting then evaluating gives back the same value.
    fn assert_round_trips(text: &str) {
        let value = eval(text);
        let formatted = format_value(&value);
        assert_eq!(eval(&formatted), value, "{text} formatted as {formatted}");
    }

    #[test]
    fn strings_with_escaped_quotes_stay_plain() {
        let value = eval(r#""reads \"DANGER\".""#);
        assert_eq!(format_value(&value), r#""reads \"DANGER\".""#);
        assert_round_trips(r#""reads \"DANGER\".""#);
        assert_round_trips(r#""\improper sign""#);
        assert_round_trips(r#""back\\slash""#);
    }

    #[test]
    fn parse_value_reads_map_values_and_rejects_garbage() {
        assert_eq!(parse_value("5").unwrap(), Constant::Float(5.0));
        assert_eq!(parse_value(" \"hi\" ").unwrap(), Constant::string("hi"));
        assert_eq!(parse_value("null").unwrap(), Constant::Null(None));
        assert_eq!(
            parse_value("list(\"a\" = 1)").unwrap(),
            parse_value("list(\"a\"=1)").unwrap()
        );
        for bad in [
            "5 6",
            "5)",
            "\"a\" \"b\"",
            "1, 2",
            "\"a\" = 1",
            "list(",
            "",
            "foo",
        ] {
            assert!(parse_value(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn parse_prefabs_reads_what_format_prefab_writes() {
        let text = r#"/obj/a{name = "say \"hi\"; {ok}, (1)"; dir = 4; l = list("a" = 1, 2); t = /obj/b},/obj/a,/turf/b"#;
        let prefabs = parse_prefabs(text).unwrap();
        assert_eq!(prefabs.len(), 3);
        assert_eq!(prefabs[0].path, "/obj/a");
        assert_eq!(prefabs[0].vars["dir"], Constant::Float(4.0));
        let written: Vec<String> = prefabs.iter().map(crate::format_prefab).collect();
        assert_eq!(parse_prefabs(&written.join(",")).unwrap(), prefabs);

        assert_eq!(parse_prefabs("").unwrap(), []);
        for bad in [
            "5",
            "/obj/a{",
            "/obj/a,/tu),(",
            "/obj/a = 1",
            "hello there",
            r#"/obj/a{name = "say "hi""}"#,
        ] {
            assert!(parse_prefabs(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn large_integers_are_exact() {
        assert_eq!(format_value(&eval("5000000")), "5000000");
        assert_eq!(format_value(&eval("1234567")), "1234567");
        assert_eq!(format_value(&eval("-9")), "-9");
        assert_round_trips("1234567");
        assert_round_trips("0.5");
    }

    #[test]
    fn lists_recurse() {
        assert_round_trips(r#"list("a" = "say \"hi\"", 2)"#);
        assert_round_trips("list(229, 217)");
        assert_round_trips(r#"list("a"="b")"#);
    }

    #[test]
    fn plain_string_detection() {
        assert!(is_plain_string(r#"a \"b\" c"#));
        assert!(!is_plain_string(r#"a "b" c"#));
        assert!(!is_plain_string(r#"a \\"b"#));
        assert!(!is_plain_string("two\nlines"));
    }

    #[test]
    fn spellings_preserve_source_text() {
        let text = "\"aaa\" = (\n/obj/a{\n\tsensors = list(\"x\"=\"Tank\");\n\tcharge = 5000000\n\t},\n/area/a)\n";
        let spellings = ValueSpellings::scan_tgm(text);
        assert_eq!(
            spellings.get("sensors", &eval(r#"list("x" = "Tank")"#)),
            Some(r#"list("x"="Tank")"#)
        );
        assert_eq!(spellings.get("charge", &eval("5e+006")), Some("5000000"));
        assert_eq!(spellings.get("charge", &eval("5")), None);
        assert_eq!(spellings.get("other", &eval("5000000")), None);
    }
}
