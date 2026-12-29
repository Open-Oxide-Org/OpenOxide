use laravel::config::Section;

#[derive(Clone, Section)]
pub struct PushRelay {
    /// Base URL of the push relay; without one no phone is notified.
    #[env("PUSH_RELAY_URL")]
    pub url: Option<String>,

    #[env("PUSH_RELAY_AUTH_TOKEN")]
    pub auth_token: Option<String>,
}
