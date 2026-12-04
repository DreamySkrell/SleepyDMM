//! What routing pipes and cables share: the tiles a route may use, what is to be joined on them,
//! and the tree that joins it.
//!
//! Each network must be taken in: through one of its open *ports*, or, if it has none, anywhere on
//! it (a *main*). The tree is grown greedily, always to whatever is cheapest to reach, so it is
//! short but not provably the shortest.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap};

use sleepydmm_env::{TurfCost, is_subpath};
use sleepydmm_map::{AtomKind, Coord3, GridMap, Op, Prefab, Transaction, atom_kind};

use super::{Outcome, Problem, SIDES, Unresolved, opposite};

/// Something a route is to connect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub coord: Coord3,
    pub path: String,
    /// The pipe family it is to be connected by, as the config names it; for cables, the marker
    /// type of their colour.
    pub family: String,
    /// The open side to connect (1 north, 2 south, 4 east, 8 west); `None` for what can be joined
    /// from any side: a network that can be joined anywhere, or an APC.
    pub side: Option<u8>,
}

impl Target {
    /// The tile in front of the open side, where the new pipe or cable has to arrive.
    pub fn front(&self) -> Option<Coord3> {
        self.side.map(|side| step(self.coord, side))
    }
}

/// What a run with routing would do.
#[derive(Debug, Default)]
pub struct Plan {
    /// The markers' replacements and the routes, as one edit.
    pub outcome: Outcome,
    /// What is to be connected.
    pub targets: Vec<Target>,
    /// The pipes or cables the routes add or reshape, with their tiles.
    pub pieces: Vec<(Coord3, Prefab)>,
    /// What the pipes or cables in scope have in common, if they all do: the variant of the pipes,
    /// or the marker type of the cables' colour.
    pub found: Option<String>,
    /// There may be something to route, but the options must say with what.
    pub needs_choice: bool,
}

/// The map as the edit made so far leaves it, without copying it.
pub(super) struct Work<'a> {
    map: &'a GridMap,
    changed: BTreeMap<Coord3, Vec<Prefab>>,
}

impl<'a> Work<'a> {
    pub(super) fn new(map: &'a GridMap) -> Work<'a> {
        Work {
            map,
            changed: BTreeMap::new(),
        }
    }

    pub(super) fn tile(&self, coord: Coord3) -> Option<&[Prefab]> {
        match self.changed.get(&coord) {
            Some(prefabs) => Some(prefabs),
            None => self.map.grid().get(coord).map(|tile| &tile.prefabs[..]),
        }
    }

    pub(super) fn apply(&mut self, transaction: &Transaction) {
        for op in &transaction.ops {
            if let Op::SetTile { coord, prefabs } = op {
                self.changed.insert(*coord, prefabs.clone());
            }
        }
    }
}

pub(super) fn unresolved(target: &Target, problem: Problem) -> Unresolved {
    Unresolved {
        coord: target.coord,
        path: target.path.clone(),
        problem,
    }
}

/// What a tile is to a route.
#[derive(Debug, Clone)]
pub(super) enum Node {
    /// A new pipe or cable can go here.
    Free { wall: bool, cost: u32 },
    /// A pipe or cable of a network that can be joined anywhere, open on `sides` already.
    Main {
        network: usize,
        index: usize,
        sides: u8,
    },
    /// Holds open ports: entered and left through them only.
    Ports(Vec<usize>),
}

/// Something to be connected through one of some sides.
pub(super) struct Port {
    pub(super) coord: Coord3,
    /// An open end has one side; an APC takes any one of several.
    pub(super) sides: u8,
    pub(super) network: usize,
}

/// Something the tree has to take in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Item {
    Port(usize),
    Main(usize),
}

/// One kind's part of the selection: where it can go, and what it is to join.
#[derive(Default)]
pub(super) struct Net {
    /// Tiles a route may use.
    pub(super) nodes: BTreeMap<Coord3, Node>,
    /// Sides of tiles that no route may cross.
    pub(super) blocked: BTreeMap<Coord3, u8>,
    pub(super) ports: Vec<Port>,
    /// Networks that can be joined anywhere.
    pub(super) mains: BTreeSet<usize>,
    pub(super) targets: Vec<Target>,
    /// The item each target stands for.
    pub(super) items: Vec<Item>,
    pub(super) hidden: usize,
}

