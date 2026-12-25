use laravel::db::{self, Transaction};
use serde_json::Value;

#[derive(db::FromRow)]
struct ServiceRow {
    id: i64,
    swarm_settings: String,
}

/// `services.replicas` is the only replica count; a second one inside the Swarm mode used to win over it.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    let rows = tx
        .query("SELECT id, swarm_settings FROM services WHERE swarm_settings IS NOT NULL AND kind <> 'compose'")
        .select_as::<ServiceRow>()
        .await?;
    for ServiceRow { id, swarm_settings } in rows {
        let Ok(mut settings) = serde_json::from_str::<Value>(&swarm_settings) else {
            continue;
        };
        let Some(replicas) = settings
            .pointer_mut("/mode/Replicated")
            .and_then(Value::as_object_mut)
            .and_then(|replicated| replicated.remove("Replicas"))
            .and_then(|replicas| replicas.as_i64())
            .and_then(|replicas| i32::try_from(replicas).ok())
        else {
            continue;
        };
        let settings = settings.to_string();
        db::query!("UPDATE services SET replicas = {replicas}, swarm_settings = {settings} WHERE id = {id}")
            .update()
            .await?;
    }

    // Every database already deployed with one replica, whatever this column said.
    tx.query("UPDATE services SET replicas = 1 WHERE kind = 'database' AND replicas > 1")
        .statement()
        .await?;

    Ok(())
}
