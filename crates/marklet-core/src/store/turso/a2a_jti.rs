use crate::store::db::params;

use super::rows::{query_optional, row_i64};
use super::TursoStore;

impl TursoStore {
    /// Atomically records `(iss, jti)` in `a2a_processed_jtis` using `INSERT OR IGNORE`.
    /// Returns `Ok(true)` if newly recorded, or `Ok(false)` if this `(iss, jti)` was already processed.
    pub async fn try_record_a2a_jti(
        &self,
        iss: &str,
        jti: &str,
        expires_at: i64,
    ) -> Result<bool, String> {
        let conn = self.conn.lock().await;
        let affected = conn
            .execute(
                "INSERT OR IGNORE INTO a2a_processed_jtis (iss, jti, expires_at) VALUES (?1, ?2, ?3)",
                params![iss, jti, expires_at],
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(affected > 0)
    }

    /// Returns `true` if `(iss, jti)` is already recorded in `a2a_processed_jtis`.
    pub async fn is_a2a_jti_processed(&self, iss: &str, jti: &str) -> Result<bool, String> {
        let conn = self.read_conn().await;
        let found = query_optional(
            &conn,
            "SELECT 1 FROM a2a_processed_jtis WHERE iss = ?1 AND jti = ?2",
            params![iss, jti],
            |row| row_i64(row, 0),
        )
        .await?;
        Ok(found.is_some())
    }

    /// Removes expired `a2a_processed_jtis` rows (`expires_at <= now_secs`).
    pub async fn prune_expired_a2a_jtis(&self, now_secs: i64) -> Result<u64, String> {
        let conn = self.conn.lock().await;
        conn.execute(
            "DELETE FROM a2a_processed_jtis WHERE expires_at <= ?1",
            params![now_secs],
        )
        .await
        .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a2a_processed_jtis_dedup_and_prune() {
        let store = TursoStore::open_in_memory().await.unwrap();

        assert!(store
            .try_record_a2a_jti("agent-alice", "jti-1", 2000)
            .await
            .unwrap());
        assert!(!store
            .try_record_a2a_jti("agent-alice", "jti-1", 2000)
            .await
            .unwrap());
        // Different issuer with same jti is allowed
        assert!(store
            .try_record_a2a_jti("agent-bob", "jti-1", 3000)
            .await
            .unwrap());

        assert!(store
            .is_a2a_jti_processed("agent-alice", "jti-1")
            .await
            .unwrap());

        let pruned = store.prune_expired_a2a_jtis(2500).await.unwrap();
        assert_eq!(pruned, 1);
        assert!(!store
            .is_a2a_jti_processed("agent-alice", "jti-1")
            .await
            .unwrap());
        assert!(store
            .is_a2a_jti_processed("agent-bob", "jti-1")
            .await
            .unwrap());
    }
}
