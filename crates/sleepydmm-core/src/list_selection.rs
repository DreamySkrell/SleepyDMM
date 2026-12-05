//! Selecting several entries of a list, with clicks as in Explorer.

/// How a click on an entry selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListClick {
    /// A plain click: only this entry.
    Only,
    /// Ctrl: this entry in or out.
    Toggle,
    /// Shift: everything from the entry last clicked without Shift to this one.
    Range,
}

/// The selected entries, kept by value, so they stay selected while the list is filtered.
#[derive(Debug, Clone)]
pub struct ListSelection<T> {
    selected: Vec<T>,
    /// Where a range starts.
    anchor: Option<T>,
}

impl<T> Default for ListSelection<T> {
    fn default() -> ListSelection<T> {
        ListSelection {
            selected: Vec::new(),
            anchor: None,
        }
    }
}

impl<T: Clone + PartialEq> ListSelection<T> {
    /// A click on `list[index]`, `list` being what is on show. Out of range does nothing.
    pub fn click(&mut self, list: &[T], index: usize, how: ListClick) {
        let Some(item) = list.get(index) else {
            return;
        };
        match how {
            ListClick::Only => {
                self.selected = vec![item.clone()];
                self.anchor = Some(item.clone());
            }
            ListClick::Toggle => {
                match self.selected.iter().position(|other| other == item) {
                    Some(at) => {
                        self.selected.remove(at);
                    }
                    None => self.selected.push(item.clone()),
                }
                self.anchor = Some(item.clone());
            }
            ListClick::Range => {
                let anchor = self.anchor.as_ref();
                let from = anchor.and_then(|anchor| list.iter().position(|other| other == anchor));
                match from {
                    Some(from) => self.selected = list[from.min(index)..=from.max(index)].to_vec(),
                    // Nothing to start from on this list: as a plain click.
                    None => self.click(list, index, ListClick::Only),
                }
            }
        }
    }

    pub fn contains(&self, item: &T) -> bool {
        self.selected.contains(item)
    }

    /// The selected entries, in the order they were selected.
    pub fn items(&self) -> &[T] {
        &self.selected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: [char; 5] = ['a', 'b', 'c', 'd', 'e'];

    #[test]
    fn clicks() {
        let mut selection = ListSelection::default();
        selection.click(&LIST, 1, ListClick::Only);
        selection.click(&LIST, 3, ListClick::Range);
        assert_eq!(selection.items(), ['b', 'c', 'd']);
        // The range still starts at the plain click, and goes either way.
        selection.click(&LIST, 0, ListClick::Range);
        assert_eq!(selection.items(), ['a', 'b']);
        selection.click(&LIST, 4, ListClick::Toggle);
        selection.click(&LIST, 0, ListClick::Toggle);
        assert_eq!(selection.items(), ['b', 'e']);
        selection.click(&LIST, 2, ListClick::Only);
        assert_eq!(selection.items(), ['c']);
        selection.click(&LIST, 9, ListClick::Only);
        assert_eq!(selection.items(), ['c']);
    }

    #[test]
    fn a_range_needs_its_start_on_show() {
        let mut selection = ListSelection::default();
        selection.click(&LIST, 2, ListClick::Range);
        assert_eq!(selection.items(), ['c']);
        selection.click(&['d', 'e'], 1, ListClick::Range);
        assert_eq!(selection.items(), ['e']);
    }
}
