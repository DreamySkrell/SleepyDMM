//! Cable routing: lays new cables of one colour joining the APCs without a knot and the loose
//! cable ends of the selection.
//!
//! Autowire runs first, so the markers the mapper placed are cables by the time routes are sought.
//! An APC without a knot that has a cable of the colour on its tile, or one beside it pointing at
//! it, just gets one; any other is to be reached from whichever side is cheapest, and ends the
//! route there. A loose end is one that points at a
//! selected tile where no cable points back; it must be connected through that side. A network
//! without one can be joined anywhere, by a cable sharing an end with one of its own. See
//! [`network`](super::network) for how they are joined. Cables are never changed or taken away.
//!
//! As in game, cables connect whatever their colour. So a new one may cross cables of other
//! colours, but never shares an end with one or points at one's end.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use sleepydmm_env::{Autowire, Environment, TypeId, WireRoute};
use sleepydmm_map::{Coord3, GridMap, Prefab, Transaction, insert_prefab};

use super::network::{Net, Node, Plan, Port, Target, Tree, Work, ground, step, unresolved};
use super::wires::{
    autowire, cable_markers, cable_type, color, ends, has_knot, is_apc, is_cable, is_marker,
    segments, strip_ends,
};
use super::{Choice, Outcome, Problem, SIDES, Scope, Unresolved, opposite};
use crate::selection::Selection;

const ALL: u8 = 15;

/// What cable routing is run with, besides the scope.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WireOptions {
    /// The marker type of the colour to lay where the selected cables don't tell: if the cables
    /// in scope all have one colour, that one is laid.
    pub marker: Option<String>,
}

/// Autowire on the markers in scope (but those of the types in `skip`), then new cables of one
/// colour joining the APCs and loose ends of the selected tiles. Routes stay on those tiles;
/// without a selection (`scope.tiles`) there are none.
pub fn wire_route(
    map: &GridMap,
    env: &Environment,
    config: &Autowire,
    scope: &Scope,
    skip: &BTreeSet<String>,
    options: &WireOptions,
) -> Plan {
    let mut outcome = autowire(map, env, config, scope, skip);
    let mut plan = Plan::default();
    let (Some(rules), Some(tiles)) = (&config.route, scope.tiles) else {
        plan.outcome = outcome;
        return plan;
    };
    let mut work = Work::new(map);
    work.apply(&outcome.transaction);
    let markers = cable_markers(env, config);
    plan.found = found_color(env, config, &work, tiles, &markers);
    let chosen = plan
        .found
        .as_ref()
        .or(options.marker.as_ref())
        .and_then(|key| markers.iter().find(|marker| marker.key == *key));
    // The cable types are beside the marker's.
    let parent = chosen.and_then(|marker| marker.key.rsplit_once('/'));
    let base = parent.and_then(|(parent, _)| env.find(parent));
    let (Some(chosen), Some((parent, _)), Some(base)) = (chosen, parent, base) else {
        plan.needs_choice = tiles
            .tiles()
            .filter_map(|coord| work.tile(coord))
            .flatten()
            .any(|p| is_cable(config, p) || is_apc(config, p));
        plan.outcome = outcome;
        return plan;
    };
    let wire = Wire {
        env,
        config,
        rules,
        scope,
        tiles,
        skip,
        color: lowercase(chosen.color.as_deref()),
        marker: &chosen.key,
        parent,
        base,
    };

    wire.knot_apcs(&mut work, &mut plan, &mut outcome);
    let (net, apcs) = wire.survey(&work);
    if let Some(tree) = net.solve(&mut plan, &mut outcome) {
        match wire.lay(&work, &net, &apcs, &tree) {
            Ok((transaction, laid)) => {
                outcome.transaction.ops.extend(transaction.ops);
                for (coord, prefab) in laid {
                    outcome.laid += 1;
                    // A marker autowire found nothing around is dealt with now.
                    outcome.unresolved.retain(|left| {
                        left.coord != coord
                            || left.problem != Problem::Unconnected
                            || left.path != wire.marker
                    });
                    plan.pieces.push((coord, prefab));
                }
            }
            Err(missing) => outcome
                .unresolved
                .push(unresolved(&net.targets[0], Problem::MissingType(missing))),
        }
    }
    plan.outcome = outcome;
    plan
}

/// A colour, to compare by.
fn lowercase(color: Option<&str>) -> Option<String> {
    color.map(str::to_lowercase)
}

