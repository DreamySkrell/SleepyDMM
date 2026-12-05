//! The loaded codebase: its atom type tree and var lookup.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dreammaker::FileList;
use dreammaker::constants::Constant;
use dreammaker::objtree::{NodeIndex, ObjectTree, Type, VarDeclaration};
use sleepydmm_map::Prefab;

use crate::{CodebaseConfig, EnvError};

/// A type in the environment's tree. Only valid for the environment it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TypeId(u32);

impl TypeId {
    fn node(self) -> NodeIndex {
        NodeIndex::new(self.0 as usize)
    }

    fn from_node(node: NodeIndex) -> TypeId {
        TypeId(node.index() as u32)
    }
}

/// The result of looking up a var.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VarValue<'a> {
    /// The var has this value.
    Value(&'a Constant),
    /// The var is set to an expression the parser could not evaluate at compile time, e.g.
    /// `"[base_state]_on"` or a proc call. The game would compute it at runtime; we can't.
    NotConstant,
    /// Neither the instance, its type nor any parent type has the var.
    Missing,
}

impl<'a> VarValue<'a> {
    /// The value, if it is known. `NotConstant` reads as `null`, as in StrongDMM.
    pub fn constant(self) -> Option<&'a Constant> {
        match self {
            VarValue::Value(value) => Some(value),
            VarValue::NotConstant | VarValue::Missing => None,
        }
    }
}

/// Counts of types in an environment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EnvStats {
    pub types: usize,
    pub areas: usize,
    pub turfs: usize,
    pub objs: usize,
    pub mobs: usize,
}

/// A parsed codebase.
///
/// Types form a tree by path (`/obj/item` is under `/obj`), which is what the editor shows. Var
/// values are inherited along `parent_type` instead, which is usually but not always the same.
pub struct Environment {
    dme: PathBuf,
    objtree: ObjectTree,
    /// The code files read, for where types are defined.
    files: FileList,
    /// Path parent of each type, indexed by `TypeId`. The root has none.
    parents: Vec<Option<TypeId>>,
    /// Path children of each type, sorted by name.
    children: Vec<Vec<TypeId>>,
    /// See [`CodebaseConfig::abstract_var`].
    abstract_var: Option<String>,
    /// Diagnostics reported by the parser, of any severity. The object tree is best-effort when
    /// there are errors.
    pub diagnostics: usize,
    pub load_time: Duration,
}

impl Environment {
    /// Parses the `.dme` and everything it includes. Takes seconds on a large codebase, so the
    /// UI should call this on a background thread.
    pub fn load(dme: &Path) -> Result<Environment, EnvError> {
        let start = Instant::now();
        let context = dreammaker::Context::default();
        context.autodetect_config(dme);
        let objtree = context.parse_environment(dme).map_err(|e| EnvError::Load {
            path: dme.to_owned(),
            message: e.to_string(),
        })?;
        let diagnostics = context.errors().len();
        Ok(Environment::from_objtree(
            dme.to_owned(),
            objtree,
            context.clone_file_list(),
            diagnostics,
            start.elapsed(),
        ))
    }

    fn from_objtree(
        dme: PathBuf,
        objtree: ObjectTree,
        files: FileList,
        diagnostics: usize,
        load_time: Duration,
    ) -> Environment {
        let count = objtree.node_indices().count();
        let mut parents = vec![None; count];
        let mut children = vec![Vec::new(); count];
        for ty in objtree.iter_types() {
            // `TypeRef::children` iterates a BTreeMap by name, so these come out sorted.
            let id = TypeId::from_node(ty.index());
            for child in ty.children() {
                let child_id = TypeId::from_node(child.index());
                parents[child_id.0 as usize] = Some(id);
                children[id.0 as usize].push(child_id);
            }
        }
        let abstract_var = CodebaseConfig::for_dme(&dme).and_then(|config| config.abstract_var);
        Environment {
            abstract_var,
            dme,
            objtree,
            files,
            parents,
            children,
            diagnostics,
            load_time,
        }
    }

    /// The `.dme` this environment was loaded from.
    pub fn dme(&self) -> &Path {
        &self.dme
    }

    /// The folder icon paths are relative to: the `.dme`'s folder.
    pub fn root_dir(&self) -> &Path {
        self.dme.parent().unwrap_or(Path::new("."))
    }

