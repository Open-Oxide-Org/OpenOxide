use laravel::event::Event;

/// A phone claimed or spent a pairing code, or its owner answered it.
#[derive(Event)]
#[event(broadcast(name = "pairing.changed", private = "user.{user_id}", immediately))]
pub struct PairingChanged {
    pub user_id: u64,
    pub id: u64,
}
