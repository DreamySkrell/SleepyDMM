//! Routing: lays new pipes joining the vents, scrubbers and loose pipe ends of the selection, one
//! network per family.
//!
//! Autopipe runs first, so the markers the mapper placed are pipes by the time routes are sought.
//! A family's *ports* are the open sides of its devices and pipes; each must be connected through
//! that very side. A network with no open port (an unbroken main, or a marker with nothing around
//! it) can be joined anywhere, turning the pipe there into a manifold. The tree joining them is
//! grown greedily, always to whatever is cheapest to reach, so it is short but not provably the
//! shortest. Pipes are never taken away, devices never moved or turned.
//!
//! Each new pipe's shape comes from the route, not from its neighbours: two branches that run side
//! by side stay apart.

use std::cmp::Reverse;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap};

use sleepydmm_env::{Autopipe, Environment, Route, is_subpath};
use sleepydmm_map::{AtomKind, Coord3, GridMap, Op, Prefab, Transaction, atom_kind, insert_prefab};

use super::pipes::{self, Pipe, PipeSkip};
use super::{Outcome, Problem, SIDES, Scope, Unresolved, opposite};
use crate::selection::Selection;

/// What routing is run with, besides the scope.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteOptions {
    /// The variant (hidden, visible) of new pipes where it can't be told: if the pipes in scope
    /// all have one variant, that one is laid.
    pub variant: Option<String>,
}

/// Something a route is to connect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub coord: Coord3,
    pub path: String,
    /// The family it is to be connected by, as the config names it.
    pub family: String,
    /// The open side to connect (1 north, 2 south, 4 east, 8 west); `None` for a network that can
    /// be joined anywhere.
    pub side: Option<u8>,
}

impl Target {
    /// The tile in front of the open side, where the new pipe has to arrive.
    pub fn front(&self) -> Option<Coord3> {
        self.side.map(|side| step(self.coord, side))
    }
}

/// What a run with routing would do.
#[derive(Debug, Default)]
pub struct Plan {
    /// Autopipe's replacements and the routes, as one edit.
    pub outcome: Outcome,
    /// What is to be connected.
    pub targets: Vec<Target>,
    /// The pipes the routes add or reshape, with their tiles.
    pub pipes: Vec<(Coord3, Prefab)>,
    /// The variant the pipes in scope have, if they all have the same one.
    pub found_variant: Option<String>,
    /// There is something to route, but no variant: [`RouteOptions::variant`] must say.
    pub needs_variant: bool,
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
    plan.found_variant = found_variant(map, config, tiles, &families);
    let variant = plan.found_variant.clone().or(options.variant.clone());

    let mut work = Work {
        map,
        changed: BTreeMap::new(),
    };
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
        outcome.hidden += net.hidden;
        if net.targets.is_empty() {
            continue;
        }
        plan.targets.extend(net.targets.iter().cloned());
        if net.items() < 2 {
            outcome.unresolved.extend(
                net.targets
                    .iter()
                    .map(|t| unresolved(t, Problem::Unconnected)),
            );
            continue;
        }
        let tree = net.best_tree();
        outcome.unresolved.extend(
            tree.unreached
                .iter()
                .map(|&item| unresolved(net.target_of(item), Problem::Unroutable)),
        );
        if tree.edges.is_empty() {
            continue;
        }
        let Some(variant) = &variant else {
            plan.needs_variant = true;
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
            plan.pipes.push((coord, prefab));
        }
    }
    plan.outcome = outcome;
    plan
}

/// The map as the edit made so far leaves it, without copying it.
struct Work<'a> {
    map: &'a GridMap,
    changed: BTreeMap<Coord3, Vec<Prefab>>,
}

impl Work<'_> {
    fn tile(&self, coord: Coord3) -> Option<&[Prefab]> {
        match self.changed.get(&coord) {
            Some(prefabs) => Some(prefabs),
            None => self.map.grid().get(coord).map(|tile| &tile.prefabs[..]),
        }
    }

    fn apply(&mut self, transaction: &Transaction) {
        for op in &transaction.ops {
            if let Op::SetTile { coord, prefabs } = op {
                self.changed.insert(*coord, prefabs.clone());
            }
        }
    }
}