    /// Where a type is first defined in the code: its file and line (from 1). `None` for types
    /// built into BYOND that the code never declares.
    pub fn definition(&self, id: TypeId) -> Option<(PathBuf, u32)> {
        let location = self.ty(id).location;
        if location.is_builtins() {
            return None;
        }
        // Paths are relative to the `.dme`'s folder, with `/` separators; rebuilding the path
        // from its components gives the platform's separators throughout.
        let path = self.root_dir().join(self.files.get_path(location.file));
        Some((path.components().collect(), location.line))
    }

    /// SpacemanDMM's object tree, for anything this API does not cover.
    pub fn objtree(&self) -> &ObjectTree {
        &self.objtree
    }

    /// The root of the type tree (path `""`), whose children are `/area`, `/datum`, `/obj`...
    pub fn root(&self) -> TypeId {
        TypeId(0)
    }

    /// The type with this exact path, e.g. `/obj/item`.
    pub fn find(&self, path: &str) -> Option<TypeId> {
        if path.is_empty() {
            return None;
        }
        self.objtree
            .find(path)
            .map(|ty| TypeId::from_node(ty.index()))
    }

    pub fn path(&self, id: TypeId) -> &str {
        &self.ty(id).path
    }

    /// The last segment of the type's path.
    pub fn name(&self, id: TypeId) -> &str {
        self.ty(id).name()
    }

    /// The type one path segment up. `None` for the root.
    pub fn parent(&self, id: TypeId) -> Option<TypeId> {
        self.parents[id.0 as usize]
    }

    /// The types one path segment down, sorted by name.
    pub fn children(&self, id: TypeId) -> &[TypeId] {
        &self.children[id.0 as usize]
    }

