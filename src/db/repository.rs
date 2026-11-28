use crate::db::models::{KillEvent, Node};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow, SqliteSynchronous};
use sqlx::{Row, SqlitePool, Pool, Sqlite};
use std::str::FromStr;
use std::time::Duration;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;

pub type DbResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone)]
pub struct Database {
    pool: SqlitePool,
}

impl Database {
    pub async fn new(db_url: &str) -> DbResult<Self> {
        let options: SqliteConnectOptions = SqliteConnectOptions::from_str(db_url)?.create_if_missing(true).journal_mode(SqliteJournalMode::Wal).synchronous(SqliteSynchronous::Normal).busy_timeout(Duration::from_secs(5));
        let pool: Pool<Sqlite> = SqlitePoolOptions::new().max_connections(5).connect_with(options).await?;

        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS nodes (
                id TEXT PRIMARY KEY,
                node_type TEXT NOT NULL,
                address TEXT NOT NULL,
                port INTEGER NOT NULL,
                uuid TEXT NOT NULL,
                flow TEXT,
                tls INTEGER NOT NULL,
                ws_path TEXT,
                status TEXT NOT NULL,
                created_at DATETIME NOT NULL,
                last_check DATETIME NOT NULL,
                kill_count INTEGER NOT NULL DEFAULT 0
            )
            "#,
        ).execute(&pool).await?;

        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS kill_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                node_id TEXT NOT NULL,
                reason TEXT NOT NULL,
                timestamp DATETIME NOT NULL
            )
            "#,
        ).execute(&pool).await?;

        sqlx::query("CREATE INDEX IF NOT EXISTS idx_nodes_status ON nodes(status)").execute(&pool).await?;
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_nodes_created_at ON nodes(created_at)").execute(&pool).await?;
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_kill_events_node_id ON kill_events(node_id)").execute(&pool).await?;

        Ok(Self { pool })
    }

    pub async fn save_node(&self, node: &Node) -> DbResult<()> {
        sqlx::query(
            r#"
            INSERT INTO nodes (
                id, node_type, address, port, uuid, flow, tls, ws_path,
                status, created_at, last_check, kill_count
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
            ON CONFLICT(id) DO UPDATE SET
                node_type = excluded.node_type,
                address = excluded.address,
                port = excluded.port,
                uuid = excluded.uuid,
                flow = excluded.flow,
                tls = excluded.tls,
                ws_path = excluded.ws_path,
                status = excluded.status,
                last_check = excluded.last_check,
                kill_count = excluded.kill_count
            "#,
        ).bind(node.id.to_string()).bind(&node.node_type).bind(&node.address).bind(node.port as i64).bind(&node.uuid).bind(&node.flow).bind(node.tls as i64).bind(&node.ws_path).bind(&node.status).bind(node.created_at.format(&Rfc3339)?).bind(node.last_check.format(&Rfc3339)?).bind(node.kill_count as i64).execute(&self.pool).await?;

        Ok(())
    }

    pub async fn get_all_nodes(&self) -> DbResult<Vec<Node>> {
        let rows: Vec<SqliteRow> = sqlx::query("SELECT * FROM nodes ORDER BY created_at DESC").fetch_all(&self.pool).await?;

        let mut nodes: Vec<Node> = Vec::with_capacity(rows.len());
        for row in &rows {
            nodes.push(row_to_node(row).await?);
        }
        Ok(nodes)
    }

    pub async fn get_node(&self, id: Uuid) -> DbResult<Option<Node>> {
        let row: Option<SqliteRow> = sqlx::query("SELECT * FROM nodes WHERE id = ?1").bind(id.to_string()).fetch_optional(&self.pool).await?;
        match row {
            Some(row) => Ok(Some(row_to_node(&row).await?)),
            None => Ok(None),
        }
    }

    pub async fn update_node_status(&self, id: Uuid, status: &str) -> DbResult<()> {
        sqlx::query("UPDATE nodes SET status = ?1, last_check = ?2 WHERE id = ?3").bind(status).bind(OffsetDateTime::now_utc().format(&Rfc3339)?).bind(id.to_string()).execute(&self.pool).await?;
        Ok(())
    }

    pub async fn increment_kill_count(&self, id: Uuid) -> DbResult<()> {
        sqlx::query("UPDATE nodes SET kill_count = kill_count + 1, last_check = ?1 WHERE id = ?2").bind(OffsetDateTime::now_utc().format(&Rfc3339)?).bind(id.to_string()).execute(&self.pool).await?;
        Ok(())
    }

    pub async fn delete_node(&self, id: Uuid) -> DbResult<()> {
        sqlx::query("DELETE FROM nodes WHERE id = ?1").bind(id.to_string()).execute(&self.pool).await?;
        Ok(())
    }

    pub async fn log_kill_event(&self, event: &KillEvent) -> DbResult<()> {
        sqlx::query(
            r#"
            INSERT INTO kill_events (node_id, reason, timestamp)
            VALUES (?1, ?2, ?3)
            "#,
        ).bind(event.node_id.to_string()).bind(&event.reason).bind(event.timestamp.format(&Rfc3339)?).execute(&self.pool).await?;
        Ok(())
    }

    pub async fn get_stats(&self) -> DbResult<serde_json::Value> {
        let (total, active, dead): (i64, i64, i64) = sqlx::query_as(
            r#"
            SELECT
                COUNT(*),
                COALESCE(SUM(CASE WHEN status = 'active' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN status = 'dead' THEN 1 ELSE 0 END), 0)
            FROM nodes
            "#,
        ).fetch_one(&self.pool).await?;

        Ok(serde_json::json!({
            "total": total,
            "active": active,
            "dead": dead,
        }))
    }
}

async fn row_to_node(row: &SqliteRow) -> DbResult<Node> {
    let id_str: String = row.try_get("id")?;
    let port_raw: i64 = row.try_get("port")?;
    let kill_count_raw: i64 = row.try_get("kill_count")?;
    let created_str: String = row.try_get("created_at")?;
    let last_check_str: String = row.try_get("last_check")?;

    Ok(Node {
        id: Uuid::parse_str(&id_str)?,
        node_type: row.try_get("node_type")?,
        address: row.try_get("address")?,
        port: u16::try_from(port_raw)?,
        uuid: row.try_get("uuid")?,
        flow: row.try_get("flow")?,
        tls: row.try_get::<i64, _>("tls")? != 0,
        ws_path: row.try_get("ws_path")?,
        status: row.try_get("status")?,
        created_at: OffsetDateTime::parse(&created_str, &Rfc3339)?,
        last_check: OffsetDateTime::parse(&last_check_str, &Rfc3339)?,
        kill_count: u32::try_from(kill_count_raw)?,
    })
}