fn unresolved(target: &Target, problem: Problem) -> Unresolved {
    Unresolved {
        coord: target.coord,
        path: target.path.clone(),
        problem,
    }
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

/// What a tile is to a route.
#[derive(Debug, Clone)]
enum Node {
    /// A new pipe can go here.
    Free { wall: bool, cost: u32 },
    /// A pipe of a network that can be joined anywhere, open on `sides` already.
    Main {
        network: usize,
        index: usize,
        sides: u8,
    },
    /// Holds open ports: entered and left through them only.
    Ports(Vec<usize>),
}

/// An open side to be connected.
struct Port {
    coord: Coord3,
    side: u8,
    network: usize,
}

/// Something the tree has to take in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Item {
    Port(usize),
    Main(usize),
}

/// The family's part of the selection: where pipes can go, and what they are to join.
#[derive(Default)]
struct Net {
    /// Tiles a route may use.
    nodes: BTreeMap<Coord3, Node>,
    ports: Vec<Port>,
    /// Networks that can be joined anywhere.
    mains: BTreeSet<usize>,
    targets: Vec<Target>,
    /// The item each target stands for.
    items: Vec<Item>,
    hidden: usize,
}

/// The tree a route lays.
#[derive(Default)]
struct Tree {
    /// Pairs of neighbouring tiles to join.
    edges: Vec<(Coord3, Coord3)>,
    unreached: Vec<Item>,
    /// Walls crossed, cost and bends, to compare trees by.
    cost: Cost,
}

/// Compared in turn: walls are crossed only when there is no other way, and of equally cheap
/// routes the one with fewer bends is taken.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Cost {
    walls: u32,
    cost: u32,
    bends: u32,
}

/// Trees are grown from every item in turn, and the best kept, up to this many items and tiles;
/// beyond that, from the first only.
const SEEDS: usize = 16;
const SEEDED_TILES: usize = 2048;

/// Where a search is: a tile, and the side last stepped to (0 at the start of a route).
type State = (Coord3, u8);

/// How a search got to a state.
#[derive(Debug, Clone, Copy, Default)]
struct Reached {
    cost: Cost,
    previous: Option<State>,
    /// The port the route left by, if it started at one.
    from: Option<usize>,
}

