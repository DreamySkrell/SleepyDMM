use std::path::PathBuf;

/// Errors from loading or saving maps.
#[derive(Debug, thiserror::Error)]
pub enum MapError {
    #[error("failed to parse map {path}: {message}")]
    Parse { path: PathBuf, message: String },

    #[error("i/o error on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("map needs more than {max} distinct dictionary keys", max = crate::MAX_KEYS)]
    OutOfKeys,

    #[error("tile {0} has no prefabs, which a map file cannot store")]
    EmptyTile(dmm_tools::dmm::Coord3),
}

impl MapError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        MapError::Io {
            path: path.into(),
            source,
        }
    }
}
