/// `?refresh=1` asks the host again instead of answering from the cache.
#[laravel::query]
pub struct Reread {
    pub refresh: Option<u8>,
}

impl Reread {
    pub fn forced(&self) -> bool {
        self.refresh == Some(1)
    }
}
