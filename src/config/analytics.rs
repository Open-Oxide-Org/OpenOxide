use laravel::config::Section;

#[derive(Clone, Section)]
pub struct Analytics {
    /// Overrides the access log locations read on every server.
    #[env("OPENOXIDE_ACCESS_LOG_PATH")]
    pub access_log_path: Option<String>,

    /// Your own GeoLite2 or DB-IP `.mmdb` on the panel host, instead of the downloaded one.
    #[env("OPENOXIDE_GEOIP_DB")]
    pub geoip_db: Option<String>,

    /// Keeps DB-IP's free country database in storage, used when requests carry no `CF-IPCountry`.
    #[env("OPENOXIDE_GEOIP_DOWNLOAD", default = true)]
    pub geoip_download: bool,

    /// `0` keeps analytics forever.
    #[env("OPENOXIDE_ANALYTICS_RETENTION_DAYS", default = 31)]
    pub retention_days: u32,
}
