use laravel::config::Section;

#[derive(Clone, Section)]
pub struct Outbound {
    /// Also refuse private and carrier-grade NAT addresses as targets of user-supplied URLs.
    /// Off by default, as self-hosted notification servers commonly live on a private network.
    #[env("OUTBOUND_BLOCK_PRIVATE_NETWORKS", default = false)]
    pub block_private_networks: bool,
}