    /// Every type, the root first.
    pub fn types(&self) -> impl Iterator<Item = TypeId> + '_ {
        (0..self.children.len() as u32).map(TypeId)
    }

    /// True if `id` is `ancestor` or inherits from it (along `parent_type`).
    pub fn is_subtype(&self, id: TypeId, ancestor: TypeId) -> bool {
        let ancestor = self.ty(ancestor);
        let mut current = Some(self.ty(id));
        while let Some(ty) = current {
            if std::ptr::eq(ty, ancestor) {
                return true;
            }
            current = self.objtree.parent_of(ty);
        }
        false
    }

    /// A var's value on a type, inherited from its parent types if it doesn't set it.
    pub fn type_var(&self, id: TypeId, name: &str) -> VarValue<'_> {
        let mut current = Some(self.ty(id));
        while let Some(ty) = current {
            if let Some(var) = ty.vars.get(name) {
                return match &var.value.constant {
                    Some(value) => VarValue::Value(value),
                    None => VarValue::NotConstant,
                };
            }
            current = self.objtree.parent_of(ty);
        }
        VarValue::Missing
    }

    /// True if the var is declared `tmp`, `const` or `static` (on this type or the parent type
    /// that declares it). StrongDMM hides these vars by default.
    pub fn is_tmp_const_or_static(&self, id: TypeId, name: &str) -> bool {
        self.declaration(id, name).is_some_and(|declaration| {
            let flags = &declaration.var_type.flags;
            flags.is_tmp() || flags.is_const() || flags.is_static()
        })
    }

    /// True if the var is declared `const` or `static`, so a map can't set it (StrongDMM shows
    /// these read-only).
    pub fn is_read_only(&self, id: TypeId, name: &str) -> bool {
        self.declaration(id, name).is_some_and(|declaration| {
            let flags = &declaration.var_type.flags;
            flags.is_const() || flags.is_static()
        })
    }

    /// The type that declares the var (`var/name`): `id` or the nearest parent type that does.
    pub fn declared_in(&self, id: TypeId, name: &str) -> Option<TypeId> {
        let mut current = Some(id);
        while let Some(at) = current {
            let ty = self.ty(at);
            if ty
                .vars
                .get(name)
                .is_some_and(|var| var.declaration.is_some())
            {
                return Some(at);
            }
            current = ty.parent_type_index().map(TypeId::from_node);
        }
        None
    }

    fn declaration(&self, id: TypeId, name: &str) -> Option<&VarDeclaration> {
        let at = self.declared_in(id, name)?;
        self.ty(at).vars.get(name)?.declaration.as_ref()
    }

    /// Sets the var that marks abstract types ([`CodebaseConfig::abstract_var`]), for a config
    /// other than the one picked by the `.dme`'s name.
    pub fn set_abstract_var(&mut self, name: Option<String>) {
        self.abstract_var = name;
    }

    /// True if the type is abstract: only a base for its subtypes, never to be placed. The
    /// codebase marks it by setting its abstract var to its own path, which subtypes inherit
    /// without becoming abstract themselves.
    pub fn is_abstract(&self, path: &str) -> bool {
        let (Some(var), Some(id)) = (&self.abstract_var, self.find(path)) else {
            return false;
        };
        let Some(Constant::Prefab(pop)) = self.type_var(id, var).constant() else {
            return false;
        };
        let segments = pop.path.iter().flat_map(|segment| ["/", segment.as_str()]);
        segments.collect::<String>() == path
    }

    /// `prefab`, unless its type is abstract.
    pub fn placeable<'a>(&self, prefab: Option<&'a Prefab>) -> Option<&'a Prefab> {
        prefab.filter(|prefab| !self.is_abstract(&prefab.path))
    }

    /// True if the type itself declares or sets the var, rather than inheriting it.
    pub fn sets_var(&self, id: TypeId, name: &str) -> bool {
        self.ty(id).vars.contains_key(name)
    }

    /// A var's value on a map instance: its own value if the prefab sets it, otherwise its type's.
    /// A prefab whose type the codebase doesn't have only has its own vars.
    pub fn instance_var<'a>(&'a self, prefab: &'a Prefab, name: &str) -> VarValue<'a> {
        if let Some(value) = prefab.vars.get(name) {
            return VarValue::Value(value);
        }
        match self.find(&prefab.path) {
            Some(id) => self.type_var(id, name),
            None => VarValue::Missing,
        }
    }

    /// Names of every var a type has, its own and inherited, each once. Parent types' vars come
    /// first, in declaration order, so built-in vars like `name` and `icon` lead. The root type's
    /// vars are globals (`NORTH`, `SEE_MOBS`...), not the type's, and are left out.
    pub fn var_names(&self, id: TypeId) -> Vec<&str> {
        let mut chain = Vec::new();
        let mut current = Some(self.ty(id));
        while let Some(ty) = current.filter(|ty| !ty.is_root()) {
            chain.push(ty);
            current = self.objtree.parent_of(ty);
        }
        let mut seen = std::collections::HashSet::new();
        let mut names = Vec::new();
        for ty in chain.into_iter().rev() {
            for name in ty.vars.keys() {
                if seen.insert(name.as_str()) {
                    names.push(name.as_str());
                }
            }
        }
        names
    }

    /// The turf the map puts on tiles that have none: `/world`'s `turf` var.
    pub fn default_turf(&self) -> Option<String> {
        self.world_type_var("turf")
    }

    /// The area the map puts on tiles that have none: `/world`'s `area` var.
    pub fn default_area(&self) -> Option<String> {
        self.world_type_var("area")
    }

    fn world_type_var(&self, name: &str) -> Option<String> {
        let world = self.find("/world")?;
        match self.type_var(world, name).constant()? {
            Constant::Prefab(pop) if pop.vars.is_empty() => Some(
                pop.path
                    .iter()
                    .flat_map(|segment| ["/", segment.as_str()])
                    .collect(),
            ),
            _ => None,
        }
    }

    pub fn stats(&self) -> EnvStats {
        let mut stats = EnvStats::default();
        for ty in self.objtree.iter_types() {
            stats.types += 1;
            let path = ty.path.as_str();
            let counter = if is_subpath(path, "/area") {
                &mut stats.areas
            } else if is_subpath(path, "/turf") {
                &mut stats.turfs
            } else if is_subpath(path, "/obj") {
                &mut stats.objs
            } else if is_subpath(path, "/mob") {
                &mut stats.mobs
            } else {
                continue;
            };
            *counter += 1;
        }
        stats
    }

    fn ty(&self, id: TypeId) -> &Type {
        &self.objtree[id.node()]
    }
}

/// True if `path` is `parent` or below it, e.g. `/obj/item` is under `/obj` but `/object` is not.
pub fn is_subpath(path: &str, parent: &str) -> bool {
    path.strip_prefix(parent)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subpath_matches_whole_segments() {
        assert!(is_subpath("/obj", "/obj"));
        assert!(is_subpath("/obj/item", "/obj"));
        assert!(!is_subpath("/object", "/obj"));
        assert!(!is_subpath("/turf", "/obj"));
    }

    #[test]
    fn environment_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<Environment>();
    }
}
