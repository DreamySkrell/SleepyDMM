//! Routing: lays new pipes joining the vents, scrubbers and loose pipe ends of the selection, one
//! network per family.
//!
//! Autopipe runs first, so the markers the mapper placed are pipes by the time routes are sought.
//! A family's *ports* are the open sides of its devices and pipes; each must be connected through
//! that very side. A network with no open port (an unbroken main, or a marker with nothing around
//! it) can be joined anywhere, turning the pipe there into a manifold. See
//! [`network`](super::network) for how they are joined. Pipes are never taken away, devices never
//! moved or turned.
//!
//! Each new pipe's shape comes from the route, not from its neighbours: two branches that run side
//! by side stay apart.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use sleepydmm_env::{Autopipe, Environment, Route, is_subpath};
use sleepydmm_map::{Coord3, GridMap, Prefab, Transaction, insert_prefab};

use super::network::{Net, Node, Plan, Port, Tree, Work, ground, step, unresolved};
use super::pipes::{self, Pipe, PipeSkip};
use super::{Problem, SIDES, Scope, opposite};
use crate::selection::Selection;

/// What routing is run with, besides the scope.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteOptions {
    /// The variant (hidden, visible) of new pipes where it can't be told: if the pipes in scope
    /// all have one variant, that one is laid.
    pub variant: Option<String>,
}

/// Autopipe on the markers in scope, then new pipes joining what is left open on the selected
/// tiles. Routes stay on those tiles; without a selection (`scope.tiles`) there are none.
pub fn route(
    map: &GridMap,
    env: &Environment,
    config: &Autopipe,
    scope: &Scope,
    skip: &PipeSkip,
    options: &RouteOptions,
) -> Plan {
    let mut outcome = pipes::autopipe(map, env, config, scope, skip);
    let mut plan = Plan::default();
    let (Some(rules), Some(tiles)) = (&config.route, scope.tiles) else {
        plan.outcome = outcome;
        return plan;
    };
    let families: Vec<&str> = config
        .families
        .iter()
        .map(String::as_str)
        .filter(|family| rules.devices.iter().any(|d| d.family == *family))
        .filter(|family| !skip.families.contains(*family))
        .collect();
    plan.found = found_variant(map, config, tiles, &families);
    let variant = plan.found.clone().or(options.variant.clone());

    let mut work = Work::new(map);
    work.apply(&outcome.transaction);
    for family in families {
        let context = Context {
            work: &work,
            env,
            config,
            rules,
            scope,
            tiles,
            family,
            skip,
        };
        let net = context.survey();
        let Some(tree) = net.solve(&mut plan, &mut outcome) else {
            continue;
        };
        let Some(variant) = &variant else {
            plan.needs_choice = true;
            continue;
        };
        let (transaction, laid) = match context.lay(&net, &tree, variant) {
            Ok(laid) => laid,
            Err(missing) => {
                outcome
                    .unresolved
                    .push(unresolved(&net.targets[0], Problem::MissingType(missing)));
                continue;
            }
        };
        work.apply(&transaction);
        outcome.transaction.ops.extend(transaction.ops);
        for (coord, prefab, new) in laid {
            if new {
                outcome.laid += 1;
            } else {
                outcome.reshaped += 1;
                // A marker autopipe found nothing around is dealt with now.
                outcome.unresolved.retain(|left| {
                    left.coord != coord
                        || left.problem != Problem::Unconnected
                        || pipes::pipe(config, &left.path).is_none_or(|p| p.family != family)
                });
            }
            plan.pieces.push((coord, prefab));
        }
    }
    plan.outcome = outcome;
    plan
}

/// The variant of the pipes of these families on the tiles, if there is exactly one.
fn found_variant(
    map: &GridMap,
    config: &Autopipe,
    tiles: &Selection,
    families: &[&str],
) -> Option<String> {
    let found: BTreeSet<&str> = tiles
        .tiles()
        .filter_map(|coord| map.grid().get(coord))
        .flat_map(|tile| &tile.prefabs)
        .filter_map(|prefab| pipes::pipe(config, &prefab.path))
        .filter(|pipe| families.contains(&pipe.family))
        .map(|pipe| pipe.variant)
        .collect();
    (found.len() == 1)
        .then(|| found.first().map(|v| (*v).to_owned()))
        .flatten()
}

/// What routing one family looks at.
struct Context<'a> {
    work: &'a Work<'a>,
    env: &'a Environment,
    config: &'a Autopipe,
    rules: &'a Route,
    scope: &'a Scope<'a>,
    tiles: &'a Selection,
    family: &'a str,
    skip: &'a PipeSkip,
}

