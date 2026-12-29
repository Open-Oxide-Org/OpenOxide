use laravel::config::Section;
use laravel::time::ExactDuration;

#[derive(Clone, Section)]
pub struct Agent {
    /// Public panel URL hosts and the browser reach; falls back to `APP_URL`.
    #[env("OPENOXIDE_PUBLIC_URL")]
    pub public_url: Option<String>,

    /// Disk that stores published agent binaries.
    #[env("OPENOXIDE_AGENT_DISK", default = "local")]
    pub disk: String,

    #[env("OPENOXIDE_AGENT_CHANNEL", default = "stable")]
    pub channel: String,

    /// A connected agent that stays silent this long is marked unreachable.
    #[env("OPENOXIDE_AGENT_STALE_SECONDS", seconds, default = 45)]
    pub stale_after: ExactDuration,

    /// Heartbeats are written to `last_heartbeat_at` at most this often.
    #[env("OPENOXIDE_AGENT_HEARTBEAT_WRITE_SECONDS", seconds, default = 30)]
    pub heartbeat_write_every: ExactDuration,

    /// Time after a panel boot during which stale checks stay quiet so agents can reconnect.
    #[env("OPENOXIDE_AGENT_BOOT_GRACE_SECONDS", seconds, default = 60)]
    pub boot_grace: ExactDuration,

    /// How long `RecoverAgent` waits for the agent to dial back after an SSH restart.
    #[env("OPENOXIDE_AGENT_RECOVERY_WAIT_SECONDS", seconds, default = 45)]
    pub recovery_wait: ExactDuration,

    /// How long an agent must stay away before it is restarted or reinstalled over SSH.
    #[env("OPENOXIDE_AGENT_AUTO_HEAL_GRACE_SECONDS", seconds, default = 180)]
    pub auto_heal_grace: ExactDuration,

    /// Least time between two automatic repairs of one server.
    #[env("OPENOXIDE_AGENT_AUTO_HEAL_COOLDOWN_SECONDS", seconds, default = 1800)]
    pub auto_heal_cooldown: ExactDuration,

    /// `ip:port` of the UDP socket hosts dial. Off when empty.
    #[env("OPENOXIDE_IROH_BIND")]
    pub iroh_bind: Option<String>,

    /// The bind address of releases up to v0.1.24. A dashboard update keeps the old `.env` and
    /// Compose file, so without it an upgraded panel would stop listening.
    #[env("OPENOXIDE_TUNNEL_LISTEN")]
    pub legacy_tunnel_listen: Option<String>,

    /// `host:port` hosts are told to dial when it differs from the public host + listen port.
    #[env("OPENOXIDE_IROH_PUBLIC")]
    pub iroh_public: Option<String>,

    /// `default` (n0's public relays), `disabled` or an `https://` relay.
    #[env("OPENOXIDE_IROH_RELAY", default = "default")]
    pub iroh_relay: String,

    /// Holds the panel's private key; back it up, losing it means pairing every host again.
    #[env("OPENOXIDE_AGENT_IDENTITY_DIR", default = "storage/app/private/agent-identity")]
    pub identity_dir: String,

    /// Enables the browser terminal as a root shell on the host (`OPENOXIDE_ALLOW_SHELL=1`).
    #[env("OPENOXIDE_AGENT_ALLOW_SHELL", default = true)]
    pub allow_shell: bool,

    #[env("OPENOXIDE_METRICS_RETENTION_DAYS", default = 7)]
    pub metrics_retention_days: u32,

    /// How long finished agent commands are listed.
    #[env("OPENOXIDE_COMMAND_RETENTION_DAYS", default = 7)]
    pub command_retention_days: u32,
}

impl Agent {
    /// The `ip:port` to listen on for hosts, if any.
    pub fn listen_bind(&self) -> Option<&str> {
        [&self.iroh_bind, &self.legacy_tunnel_listen]
            .into_iter()
            .filter_map(|bind| bind.as_deref())
            .map(str::trim)
            .find(|bind| !bind.is_empty())
    }
}
