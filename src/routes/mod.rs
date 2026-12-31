pub mod api;
pub mod channels;
pub mod infrastructure;
pub mod integrations;
pub mod mcp;
pub mod projects;
pub mod settings;
pub mod web;

use laravel::http::middleware::Throttle;

// Per user. Each of these starts work on a remote host or calls out to a third party...
fn deploy_limit() -> Throttle {
    Throttle::per_minute(30).bucket("deploy")
}

fn setup_limit() -> Throttle {
    Throttle::per_minute(10).bucket("server-setup")
}

fn server_control_limit() -> Throttle {
    Throttle::per_minute(20).bucket("server-control")
}

fn reboot_limit() -> Throttle {
    Throttle::per_minute(3).bucket("server-reboot")
}

fn connection_test_limit() -> Throttle {
    Throttle::per_minute(30).bucket("connection-test")
}

fn git_listing_limit() -> Throttle {
    Throttle::per_minute(60).bucket("git-listing")
}

// Per user, ahead of the tighter per-token limit on calls that change something.
fn mcp_limit() -> Throttle {
    Throttle::per_minute(120).bucket("mcp")
}

// Per user: each attempt checks a password.
fn password_confirmation_limit() -> Throttle {
    Throttle::per_minute(5).bucket("password-confirmation")
}

// Per address: deliveries are unauthenticated until their signature is checked.
fn webhook_limit() -> Throttle {
    Throttle::per_minute(120).bucket("webhook")
}

// Per address for the unauthenticated exchange, per user for issuing.
fn pairing_limit() -> Throttle {
    Throttle::per_minute(10).bucket("pairing")
}

// Per address: a claiming phone asks every couple of seconds while its owner decides.
fn pairing_poll_limit() -> Throttle {
    Throttle::per_minute(90).bucket("pairing-poll")
}

// Per address: the join token is the only credential.
fn enrollment_limit() -> Throttle {
    Throttle::per_minute(10).bucket("agent-enrollment")
}

// Per address: whoever holds an invitation link creates an account without being signed in.
fn invitation_limit() -> Throttle {
    Throttle::per_minute(10).bucket("invitation")
}

// Per user: an invitation may be emailed, and an account's password is hashed.
fn new_member_limit() -> Throttle {
    Throttle::per_minute(30).bucket("new-member")
}

fn backup_limit() -> Throttle {
    Throttle::per_minute(10).bucket("backup")
}

fn backup_listing_limit() -> Throttle {
    Throttle::per_minute(30).bucket("backup-listing")
}

fn analytics_sync_limit() -> Throttle {
    Throttle::per_minute(20).bucket("analytics-sync")
}