/// An atom of the family's networks.
#[derive(Debug, Clone, Copy)]
struct Atom {
    coord: Coord3,
    index: usize,
}

impl Context<'_> {
    /// The sides an atom is open on to this family's pipes; none if it doesn't connect to them.
    fn ports(&self, prefab: &Prefab) -> u8 {
        pipes::ports(self.env, self.config, prefab)
    }

    /// True if the atoms connect across `side` of the first.
    fn connect(&self, from: &Prefab, to: &Prefab, side: u8) -> bool {
        self.ports(from) & side != 0
            && self.ports(to) & opposite(side) != 0
            && pipes::kinds(self.env, self.config, from) & pipes::kinds(self.env, self.config, to)
                != 0
    }

    /// The connect bits of this family's pipes, of any variant.
    fn bits(&self) -> i32 {
        self.config
            .variants
            .iter()
            .map(|variant| {
                let family = self.family;
                pipes::type_path(&self.config.simple, Pipe { variant, family })
            })
            .filter(|path| self.env.find(path).is_some())
            .fold(0, |bits, path| {
                bits | pipes::kinds(self.env, self.config, &Prefab::from_path(&path))
            })
    }

    /// The rule of a device this family connects.
    fn is_device(&self, path: &str) -> bool {
        self.rules
            .devices
            .iter()
            .flat_map(|d| d.types.iter().map(move |t| (t, &d.family)))
            .filter(|(t, _)| is_subpath(path, t))
            .max_by_key(|(t, _)| t.len())
            .is_some_and(|(_, family)| family == self.family)
    }

    fn prefab(&self, atom: Atom) -> &Prefab {
        &self.work.tile(atom.coord).expect("on the map")[atom.index]
    }

    /// The atoms connected to `atom` through its side.
    fn across(&self, atom: Atom, side: u8) -> Vec<Atom> {
        let coord = step(atom.coord, side);
        let Some(prefabs) = self.work.tile(coord) else {
            return Vec::new();
        };
        prefabs
            .iter()
            .enumerate()
            .filter(|(_, other)| self.connect(self.prefab(atom), other, side))
            .map(|(index, _)| Atom { coord, index })
            .collect()
    }

    fn survey(&self) -> Net {
        let bits = self.bits();
        let mut net = Net::default();
        if bits == 0 {
            return net;
        }
        // The family's pipes and devices on the selected tiles, and the networks they are part
        // of, followed wherever they lead.
        let mut networks: BTreeMap<(Coord3, usize), usize> = BTreeMap::new();
        let mut own: Vec<(Atom, bool)> = Vec::new();
        let mut count = 0;
        for coord in self.tiles.tiles() {
            let Some(prefabs) = self.work.tile(coord) else {
                continue;
            };
            for (index, prefab) in prefabs.iter().enumerate() {
                let pipe = pipes::pipe(self.config, &prefab.path)
                    .is_some_and(|pipe| pipe.family == self.family);
                if !pipe && !self.is_device(&prefab.path) {
                    continue;
                }
                let atom = Atom { coord, index };
                own.push((atom, pipe));
                if let Entry::Vacant(seed) = networks.entry((coord, index)) {
                    let mut stack = vec![atom];
                    seed.insert(count);
                    while let Some(atom) = stack.pop() {
                        for (side, ..) in SIDES {
                            for other in self.across(atom, side) {
                                if let Entry::Vacant(entry) =
                                    networks.entry((other.coord, other.index))
                                {
                                    entry.insert(count);
                                    stack.push(other);
                                }
                            }
                        }
                    }
                    count += 1;
                }
            }
        }

        // Their open sides. A marker still there has nothing around it; it is a main. An end that
        // leads off the selection is the mapper's business.
        let mut open: Vec<(Atom, u8, bool)> = Vec::new();
        let mut hidden = BTreeSet::new();
        for &(atom, pipe) in &own {
            let prefab = self.prefab(atom);
            if pipes::is_marker(self.config, &prefab.path) {
                continue;
            }
            for (side, ..) in SIDES {
                if self.ports(prefab) & side == 0 || !self.across(atom, side).is_empty() {
                    continue;
                }
                let front = step(atom.coord, side);
                if pipe && !self.tiles.contains(front) {
                    continue;
                }
                if !self.scope.shows(atom.coord, atom.index, &prefab.path) {
                    hidden.insert((atom.coord, atom.index));
                    continue;
                }
                open.push((atom, side, pipe));
            }
        }
        net.hidden = hidden.len();
        let with_ports: BTreeSet<usize> = open
            .iter()
            .map(|(atom, ..)| networks[&(atom.coord, atom.index)])
            .collect();

        // The tiles routes may use.
        for coord in self.tiles.tiles() {
            let Some(prefabs) = self.work.tile(coord) else {
                continue;
            };
            let mut taken = false;
            let mut main = None;
            for (index, prefab) in prefabs.iter().enumerate() {
                if self.ports(prefab) == 0
                    || pipes::kinds(self.env, self.config, prefab) & bits == 0
                {
                    continue;
                }
                taken = true;
                let Some(&network) = networks.get(&(coord, index)) else {
                    continue;
                };
                let family_pipe = pipes::pipe(self.config, &prefab.path)
                    .is_some_and(|pipe| pipe.family == self.family);
                let marker = pipes::is_marker(self.config, &prefab.path);
                let skipped = marker
                    && pipes::pipe(self.config, &prefab.path)
                        .is_some_and(|pipe| self.skip.variants.contains(pipe.variant));
                if family_pipe
                    && !skipped
                    && !with_ports.contains(&network)
                    && self.scope.shows(coord, index, &prefab.path)
                {
                    let sides = if marker {
                        SIDES
                            .into_iter()
                            .map(|(side, ..)| side)
                            .filter(|&side| !self.across(Atom { coord, index }, side).is_empty())
                            .fold(0, |sides, side| sides | side)
                    } else {
                        self.ports(prefab)
                    };
                    // All four open: nothing could be added.
                    if sides != 15 {
                        main = Some(Node::Main {
                            network,
                            index,
                            sides,
                        });
                    }
                }
            }
            let node = match main {
                Some(node) => node,
                None if taken => continue,
                None => ground(
                    prefabs,
                    self.rules.cost,
                    &self.rules.costs,
                    &self.rules.avoid,
                ),
            };
            net.nodes.insert(coord, node);
        }
        net.add_mains(
            |coord, index| self.prefab(Atom { coord, index }).path.clone(),
            self.family,
        );
        for (atom, side, _) in open {
            let port = Port {
                coord: atom.coord,
                sides: side,
                network: networks[&(atom.coord, atom.index)],
            };
            net.add_port(port, self.prefab(atom).path.clone(), self.family);
        }
        net.drop_idle(|coord, index| {
            pipes::is_marker(self.config, &self.prefab(Atom { coord, index }).path)
        });
        net
    }

    /// The edit that lays the tree, and its pipes: with their tiles, and whether they are new
    /// rather than reshaped. Fails with the path of a type the codebase lacks.
    #[allow(clippy::type_complexity)]
    fn lay(
        &self,
        net: &Net,
        tree: &Tree,
        variant: &str,
    ) -> Result<(Transaction, Vec<(Coord3, Prefab, bool)>), String> {
        let mut transaction = Transaction::new();
        let mut laid = Vec::new();
        for (coord, added) in tree.sides() {
            let mut prefabs = self.work.tile(coord).expect("on the map").to_vec();
            let prefab = match net.nodes[&coord] {
                // Its port was open already.
                Node::Ports(_) => continue,
                Node::Free { .. } => {
                    let prefab = Prefab::from_path("");
                    let prefab = self.shaped(prefab, variant, added)?;
                    insert_prefab(&mut prefabs, prefab.clone());
                    (prefab, true)
                }
                Node::Main {
                    index, sides: open, ..
                } => {
                    let old = &prefabs[index];
                    let own = pipes::pipe(self.config, &old.path).expect("mains are pipes");
                    let marker = pipes::is_marker(self.config, &old.path);
                    if !marker && added & !open == 0 {
                        continue;
                    }
                    let new = self.shaped(old.clone(), own.variant, open | added)?;
                    if new == *old {
                        continue;
                    }
                    prefabs[index] = new.clone();
                    (new, false)
                }
            };
            transaction.set_tile(coord, prefabs);
            laid.push((coord, prefab.0, prefab.1));
        }
        Ok((transaction, laid))
    }

    /// `prefab` made into the family's pipe that is open on `sides`, keeping its other vars.
    fn shaped(&self, mut prefab: Prefab, variant: &str, sides: u8) -> Result<Prefab, String> {
        let (shape, dir) = match pipes::piece(self.config, sides) {
            Some((shape, dir)) => (shape, Some(dir)),
            None => (self.config.manifold4w.as_str(), None),
        };
        let family = self.family;
        prefab.path = pipes::type_path(shape, Pipe { variant, family });
        if self.env.find(&prefab.path).is_none() {
            return Err(prefab.path);
        }
        match dir {
            Some(dir) => pipes::set_dir(self.env, &mut prefab, dir),
            None => {
                prefab.vars.shift_remove("dir");
            }
        }
        Ok(prefab)
    }
}
