//! Access datums: the meaning of the ids in access lists such as `req_access`, read from the code
//! as the codebase config's [`Access`] says.

use std::collections::BTreeMap;

use dreammaker::constants::Constant;

use crate::{Access, Environment};

/// One access: its id, its datum type and what it is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessDatum {
    pub id: i32,
    pub path: String,
    pub desc: String,
}

/// Every access of an environment.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AccessIds {
    /// The vars holding access lists.
    vars: Vec<String>,
    /// The datums' base type, left out of their names.
    base: String,
    /// Sorted by path.
    datums: Vec<AccessDatum>,
    /// Index in `datums` of the datum of each id; the first by path if several share it.
    by_id: BTreeMap<i32, usize>,
}

impl AccessIds {
    /// Reads every access datum of `env`: the subtypes of the config's base that aren't
    /// abstract and have a whole number id.
    pub fn load(env: &Environment, config: &Access) -> AccessIds {
        let mut datums = Vec::new();
        if let Some(base) = env.find(&config.datum) {
            for id in env
                .types()
                .filter(|&id| id != base && env.is_subtype(id, base))
            {
                let path = env.path(id);
                if env.is_abstract(path) {
                    continue;
                }
                let Some(Constant::Float(number)) = env.type_var(id, &config.id_var).constant()
                else {
                    continue;
                };
                if number.fract() != 0.0 {
                    continue;
                }
                let desc = (config.desc_var.as_deref())
                    .and_then(|var| env.type_var(id, var).constant())
                    .and_then(Constant::as_str)
                    .unwrap_or_default()
                    .to_owned();
                datums.push(AccessDatum {
                    id: *number as i32,
                    path: path.to_owned(),
                    desc,
                });
            }
        }
        datums.sort_by(|a, b| a.path.cmp(&b.path));
        let mut by_id = BTreeMap::new();
        for (index, datum) in datums.iter().enumerate() {
            by_id.entry(datum.id).or_insert(index);
        }
        AccessIds {
            vars: config.vars.clone(),
            base: config.datum.clone(),
            datums,
            by_id,
        }
    }

    /// True if the var holds an access list.
    pub fn is_access_var(&self, name: &str) -> bool {
        self.vars.iter().any(|var| var == name)
    }

    /// The datum of an id, if there is one.
    pub fn get(&self, id: i32) -> Option<&AccessDatum> {
        self.by_id.get(&id).map(|&index| &self.datums[index])
    }

    /// Every datum, sorted by path.
    pub fn all(&self) -> &[AccessDatum] {
        &self.datums
    }

    /// A datum's path without the base type: `…/horizon/paramedic` for
    /// `/datum/access/horizon/paramedic`.
    pub fn short_path<'a>(&self, path: &'a str) -> std::borrow::Cow<'a, str> {
        match path.strip_prefix(self.base.as_str()) {
            Some(rest) if rest.starts_with('/') => format!("…{rest}").into(),
            _ => path.into(),
        }
    }
}
