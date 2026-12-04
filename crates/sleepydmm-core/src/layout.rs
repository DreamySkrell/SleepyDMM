//! How the panes are arranged: a few fixed layouts, with borders that can be moved.
//!
//! Areas are fractions of the whole space, x to the right and y downwards. Panes are numbered as
//! each layout lists its areas.

/// An arrangement of panes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PaneLayout {
    /// One pane.
    #[default]
    Single,
    /// Left, right.
    SideBySide,
    /// Top, bottom.
    Stacked,
    /// Left, then the right side's top and bottom.
    OneAndTwo,
    /// The left side's top and bottom, then right.
    TwoAndOne,
    /// Top left, top right, bottom left, bottom right.
    Grid,
}

/// Where the borders are: the vertical one's x and the horizontal one's y. Layouts without one
/// ignore it, and a layout with a border across only one side uses y there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Splits {
    pub x: f32,
    pub y: f32,
}

impl Default for Splits {
    fn default() -> Splits {
        Splits { x: 0.5, y: 0.5 }
    }
}

impl Splits {
    /// The borders moved as little as it takes to keep them at least `min` (also a fraction, per
    /// axis) from the edges. Where there isn't room for that on both sides, in the middle.
    pub fn clamped(self, min: Splits) -> Splits {
        let clamp = |at: f32, min: f32| {
            if min < 0.5 {
                at.clamp(min, 1.0 - min)
            } else {
                0.5
            }
        };
        Splits {
            x: clamp(self.x, min.x),
            y: clamp(self.y, min.y),
        }
    }
}

/// A pane's place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Area {
    const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Area {
        Area {
            left,
            top,
            right,
            bottom,
        }
    }

    fn overlap(self, other: Area) -> f32 {
        let width = self.right.min(other.right) - self.left.max(other.left);
        let height = self.bottom.min(other.bottom) - self.top.max(other.top);
        width.max(0.0) * height.max(0.0)
    }
}

/// Which way a border runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// Top to bottom; dragging it changes [`Splits::x`].
    Vertical,
    /// Left to right; dragging it changes [`Splits::y`].
    Horizontal,
}

/// A border between panes, which can be dragged.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Border {
    pub axis: Axis,
    /// Its x if vertical, else its y.
    pub at: f32,
    /// Where it starts and ends along the other axis.
    pub from: f32,
    pub to: f32,
}

impl PaneLayout {
    pub const ALL: [PaneLayout; 6] = [
        PaneLayout::Single,
        PaneLayout::SideBySide,
        PaneLayout::Stacked,
        PaneLayout::OneAndTwo,
        PaneLayout::TwoAndOne,
        PaneLayout::Grid,
    ];