fn step(coord: Coord3, side: u8) -> Coord3 {
    let (_, dx, dy) = SIDES
        .into_iter()
        .find(|(s, ..)| *s == side)
        .expect("a cardinal side");
    Coord3::new(coord.x + dx, coord.y + dy, coord.z)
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
                None => self.ground(prefabs),
            };
            net.nodes.insert(coord, node);
        }
        for (coord, node) in &net.nodes {
            if let Node::Main { network, index, .. } = *node
                && net.mains.insert(network)
            {
                net.targets.push(Target {
                    coord: *coord,
                    path: self
                        .prefab(Atom {
                            coord: *coord,
                            index,
                        })
                        .path
                        .clone(),
                    family: self.family.to_owned(),
                    side: None,
                });
                net.items.push(Item::Main(network));
            }
        }
        for (atom, side, _) in open {
            let port = net.ports.len();
            net.ports.push(Port {
                coord: atom.coord,
                side,
                network: networks[&(atom.coord, atom.index)],
            });
            match net.nodes.get_mut(&atom.coord) {
                Some(Node::Ports(ports)) => ports.push(port),
                _ => {
                    net.nodes.insert(atom.coord, Node::Ports(vec![port]));
                }
            }
            net.targets.push(Target {
                coord: atom.coord,
                path: self.prefab(atom).path.clone(),
                family: self.family.to_owned(),
                side: Some(side),
            });
            net.items.push(Item::Port(port));
        }
        // Mains alone are nothing to do: only open ports ask for pipes.
        if net.ports.is_empty() && net.mains.len() < 2 {
            net.targets.clear();
        } else if net.ports.is_empty() {
            // Unbroken mains stay apart; markers with nothing around them are joined.
            let lone = |network: &usize| {
                net.nodes.iter().any(|(coord, node)| {
                    matches!(node, Node::Main { network: n, index, sides: 0 }
                    if n == network
                        && pipes::is_marker(
                            self.config,
                            &self.prefab(Atom { coord: *coord, index: *index }).path,
                        ))
                })
            };
            if !net.mains.iter().any(lone) {
                net.targets.clear();
            }
        }
        net
    }

    /// A tile without anything of the family on it.
    fn ground(&self, prefabs: &[Prefab]) -> Node {
        let any = |types: &[String]| {
            prefabs
                .iter()
                .any(|p| types.iter().any(|t| is_subpath(&p.path, t)))
        };
        let cost = prefabs
            .iter()
            .find(|p| atom_kind(&p.path) == AtomKind::Turf)
            .and_then(|turf| {
                self.rules
                    .costs
                    .iter()
                    .find(|c| c.types.iter().any(|t| is_subpath(&turf.path, t)))
            })
            .map_or(self.rules.cost, |c| c.cost);
        Node::Free {
            wall: any(&self.rules.avoid),
            cost,
        }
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
        let mut sides: BTreeMap<Coord3, u8> = BTreeMap::new();
        for &(a, b) in &tree.edges {
            for (from, to) in [(a, b), (b, a)] {
                let side = SIDES
                    .into_iter()
                    .map(|(side, ..)| side)
                    .find(|&side| step(from, side) == to)
                    .expect("edges join neighbours");
                *sides.entry(from).or_default() |= side;
            }
        }
        let mut transaction = Transaction::new();
        let mut laid = Vec::new();
        for (coord, added) in sides {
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

impl Net {
    /// How many separate things there are to join: networks, whether by ports or anywhere.
    fn items(&self) -> usize {
        let networks: BTreeSet<usize> = self
            .ports
            .iter()
            .map(|port| port.network)
            .chain(self.mains.iter().copied())
            .collect();
        networks.len()
    }

    fn target_of(&self, item: Item) -> &Target {
        let at = self
            .items
            .iter()
            .position(|&i| i == item)
            .expect("every item has a target");
        &self.targets[at]
    }

    fn network(&self, item: Item) -> usize {
        match item {
            Item::Port(port) => self.ports[port].network,
            Item::Main(network) => network,
        }
    }

    fn best_tree(&self) -> Tree {
        let seeds = if self.items.len() <= SEEDS && self.nodes.len() <= SEEDED_TILES {
            self.items.len()
        } else {
            1
        };
        // Pipes make better seeds than devices on a tie: they come first.
        let mut order = self.items.clone();
        order.sort_by_key(|item| matches!(item, Item::Port(_)));
        (0..seeds)
            .map(|first| {
                let mut order = order.clone();
                order.rotate_left(first);
                self.grow(&order)
            })
            .min_by_key(|tree| (tree.unreached.len(), tree.cost))
            .unwrap_or_default()
    }

    /// Grows trees over the items, starting at the first, and again over whatever the earlier
    /// ones couldn't reach.
    fn grow(&self, order: &[Item]) -> Tree {
        let mut tree = Tree::default();
        let mut left: Vec<Item> = order.to_vec();
        while !left.is_empty() {
            let seed = left.remove(0);
            let mut joined = BTreeSet::from([self.network(seed)]);
            let mut new = BTreeSet::new();
            let mut grown = false;
            // A seeding port is still to be connected: it is where the first route starts.
            if let Item::Port(_) = seed {
                left.insert(0, seed);
            }
            while let Some((path, cost)) = self.nearest(&left, seed, &joined, &new) {
                grown = true;
                tree.cost.walls += cost.walls;
                tree.cost.cost += cost.cost;
                tree.cost.bends += cost.bends;
                for pair in path.windows(2) {
                    tree.edges.push((pair[0], pair[1]));
                    for &coord in pair {
                        match &self.nodes[&coord] {
                            Node::Free { .. } => {
                                new.insert(coord);
                            }
                            Node::Main { network, .. } => {
                                joined.insert(*network);
                                left.retain(|&i| i != Item::Main(*network));
                            }
                            Node::Ports(_) => {}
                        }
                    }
                    for (from, to) in [(pair[0], pair[1]), (pair[1], pair[0])] {
                        if let Some(port) = self.port_towards(from, to) {
                            joined.insert(self.ports[port].network);
                            left.retain(|&i| i != Item::Port(port));
                        }
                    }
                }
            }
            if !grown {
                left.retain(|&i| i != seed);
                tree.unreached.push(seed);
            }
        }
        tree
    }

    /// The port of `from` that faces `to`.
    fn port_towards(&self, from: Coord3, to: Coord3) -> Option<usize> {
        let Some(Node::Ports(ports)) = self.nodes.get(&from) else {
            return None;
        };
        ports
            .iter()
            .copied()
            .find(|&p| step(from, self.ports[p].side) == to)
    }

    /// The cheapest route from the tree to one of the items left (Dijkstra), as the tiles it runs
    /// through. The tree is the new pipes, the joined mains, and the ports of joined networks
    /// still to be connected; of the seed port's network at the start, that port only.
    fn nearest(
        &self,
        left: &[Item],
        seed: Item,
        joined: &BTreeSet<usize>,
        new: &BTreeSet<Coord3>,
    ) -> Option<(Vec<Coord3>, Cost)> {
        let start = new.is_empty()
            && match seed {
                Item::Port(_) => left.contains(&seed),
                Item::Main(_) => true,
            };
        let mut best: HashMap<State, Reached> = HashMap::new();
        let mut queue = BinaryHeap::new();
        let mut sources: Vec<Coord3> = new.iter().copied().collect();
        sources.extend(self.nodes.iter().filter_map(|(coord, node)| match node {
            Node::Main { network, .. } if joined.contains(network) => Some(*coord),
            _ => None,
        }));
        let open = |port: usize| {
            let item = Item::Port(port);
            if start && matches!(seed, Item::Port(_)) {
                item == seed
            } else {
                left.contains(&item) && joined.contains(&self.ports[port].network)
            }
        };
        sources.extend(
            (0..self.ports.len())
                .filter(|&p| open(p))
                .map(|p| self.ports[p].coord),
        );
        for coord in sources {
            let state = (coord, 0);
            best.insert(state, Reached::default());
            queue.push(Reverse((Cost::default(), coord, 0)));
        }
        while let Some(Reverse((cost, coord, heading))) = queue.pop() {
            let reached = best[&(coord, heading)];
            if reached.cost < cost {
                continue;
            }
            // Arrived at something left to take in?
            if let Some(previous) = reached.previous {
                let from = reached.from;
                let found = match &self.nodes[&coord] {
                    Node::Main { network, .. } => left.contains(&Item::Main(*network)),
                    // Not back into the port the route left by, nor, for the first route,
                    // into another end of the same network.
                    Node::Ports(_) => self.port_towards(coord, previous.0).is_some_and(|p| {
                        left.contains(&Item::Port(p))
                            && from != Some(p)
                            && !(start && self.ports[p].network == self.network(seed))
                    }),
                    Node::Free { .. } => false,
                };
                // Or did it leave a port that was waiting, and reach the tree?
                let into_tree = from.is_some_and(|p| left.contains(&Item::Port(p)))
                    && (new.contains(&coord)
                        || matches!(&self.nodes[&coord],
                            Node::Main { network, .. } if joined.contains(network)));
                if found || into_tree {
                    let mut path = vec![coord];
                    let mut state = (coord, heading);
                    while let Some(before) = best[&state].previous {
                        path.push(before.0);
                        state = before;
                    }
                    path.reverse();
                    return Some((path, cost));
                }
                // Only new pipes are run through.
                if !matches!(self.nodes[&coord], Node::Free { .. }) {
                    continue;
                }
            }
            for (side, ..) in SIDES {
                if matches!(self.nodes[&coord], Node::Ports(_))
                    && !self
                        .port_towards(coord, step(coord, side))
                        .is_some_and(&open)
                {
                    continue;
                }
                let next = step(coord, side);
                let Some(node) = self.nodes.get(&next) else {
                    continue;
                };
                if matches!(node, Node::Ports(_)) && self.port_towards(next, coord).is_none() {
                    continue;
                }
                let mut total = cost;
                if let Node::Free { wall, cost } = node
                    && !new.contains(&next)
                {
                    total.walls += u32::from(*wall);
                    total.cost += cost;
                }
                total.bends += u32::from(heading != 0 && heading != side);
                let state = (next, side);
                if best.get(&state).is_none_or(|old| total < old.cost) {
                    let from = match reached.previous {
                        Some(_) => reached.from,
                        None => self.port_towards(coord, next),
                    };
                    let previous = Some((coord, heading));
                    best.insert(
                        state,
                        Reached {
                            cost: total,
                            previous,
                            from,
                        },
                    );
                    queue.push(Reverse((total, next, side)));
                }
            }
        }
        None
    }
}
