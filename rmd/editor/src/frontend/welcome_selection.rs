use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub(crate) struct MapSelection {
    codebase: Option<PathBuf>,
    paths: Vec<PathBuf>,
    // last map that was plain-toggled, the fixed end of a shift range
    anchor: Option<PathBuf>,
}

impl MapSelection {
    /// A selection from another codebase would open the wrong maps, so drop it
    pub(crate) fn follow_codebase(&mut self, codebase: Option<&Path>) {
        if self.codebase.as_deref() != codebase {
            self.clear();
            self.codebase = codebase.map(Path::to_path_buf);
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    pub(crate) fn contains(&self, path: &Path) -> bool {
        self.paths.iter().any(|selected| selected == path)
    }

    pub(crate) fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    pub(crate) fn clear(&mut self) {
        self.paths.clear();
        self.anchor = None;
    }

    pub(crate) fn toggle(&mut self, path: &Path) {
        match self.paths.iter().position(|selected| selected == path) {
            Some(index) => {
                self.paths.remove(index);
            },
            None => self.paths.push(path.to_path_buf()),
        }

        self.anchor = Some(path.to_path_buf());
    }

    /// Selects everything between the anchor and `path` in `list`, the order the user sees
    pub(crate) fn extend_to(&mut self, list: &[&Path], path: &Path) {
        let anchor = self
            .anchor
            .as_deref()
            .and_then(|anchor| list.iter().position(|&candidate| candidate == anchor));
        let target = list.iter().position(|&candidate| candidate == path);
        let (Some(anchor), Some(target)) = (anchor, target) else {
            self.toggle(path);
            return;
        };

        let range = anchor.min(target)..=anchor.max(target);
        self.add_all(&list[range]);
    }

    pub(crate) fn select_all(&mut self, list: &[&Path]) {
        self.add_all(list);
    }

    fn add_all(&mut self, list: &[&Path]) {
        for &path in list {
            if !self.contains(path) {
                self.paths.push(path.to_path_buf());
            }
        }
    }
}
