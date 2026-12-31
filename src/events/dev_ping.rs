use laravel::event::Event;

/// The dev inspector's test broadcast.
#[derive(Event)]
#[event(broadcast(name = "dev.ping", private = "user.{user_id}", immediately))]
pub struct DevPing {
    pub(crate) user_id: u64,
}
