use laravel::auth::RequirePassword;
use laravel::prelude::*;

use crate::http::handlers::{
    account_avatars, account_sessions, active_workspaces, api_tokens, invitation_accepts, invitation_renewals,
    invitation_sessions, notification_reads, notifications, pairing_approvals, pairing_denials, pairing_statuses,
    pairing_tokens, panel_backup_runs, panel_backups, panel_swarm, settings, system_update_channels,
    system_update_checks, system_updates, two_factor, two_factor_confirmations, two_factor_recovery_codes,
    workspace_accounts, workspace_invitations, workspace_members, workspace_photos, workspace_stars, workspaces,
};
use crate::routes::{backup_limit, new_member_limit, pairing_limit};

pub fn routes(route: &mut Router) {
    route.get("/settings", settings::index);
    route.get("/account", settings::index);
    route.get("/account/avatar", account_avatars::show);
    route.get("/settings/sessions", settings::sessions);
    route.get("/settings/tokens", settings::tokens);
    route.get("/settings/mcp", settings::mcp);
    route.get("/settings/members", settings::members);
    route.redirect("/settings/invitations", "/settings/members");
    route.get("/audit-logs", settings::audit_logs);
    route.patch("/settings/profile", settings::update_profile);
    route.patch("/settings/password", settings::update_password);
    route.middleware(RequirePassword::default()).group(|route| {
        route.get("/settings/two-factor", two_factor::show);
        route.post("/settings/two-factor", two_factor::store);
        route.delete("/settings/two-factor", two_factor::destroy);
        route.post("/settings/two-factor/confirm", two_factor_confirmations::store);
        route.post("/settings/two-factor/recovery-codes", two_factor_recovery_codes::store);
    });
    route.get("/settings/active-sessions", account_sessions::index);
    route.delete("/settings/active-sessions/{key}", account_sessions::destroy);
    route.delete("/settings/active-sessions", account_sessions::destroy_others);
    route.get("/settings/audit/export", settings::export_audit);
    route.get("/settings/panel-backup", panel_backups::show);
    route.put("/settings/panel-backup", panel_backups::update);
    route
        .post("/settings/panel-backup/runs", panel_backup_runs::store)
        .middleware(backup_limit());
    route.get("/settings/api-tokens", api_tokens::index);
    route.post("/settings/api-tokens", api_tokens::store);
    route.delete("/settings/api-tokens/{id}", api_tokens::destroy);
    route
        .post("/settings/pairing-tokens", pairing_tokens::store)
        .middleware(pairing_limit());
    route.get("/settings/pairing-tokens/{id}/status", pairing_statuses::show);
    route.post("/settings/pairing-tokens/{id}/approve", pairing_approvals::store);
    route.post("/settings/pairing-tokens/{id}/deny", pairing_denials::store);
    route.get("/settings/panel-swarm", panel_swarm::show);
    route.get("/system/updates", system_updates::index);
    route.post("/system/updates", system_updates::store);
    route.post("/system/update-checks", system_update_checks::store);
    route.put("/system/update-channel", system_update_channels::update);
    route.post("/workspaces", workspaces::store);
    route.patch("/workspaces/{id}", workspaces::update);
    route.delete("/workspaces/{id}", workspaces::destroy);
    route.get("/workspaces/{id}/photo", workspace_photos::show);
    route.post("/workspaces/{id}/photo", workspace_photos::store);
    route.delete("/workspaces/{id}/photo", workspace_photos::destroy);
    route.put("/workspaces/{id}/star", workspace_stars::update);
    route.put("/active-workspace", active_workspaces::update);
    route.patch("/workspace-members/{id}", workspace_members::update);
    route.delete("/workspace-members/{id}", workspace_members::destroy);
    route
        .post("/workspace-accounts", workspace_accounts::store)
        .middleware(new_member_limit());
    route
        .post("/workspace-invitations", workspace_invitations::store)
        .middleware(new_member_limit());
    route.delete("/workspace-invitations/{id}", workspace_invitations::destroy);
    route.post("/workspace-invitations/{id}/renewals", invitation_renewals::store);
    route.post("/invitations/{token}", invitation_accepts::store);
    route.delete("/invitations/{token}/session", invitation_sessions::destroy);
    route.get("/notifications", notifications::index);
    route.post("/notification-reads", notification_reads::store);
    route.patch("/notifications/{id}/read", notification_reads::update);
}
