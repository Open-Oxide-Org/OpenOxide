use crate::services::log_files::ChunkAt;

/// `?before=` reads what precedes a byte (not past `after`), `?from=` what followed it, and
/// neither one the tail.
#[laravel::query]
pub struct LogChunkQuery {
    pub before: Option<u64>,
    pub after: Option<u64>,
    pub from: Option<u64>,
}

impl LogChunkQuery {
    pub fn at(&self) -> ChunkAt {
        match (self.before, self.from) {
            (Some(before), _) => ChunkAt::Before {
                before,
                after: self.after.unwrap_or(0),
            },
            (None, Some(from)) => ChunkAt::From(from),
            (None, None) => ChunkAt::Tail,
        }
    }
}
