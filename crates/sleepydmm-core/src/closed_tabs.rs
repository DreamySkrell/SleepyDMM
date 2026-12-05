//! The map tabs closed lately, to reopen the last one (Ctrl+Shift+T).

use std::path::{Path, PathBuf};

/// How many are remembered.
const KEPT: usize = 30;

/// A closed tab: its map's file and the pane it was in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedTab {
    pub path: PathBuf,
    pub pane: usize,
}

/// Closed tabs, the last one closed last.
#[derive(Debug, Clone, Default)]
pub struct ClosedTabs(Vec<ClosedTab>);

impl ClosedTabs {
    /// Remembers a closed tab. A map is remembered once for each pane it was closed in.
    pub fn push(&mut self, path: &Path, pane: usize) {
        let tab = ClosedTab {
            path: path.to_owned(),
            pane,
        };
        self.0.retain(|old| *old != tab);
        self.0.push(tab);
        if self.0.len() > KEPT {
            self.0.remove(0);
        }
    }

    /// Takes out the last tab closed that isn't open again; those that are get forgotten.
    pub fn pop(&mut self, is_open: impl Fn(&ClosedTab) -> bool) -> Option<ClosedTab> {
        std::iter::from_fn(|| self.0.pop()).find(|tab| !is_open(tab))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pop(tabs: &mut ClosedTabs) -> Option<(String, usize)> {
        tabs.pop(|_| false)
            .map(|tab| (tab.path.display().to_string(), tab.pane))
    }

    #[test]
    fn the_last_closed_comes_back_first() {
        let mut tabs = ClosedTabs::default();
        tabs.push(Path::new("a"), 0);
        tabs.push(Path::new("b"), 1);
        tabs.push(Path::new("a"), 0);
        assert_eq!(pop(&mut tabs), Some(("a".into(), 0)));
        assert_eq!(pop(&mut tabs), Some(("b".into(), 1)));
        assert_eq!(pop(&mut tabs), None);
    }

    #[test]
    fn tabs_open_again_are_skipped() {
        let mut tabs = ClosedTabs::default();
        tabs.push(Path::new("a"), 0);
        tabs.push(Path::new("b"), 0);
        let found = tabs.pop(|tab| tab.path == Path::new("b")).unwrap();
        assert_eq!(found.path, Path::new("a"));
        assert!(tabs.is_empty());
    }

    #[test]
    fn only_the_latest_are_kept() {
        let mut tabs = ClosedTabs::default();
        for i in 0..KEPT + 5 {
            tabs.push(Path::new(&i.to_string()), 0);
        }
        assert_eq!(std::iter::from_fn(|| pop(&mut tabs)).count(), KEPT);
    }
}