/// The tree a route lays.
#[derive(Default)]
pub(super) struct Tree {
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

/// A tile without anything of the kind being routed on it: what laying there costs, by its turf,
/// and whether it holds something to `avoid`.
pub(super) fn ground(prefabs: &[Prefab], cost: u32, costs: &[TurfCost], avoid: &[String]) -> Node {
    let wall = prefabs
        .iter()
        .any(|p| avoid.iter().any(|t| is_subpath(&p.path, t)));
    let cost = prefabs
        .iter()
        .find(|p| atom_kind(&p.path) == AtomKind::Turf)
        .and_then(|turf| {
            costs
                .iter()
                .find(|c| c.types.iter().any(|t| is_subpath(&turf.path, t)))
        })
        .map_or(cost, |c| c.cost);
    Node::Free { wall, cost }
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

pub(super) fn step(coord: Coord3, side: u8) -> Coord3 {
    let (_, dx, dy) = SIDES
        .into_iter()
        .find(|(s, ..)| *s == side)
        .expect("a cardinal side");
    Coord3::new(coord.x + dx, coord.y + dy, coord.z)
}

impl Tree {
    /// The sides each tile of the tree is joined on.
    pub(super) fn sides(&self) -> BTreeMap<Coord3, u8> {
        let mut sides: BTreeMap<Coord3, u8> = BTreeMap::new();
        for &(a, b) in &self.edges {
            for (from, to) in [(a, b), (b, a)] {
                *sides.entry(from).or_default() |= side_towards(from, to);
            }
        }
        sides
    }
}

/// The side of `from` that its neighbour `to` is on.
fn side_towards(from: Coord3, to: Coord3) -> u8 {
    SIDES
        .into_iter()
        .map(|(side, ..)| side)
        .find(|&side| step(from, side) == to)
        .expect("neighbouring tiles")
}

impl Net {
    /// Adds a port as something to connect.
    pub(super) fn add_port(&mut self, port: Port, path: String, family: &str) {
        let index = self.ports.len();
        match self.nodes.get_mut(&port.coord) {
            Some(Node::Ports(ports)) => ports.push(index),
            _ => {
                self.nodes.insert(port.coord, Node::Ports(vec![index]));
            }
        }
        self.targets.push(Target {
            coord: port.coord,
            path,
            family: family.to_owned(),
            side: (port.sides.count_ones() == 1).then_some(port.sides),
        });
        self.items.push(Item::Port(index));
        self.ports.push(port);
    }

    /// Makes the networks of the [`Node::Main`]s things to connect.
    pub(super) fn add_mains(&mut self, path: impl Fn(Coord3, usize) -> String, family: &str) {
        for (coord, node) in &self.nodes {
            if let Node::Main { network, index, .. } = *node
                && self.mains.insert(network)
            {
                self.targets.push(Target {
                    coord: *coord,
                    path: path(*coord, index),
                    family: family.to_owned(),
                    side: None,
                });
                self.items.push(Item::Main(network));
            }
        }
    }

    /// Drops the targets if nothing asks for a route: mains alone are nothing to do, unless one
    /// of them is a marker with nothing around it, as `is_marker` tells of its atom.
    pub(super) fn drop_idle(&mut self, is_marker: impl Fn(Coord3, usize) -> bool) {
        if !self.ports.is_empty() {
            return;
        }
        let lone = self.nodes.iter().any(|(coord, node)| {
            matches!(*node, Node::Main { index, sides: 0, .. } if is_marker(*coord, index))
        });
        if self.mains.len() < 2 || !lone {
            self.targets.clear();
        }
    }

    /// The tree that joins the targets, if there is anything to lay; adds the targets to the plan
    /// and what can't be connected to the outcome.
    pub(super) fn solve(&self, plan: &mut Plan, outcome: &mut Outcome) -> Option<Tree> {
        outcome.hidden += self.hidden;
        if self.targets.is_empty() {
            return None;
        }
        plan.targets.extend(self.targets.iter().cloned());
        if self.items() < 2 {
            outcome.unresolved.extend(
                self.targets
                    .iter()
                    .map(|t| unresolved(t, Problem::Unconnected)),
            );
            return None;
        }
        let tree = self.best_tree();
        outcome.unresolved.extend(
            tree.unreached
                .iter()
                .map(|&item| unresolved(self.target_of(item), Problem::Unroutable)),
        );
        (!tree.edges.is_empty()).then_some(tree)
    }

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
            .find(|&p| self.ports[p].sides & side_towards(from, to) != 0)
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
        // A route to take only if there is no other: see `dead_end`.
        let mut last_resort = None;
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
                    if !self.dead_end(&path, left, joined, new) {
                        return Some((path, cost));
                    }
                    last_resort.get_or_insert((path, cost));
                    continue;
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
                let blocked = |at, side| self.blocked.get(&at).is_some_and(|b| b & side != 0);
                if blocked(coord, side) || blocked(next, opposite(side)) {
                    continue;
                }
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
        last_resort
    }

    /// True if taking this route would leave a tree that nothing more can join, though there is
    /// more to take in: a step from one port straight to another, with nothing else to grow from.
    /// APCs side by side would do that.
    fn dead_end(
        &self,
        path: &[Coord3],
        left: &[Item],
        joined: &BTreeSet<usize>,
        new: &BTreeSet<Coord3>,
    ) -> bool {
        let &[a, b] = path else {
            return false;
        };
        let (Some(a), Some(b)) = (self.port_towards(a, b), self.port_towards(b, a)) else {
            return false;
        };
        let networks = [self.ports[a].network, self.ports[b].network];
        let within = |network: &usize| joined.contains(network) || networks.contains(network);
        let mut rest = left
            .iter()
            .filter(|&&item| item != Item::Port(a) && item != Item::Port(b))
            .peekable();
        rest.peek().is_some()
            && new.is_empty()
            && !self.mains.iter().any(within)
            && !rest.any(|&item| matches!(item, Item::Port(p) if within(&self.ports[p].network)))
    }
}