/// The marker type of the colour of the cables on the tiles, if they all have one colour.
fn found_color(
    env: &Environment,
    config: &Autowire,
    work: &Work,
    tiles: &Selection,
    markers: &[Choice],
) -> Option<String> {
    let found: BTreeSet<Option<String>> = tiles
        .tiles()
        .filter_map(|coord| work.tile(coord))
        .flatten()
        .filter(|prefab| is_cable(config, prefab))
        .map(|prefab| lowercase(color(env, prefab)))
        .collect();
    let only = found.first().filter(|_| found.len() == 1)?;
    markers
        .iter()
        .find(|m| lowercase(m.color.as_deref()) == *only)
        .map(|m| m.key.clone())
}

/// The cardinal sides in a mask, one at a time.
fn each(sides: u8) -> impl Iterator<Item = u8> {
    SIDES
        .into_iter()
        .map(|(side, ..)| side)
        .filter(move |side| sides & side != 0)
}

/// What routing one colour looks at.
struct Wire<'a> {
    env: &'a Environment,
    config: &'a Autowire,
    rules: &'a WireRoute,
    scope: &'a Scope<'a>,
    tiles: &'a Selection,
    skip: &'a BTreeSet<String>,
    color: Option<String>,
    /// The colour's marker type, and the type above it.
    marker: &'a str,
    parent: &'a str,
    base: TypeId,
}

