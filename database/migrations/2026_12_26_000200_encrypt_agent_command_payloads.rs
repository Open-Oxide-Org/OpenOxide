use laravel::crypt::encrypt_string;
use laravel::db::Transaction;

/// `agent_commands.payload` became an encrypted column; rows written before it hold plain JSON.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    let mut after = 0i64;
    loop {
        let rows: Vec<(i64, String)> = tx
            .query("SELECT id, payload FROM agent_commands WHERE id > $1 ORDER BY id LIMIT 200")
            .bind(after)
            .select_as()
            .await?;
        let Some((last, _)) = rows.last() else {
            return Ok(());
        };
        after = *last;
        // A plain payload is a JSON object; ciphertext is base64 and never starts with a brace.
        for (id, payload) in rows.into_iter().filter(|(_, payload)| payload.starts_with('{')) {
            tx.query("UPDATE agent_commands SET payload = $1 WHERE id = $2")
                .bind(encrypt_string(&payload)?)
                .bind(id)
                .statement()
                .await?;
        }
    }
}
