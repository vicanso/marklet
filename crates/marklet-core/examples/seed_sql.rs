//! Seeds a native Turso database file from a SQL script via an in-memory DB and `VACUUM INTO`.

use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let db_path = args
        .next()
        .ok_or("usage: seed_sql <db_path> <seed_sql_path>")?;
    let seed_sql_path = args
        .next()
        .ok_or("usage: seed_sql <db_path> <seed_sql_path>")?;

    let target = Path::new(&db_path);
    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    for suffix in ["", "-wal", "-shm"] {
        let p = format!("{db_path}{suffix}");
        let _ = std::fs::remove_file(&p);
    }

    let sql = std::fs::read_to_string(&seed_sql_path)?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    rt.block_on(async move {
        let db = marklet_core::store::db::Builder::new_local(":memory:").build().await?;
        let conn = db.connect()?;
        conn.execute_batch(&sql).await?;
        let escaped = db_path.replace('\'', "''");
        conn.execute(&format!("VACUUM INTO '{escaped}'"), ()).await?;
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}