    /// What menus call it.
    pub fn name(self) -> &'static str {
        match self {
            PaneLayout::Single => "Single",
            PaneLayout::SideBySide => "Side by Side",
            PaneLayout::Stacked => "Stacked",
            PaneLayout::OneAndTwo => "One Left, Two Right",
            PaneLayout::TwoAndOne => "Two Left, One Right",
            PaneLayout::Grid => "Grid",
        }
    }

    /// What saved settings call it.
    pub fn id(self) -> &'static str {
        match self {
            PaneLayout::Single => "single",
            PaneLayout::SideBySide => "side-by-side",
            PaneLayout::Stacked => "stacked",
            PaneLayout::OneAndTwo => "one-and-two",
            PaneLayout::TwoAndOne => "two-and-one",
            PaneLayout::Grid => "grid",
        }
    }

    pub fn from_id(id: &str) -> Option<PaneLayout> {
        PaneLayout::ALL.into_iter().find(|layout| layout.id() == id)
    }

    /// How many panes it has.
    pub fn panes(self) -> usize {
        self.areas(Splits::default()).len()
    }

    /// The pane that is the main one when the layout is picked: the big one where there is one,
    /// else the first.
    pub fn main_pane(self) -> usize {
        match self {
            PaneLayout::TwoAndOne => 2,
            _ => 0,
        }
    }

    /// The layout left when `pane` is closed, a neighbour taking the room. `None` for the only
    /// pane, and for one that isn't there.
    pub fn without(self, pane: usize) -> Option<PaneLayout> {
        use PaneLayout::*;
        if pane >= self.panes() {
            return None;
        }
        Some(match self {
            Single => return None,
            SideBySide | Stacked => Single,
            // Closing the big pane leaves the other two, one above the other.
            OneAndTwo if pane == 0 => Stacked,
            TwoAndOne if pane == 2 => Stacked,
            OneAndTwo | TwoAndOne => SideBySide,
            // The panes of the closed one's column become one.
            Grid if pane.is_multiple_of(2) => OneAndTwo,
            Grid => TwoAndOne,
        })
    }

    /// Each pane's place, in pane order.
    pub fn areas(self, splits: Splits) -> Vec<Area> {
        let Splits { x, y } = splits;
        let area = Area::new;
        match self {
            PaneLayout::Single => vec![area(0.0, 0.0, 1.0, 1.0)],
            PaneLayout::SideBySide => vec![area(0.0, 0.0, x, 1.0), area(x, 0.0, 1.0, 1.0)],
            PaneLayout::Stacked => vec![area(0.0, 0.0, 1.0, y), area(0.0, y, 1.0, 1.0)],
            PaneLayout::OneAndTwo => vec![
                area(0.0, 0.0, x, 1.0),
                area(x, 0.0, 1.0, y),
                area(x, y, 1.0, 1.0),
            ],
            PaneLayout::TwoAndOne => vec![
                area(0.0, 0.0, x, y),
                area(0.0, y, x, 1.0),
                area(x, 0.0, 1.0, 1.0),
            ],
            PaneLayout::Grid => vec![
                area(0.0, 0.0, x, y),
                area(x, 0.0, 1.0, y),
                area(0.0, y, x, 1.0),
                area(x, y, 1.0, 1.0),
            ],
        }
    }

    /// The borders that can be dragged.
    pub fn borders(self, splits: Splits) -> Vec<Border> {
        let Splits { x, y } = splits;
        let vertical = Border {
            axis: Axis::Vertical,
            at: x,
            from: 0.0,
            to: 1.0,
        };
        let horizontal = |from, to| Border {
            axis: Axis::Horizontal,
            at: y,
            from,
            to,
        };
        match self {
            PaneLayout::Single => vec![],
            PaneLayout::SideBySide => vec![vertical],
            PaneLayout::Stacked => vec![horizontal(0.0, 1.0)],
            PaneLayout::OneAndTwo => vec![vertical, horizontal(x, 1.0)],
            PaneLayout::TwoAndOne => vec![vertical, horizontal(0.0, x)],
            PaneLayout::Grid => vec![vertical, horizontal(0.0, 1.0)],
        }
    }

    /// Where each pane's tabs go when this layout becomes `to`: for each pane here, a pane there.
    ///
    /// As few panes as possible are merged; among the ways to do that, tabs end up as near to
    /// where they were on screen as they can, and then in the earliest panes.
    pub fn moves_to(self, to: PaneLayout) -> Vec<usize> {
        let from = self.areas(Splits::default());
        let to = to.areas(Splits::default());
        // Few enough panes to try every way.
        let ways = to.len().pow(from.len() as u32);
        let mut best: Option<(usize, f32, Vec<usize>)> = None;
        for way in 0..ways {
            // The digits of `way`, first pane first, so earlier ways use earlier panes.
            let moves: Vec<usize> = (0..from.len())
                .map(|pane| way / to.len().pow((from.len() - 1 - pane) as u32) % to.len())
                .collect();
            let used = (0..to.len()).filter(|pane| moves.contains(pane)).count();
            let overlap: f32 = from
                .iter()
                .zip(&moves)
                .map(|(area, &pane)| area.overlap(to[pane]))
                .sum();
            let better = best
                .as_ref()
                .is_none_or(|(u, o, _)| used > *u || (used == *u && overlap > *o + 1e-6));
            if better {
                best = Some((used, overlap, moves));
            }
        }
        best.expect("every layout has a pane").2
    }
}

#[cfg(test)]
mod tests {
    use super::PaneLayout::*;
    use super::*;