impl Wire<'_> {
    fn ours(&self, prefab: &Prefab) -> bool {
        is_cable(self.config, prefab) && lowercase(color(self.env, prefab)) == self.color
    }

    fn foreign(&self, prefab: &Prefab) -> bool {
        is_cable(self.config, prefab) && !self.ours(prefab)
    }

    fn marker_cable(&self, prefab: &Prefab) -> bool {
        is_marker(self.env, self.config, prefab)
    }

    /// The ends of a cable; none for other atoms and markers.
    fn all_ends(&self, prefab: &Prefab) -> Option<[u8; 2]> {
        if !is_cable(self.config, prefab) {
            return None;
        }
        ends(self.env, prefab).map(|(a, b)| [a, b])
    }

    /// The sides a cable points at.
    fn sides(&self, prefab: &Prefab) -> u8 {
        self.all_ends(prefab).map_or(0, |ends| {
            each(ALL)
                .filter(|side| ends.contains(side))
                .fold(0, |sides, side| sides | side)
        })
    }

    /// True if one of the cables `which` picks beyond `side` of `coord` points back.
    fn met(&self, work: &Work, coord: Coord3, side: u8, which: impl Fn(&Prefab) -> bool) -> bool {
        work.tile(step(coord, side)).is_some_and(|prefabs| {
            prefabs
                .iter()
                .any(|p| which(p) && self.sides(p) & opposite(side) != 0)
        })
    }

    /// The APC of a tile that has no knot under it, and its place there.
    fn bare_apc<'p>(&self, prefabs: &'p [Prefab]) -> Option<(usize, &'p Prefab)> {
        if has_knot(self.env, self.config, prefabs) {
            return None;
        }
        prefabs
            .iter()
            .enumerate()
            .find(|(_, p)| is_apc(self.config, p))
    }

    /// The sides the tile's cables of the colour point at.
    fn own_sides(&self, prefabs: &[Prefab]) -> u8 {
        prefabs
            .iter()
            .filter(|p| self.ours(p))
            .fold(0, |sides, p| sides | self.sides(p))
    }

    /// A new cable with these ends. Fails with what the codebase lacks.
    fn cable(&self, (a, b): (u8, u8)) -> Result<Prefab, String> {
        let wanted = (a.min(b), a.max(b));
        cable_type(self.env, self.base, wanted)
            .map(Prefab::from_path)
            .ok_or_else(|| format!("{} cable {}-{}", self.parent, wanted.0, wanted.1))
    }

    /// Puts knots under the APCs that have a cable of the colour already: on their tile, or
    /// beside it and pointing at it.
    fn knot_apcs(&self, work: &mut Work, plan: &mut Plan, outcome: &mut Outcome) {
        let mut transaction = Transaction::new();
        for coord in self.tiles.tiles() {
            let Some(prefabs) = work.tile(coord) else {
                continue;
            };
            let Some((index, apc)) = self.bare_apc(prefabs) else {
                continue;
            };
            let own = self.own_sides(prefabs);
            // The sides where a cable points at the tile, and nothing there points back.
            let pointed = each(ALL)
                .filter(|&side| {
                    self.met(work, coord, side, |p| self.ours(p))
                        && !self.met(work, coord, side, |p| self.foreign(p))
                        && !prefabs
                            .iter()
                            .any(|p| is_cable(self.config, p) && self.sides(p) & side != 0)
                })
                .fold(0, |sides, side| sides | side);
            if own | pointed == 0 {
                continue;
            }
            if !self.scope.shows(coord, index, &apc.path) {
                outcome.hidden += 1;
                continue;
            }
            // The knot shares its end with a cable on the tile, towards a side that leads
            // somewhere if one does; without one, it points at a cable beside.
            let side = each(own)
                .find(|&side| self.met(work, coord, side, |_| true))
                .or_else(|| each(own).next())
                .or_else(|| each(pointed).next())
                .expect("there are sides");
            let new: Result<Vec<Prefab>, String> = std::iter::once((0, side))
                .chain(each(pointed & !side).map(|other| (side, other)))
                .map(|ends| self.cable(ends))
                .collect();
            match new {
                Ok(new) => {
                    plan.targets.push(Target {
                        coord,
                        path: apc.path.clone(),
                        family: self.marker.to_owned(),
                        side: None,
                    });
                    let mut prefabs = prefabs.to_vec();
                    for cable in new {
                        insert_prefab(&mut prefabs, cable.clone());
                        outcome.laid += 1;
                        plan.pieces.push((coord, cable));
                    }
                    transaction.set_tile(coord, prefabs);
                }
                Err(missing) => outcome.unresolved.push(Unresolved {
                    coord,
                    path: apc.path.clone(),
                    problem: Problem::MissingType(missing),
                }),
            }
        }
        work.apply(&transaction);
        outcome.transaction.ops.extend(transaction.ops);
    }

    /// The colour's part of the selection, and the tiles of the APCs to be reached.
    fn survey(&self, work: &Work) -> (Net, BTreeSet<Coord3>) {
        let mut net = Net::default();
        // The cables of the colour on the selected tiles, and the networks they are part of,
        // followed wherever they lead, through cables of any colour.
        let mut networks: BTreeMap<(Coord3, usize), usize> = BTreeMap::new();
        let mut own: Vec<(Coord3, usize)> = Vec::new();
        let mut count = 0;
        for coord in self.tiles.tiles() {
            let Some(prefabs) = work.tile(coord) else {
                continue;
            };
            for (index, _) in prefabs.iter().enumerate().filter(|(_, p)| self.ours(p)) {
                own.push((coord, index));
                if let Entry::Vacant(seed) = networks.entry((coord, index)) {
                    seed.insert(count);
                    let mut stack = vec![(coord, index)];
                    while let Some((coord, index)) = stack.pop() {
                        for other in self.connected(work, coord, index) {
                            if let Entry::Vacant(entry) = networks.entry(other) {
                                entry.insert(count);
                                stack.push(other);
                            }
                        }
                    }
                    count += 1;
                }
            }
        }

        // Their loose ends, each with a cable that has it. One that leads off the selection is the
        // mapper's business.
        let mut open: BTreeMap<(Coord3, u8), usize> = BTreeMap::new();
        let mut hidden = BTreeSet::new();
        for &(coord, index) in &own {
            let prefab = &work.tile(coord).expect("on the map")[index];
            for side in each(self.sides(prefab)) {
                let front = step(coord, side);
                // A marker left beside it will join it.
                let marked = work.tile(front).is_some_and(|prefabs| {
                    prefabs.iter().any(|p| self.ours(p) && self.marker_cable(p))
                });
                if !self.tiles.contains(front) || marked || self.met(work, coord, side, |_| true) {
                    continue;
                }
                if !self.scope.shows(coord, index, &prefab.path) {
                    hidden.insert((coord, index));
                    continue;
                }
                open.insert((coord, side), index);
            }
        }
        let with_ports: BTreeSet<usize> = open
            .iter()
            .map(|(&(coord, _), &index)| networks[&(coord, index)])
            .collect();

        // The tiles routes may use, and the APCs.
        let mut apcs = Vec::new();
        for coord in self.tiles.tiles() {
            let Some(prefabs) = work.tile(coord) else {
                continue;
            };
            // Cables of other colours close the sides they point at, and are pointed at from.
            let blocked = each(ALL)
                .filter(|&side| {
                    prefabs
                        .iter()
                        .any(|p| self.foreign(p) && self.sides(p) & side != 0)
                        || self.met(work, coord, side, |p| self.foreign(p))
                })
                .fold(0, |sides, side| sides | side);
            if blocked != 0 {
                net.blocked.insert(coord, blocked);
            }
            if let Some((index, apc)) = self.bare_apc(prefabs)
                && self.own_sides(prefabs) == 0
            {
                if self.scope.shows(coord, index, &apc.path) {
                    apcs.push((coord, apc.path.clone(), ALL & !blocked));
                } else {
                    hidden.insert((coord, index));
                }
                continue;
            }
            let mut taken = false;
            let mut main = None;
            for (index, prefab) in prefabs.iter().enumerate() {
                if !self.ours(prefab) {
                    continue;
                }
                taken = true;
                if !self.scope.shows(coord, index, &prefab.path) {
                    continue;
                }
                let network = networks[&(coord, index)];
                let sides = if self.marker_cable(prefab) {
                    // Autowire found nothing around it, unless it was told to leave it.
                    if self.skip.contains(&prefab.path) {
                        continue;
                    }
                    0
                } else {
                    let sides = prefabs
                        .iter()
                        .enumerate()
                        .filter(|(other, p)| self.ours(p) && networks[&(coord, *other)] == network)
                        .fold(0, |sides, (_, p)| sides | self.sides(p));
                    // With all four taken, nothing could be added.
                    if with_ports.contains(&network) || sides == 0 || sides == ALL {
                        continue;
                    }
                    sides
                };
                main = Some(Node::Main {
                    network,
                    index,
                    sides,
                });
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
        net.hidden = hidden.len();

        let atom = |coord, index: usize| &work.tile(coord).expect("on the map")[index];
        net.add_mains(|coord, index| atom(coord, index).path.clone(), self.marker);
        for ((coord, side), index) in open {
            let port = Port {
                coord,
                sides: side,
                network: networks[&(coord, index)],
            };
            net.add_port(port, atom(coord, index).path.clone(), self.marker);
        }
        let mut reached = BTreeSet::new();
        for (coord, path, sides) in apcs {
            let port = Port {
                coord,
                sides,
                network: count,
            };
            count += 1;
            net.add_port(port, path, self.marker);
            reached.insert(coord);
        }
        net.drop_idle(|coord, index| self.marker_cable(atom(coord, index)));
        (net, reached)
    }

    /// The cables joined to this one: those pointing back at it from beside, and those on its
    /// tile sharing an end.
    fn connected(&self, work: &Work, coord: Coord3, index: usize) -> Vec<(Coord3, usize)> {
        let prefabs = work.tile(coord).expect("on the map");
        let Some(own) = self.all_ends(&prefabs[index]) else {
            return Vec::new();
        };
        let mut found: Vec<(Coord3, usize)> = prefabs
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                self.all_ends(p)
                    .is_some_and(|ends| ends.iter().any(|end| own.contains(end)))
            })
            .map(|(index, _)| (coord, index))
            .collect();
        for side in each(self.sides(&prefabs[index])) {
            let front = step(coord, side);
            let beyond = work.tile(front).unwrap_or_default();
            found.extend(
                beyond
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| self.sides(p) & opposite(side) != 0)
                    .map(|(index, _)| (front, index)),
            );
        }
        found
    }

    /// The edit that lays the tree, and its new cables with their tiles. Fails with what the
    /// codebase lacks.
    #[allow(clippy::type_complexity)]
    fn lay(
        &self,
        work: &Work,
        net: &Net,
        apcs: &BTreeSet<Coord3>,
        tree: &Tree,
    ) -> Result<(Transaction, Vec<(Coord3, Prefab)>), String> {
        let mut transaction = Transaction::new();
        let mut laid = Vec::new();
        for (coord, added) in tree.sides() {
            let mut prefabs = work.tile(coord).expect("on the map").to_vec();
            let new: Vec<Prefab> = match net.nodes[&coord] {
                Node::Ports(_) if apcs.contains(&coord) => {
                    // An unresolved marker under it gives way to the knot.
                    prefabs.retain(|p| !(self.ours(p) && self.marker_cable(p)));
                    let side = each(added).next().expect("a side");
                    vec![self.cable((0, side))?]
                }
                // Its end was there already.
                Node::Ports(_) => continue,
                Node::Free { .. } => segments(added)
                    .into_iter()
                    .map(|ends| self.cable(ends))
                    .collect::<Result<_, _>>()?,
                // A marker with nothing around it becomes what joins it.
                Node::Main {
                    index, sides: 0, ..
                } => {
                    let marker = prefabs.remove(index);
                    segments(added)
                        .into_iter()
                        .map(|ends| {
                            let mut cable = strip_ends(&marker);
                            cable.path = self.cable(ends)?.path;
                            Ok(cable)
                        })
                        .collect::<Result<_, String>>()?
                }
                // A branch off it: cables sharing an end with one there, straight on if it can.
                Node::Main { sides, .. } => each(added & !sides)
                    .map(|side| {
                        let shared = Some(opposite(side))
                            .filter(|back| sides & back != 0)
                            .or_else(|| each(sides).next())
                            .expect("a side");
                        self.cable((shared, side))
                    })
                    .collect::<Result<_, _>>()?,
            };
            if new.is_empty() {
                continue;
            }
            for cable in new {
                insert_prefab(&mut prefabs, cable.clone());
                laid.push((coord, cable));
            }
            transaction.set_tile(coord, prefabs);
        }
        Ok((transaction, laid))
    }
}