    #[test]
    fn areas_cover_the_space_without_overlapping() {
        let splits = Splits { x: 0.7, y: 0.2 };
        for layout in PaneLayout::ALL {
            let areas = layout.areas(splits);
            assert_eq!(areas.len(), layout.panes());
            let whole = Area::new(0.0, 0.0, 1.0, 1.0);
            let covered: f32 = areas.iter().map(|a| a.overlap(whole)).sum();
            assert!((covered - 1.0).abs() < 1e-6, "{layout:?}");
            for (i, a) in areas.iter().enumerate() {
                for b in &areas[i + 1..] {
                    assert_eq!(a.overlap(*b), 0.0, "{layout:?}");
                }
            }
            assert_eq!(PaneLayout::from_id(layout.id()), Some(layout));
        }
    }

    #[test]
    fn borders_stay_clear_of_the_edges() {
        let min = Splits { x: 0.2, y: 0.6 };
        let splits = Splits { x: 0.95, y: 0.9 }.clamped(min);
        assert_eq!(splits, Splits { x: 0.8, y: 0.5 });
        let splits = Splits { x: 0.3, y: 0.3 }.clamped(Splits { x: 0.2, y: 0.2 });
        assert_eq!(splits, Splits { x: 0.3, y: 0.3 });
    }

    #[test]
    fn closing_a_pane_leaves_a_smaller_layout() {
        assert_eq!(SideBySide.without(1), Some(Single));
        assert_eq!(Stacked.without(0), Some(Single));
        assert_eq!(OneAndTwo.without(2), Some(SideBySide));
        assert_eq!(OneAndTwo.without(0), Some(Stacked));
        assert_eq!(TwoAndOne.without(0), Some(SideBySide));
        assert_eq!(TwoAndOne.without(2), Some(Stacked));
        assert_eq!(Grid.without(1), Some(TwoAndOne));
        assert_eq!(Grid.without(2), Some(OneAndTwo));
        assert_eq!(Grid.without(3), Some(TwoAndOne));
        assert_eq!(Single.without(0), None);
        for layout in PaneLayout::ALL {
            assert_eq!(layout.without(layout.panes()), None);
            for pane in 0..layout.panes() {
                let Some(smaller) = layout.without(pane) else {
                    continue;
                };
                assert_eq!(smaller.panes(), layout.panes() - 1);
                // Only the closed pane is merged into another.
                let moves = layout.moves_to(smaller);
                let shared = moves.iter().filter(|&&to| to == moves[pane]).count();
                assert_eq!(shared, 2, "{layout:?} without {pane}");
            }
        }
    }

    #[test]
    fn tabs_move_to_the_nearest_pane_without_needless_merging() {
        assert_eq!(Single.moves_to(SideBySide), [0]);
        // The map on show gets the big pane.
        assert_eq!(Single.moves_to(TwoAndOne), [2]);
        assert_eq!(Single.moves_to(OneAndTwo), [0]);
        assert_eq!(SideBySide.moves_to(Single), [0, 0]);
        assert_eq!(SideBySide.moves_to(Stacked), [0, 1]);
        assert_eq!(Stacked.moves_to(SideBySide), [0, 1]);
        assert_eq!(SideBySide.moves_to(OneAndTwo), [0, 1]);
        assert_eq!(SideBySide.moves_to(Grid), [0, 1]);
        assert_eq!(Stacked.moves_to(Grid), [0, 2]);
        assert_eq!(Grid.moves_to(SideBySide), [0, 1, 0, 1]);
        assert_eq!(Grid.moves_to(Stacked), [0, 0, 1, 1]);
        assert_eq!(Grid.moves_to(OneAndTwo), [0, 1, 0, 2]);
        assert_eq!(Grid.moves_to(TwoAndOne), [0, 2, 1, 2]);
        assert_eq!(OneAndTwo.moves_to(SideBySide), [0, 1, 1]);
        assert_eq!(TwoAndOne.moves_to(SideBySide), [0, 0, 1]);
        for from in PaneLayout::ALL {
            assert_eq!(from.moves_to(from), (0..from.panes()).collect::<Vec<_>>());
        }
    }
}
