use std::sync::Arc;
use uuid::Uuid;
use sqlx::{SqlitePool, Pool, Sqlite, Row};
use sqlx::sqlite::SqliteRow;
use chrono::{DateTime, Utc};

use crate::db::models::{Node, KillEvent};

pub type DbResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub struct Database {
    pool: Arc<Pool<Sqlite>>,
}

impl Database {
    pub async fn new(db_url: &str) -> DbResult<Self> {
        let pool: Pool<_> = SqlitePool::connect(db_url).await?;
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
            "#
        )
        .execute(&pool)
        .await?;

        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS kill_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                node_id TEXT NOT NULL,
                reason TEXT NOT NULL,
                timestamp DATETIME NOT NULL
            )
            "#
        )
        .execute(&pool)
        .await?;

        sqlx::query("CREATE INDEX IF NOT EXISTS idx_nodes_status ON nodes(status)")
            .execute(&pool)
            .await?;
        
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_nodes_created_at ON nodes(created_at)")
            .execute(&pool)
            .await?;
        
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_kill_events_node_id ON kill_events(node_id)")
            .execute(&pool)
            .await?;

        Ok(Self {
            pool: Arc::new(pool),
        })
    }

    pub async fn save_node(&self, node: &Node) -> DbResult<()> {
        sqlx::query(
            r#"
            INSERT OR REPLACE INTO nodes (id, node_type, address, port, uuid, flow, tls, ws_path, status, created_at, last_check, kill_count)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
            "#
        )
        .bind(node.id.to_string())
        .bind(&node.node_type)
        .bind(&node.address)
        .bind(node.port as i64)
        .bind(&node.uuid)
        .bind(&node.flow)
        .bind(node.tls as i64)
        .bind(&node.ws_path)
        .bind(&node.status)
        .bind(node.created_at.to_rfc3339())
        .bind(node.last_check.to_rfc3339())
        .bind(node.kill_count as i64)
        .execute(&*self.pool)
        .await?;
        
        Ok(())
    }

    pub async fn get_all_nodes(&self) -> DbResult<Vec<Node>> {
        let rows: Vec<SqliteRow> = sqlx::query("SELECT * FROM nodes ORDER BY created_at DESC")
            .fetch_all(&*self.pool)
            .await?;
        
        let nodes: Vec<Node> = rows.iter().map(|row| row_to_node(row)).collect();
        
        Ok(nodes)
    }

    pub async fn get_node(&self, id: Uuid) -> DbResult<Option<Node>> {
        let row: Option<SqliteRow> = sqlx::query("SELECT * FROM nodes WHERE id = ?1")
            .bind(id.to_string())
            .fetch_optional(&*self.pool)
            .await?;
        
        Ok(row.map(|r: SqliteRow| row_to_node(&r)))
    }

    pub async fn update_node_status(&self, id: Uuid, status: &str) -> DbResult<()> {
        sqlx::query(
            "UPDATE nodes SET status = ?1, last_check = ?2 WHERE id = ?3"
        )
        .bind(status)
        .bind(Utc::now().to_rfc3339())
        .bind(id.to_string())
        .execute(&*self.pool)
        .await?;
        
        Ok(())
    }

    pub async fn increment_kill_count(&self, id: Uuid) -> DbResult<()> {
        sqlx::query(
            "UPDATE nodes SET kill_count = kill_count + 1, last_check = ?1 WHERE id = ?2"
        )
        .bind(Utc::now().to_rfc3339())
        .bind(id.to_string())
        .execute(&*self.pool)
        .await?;
        
        Ok(())
    }

    pub async fn delete_node(&self, id: Uuid) -> DbResult<()> {
        sqlx::query("DELETE FROM nodes WHERE id = ?1")
            .bind(id.to_string())
            .execute(&*self.pool)
            .await?;
        
        Ok(())
    }

    pub async fn log_kill_event(&self, event: &KillEvent) -> DbResult<()> {
        sqlx::query(
            r#"
            INSERT INTO kill_events (node_id, reason, timestamp)
            VALUES (?1, ?2, ?3)
            "#
        )
        .bind(event.node_id.to_string())
        .bind(&event.reason)
        .bind(event.timestamp.to_rfc3339())
        .execute(&*self.pool)
        .await?;
        
        Ok(())
    }

    pub async fn get_stats(&self) -> DbResult<serde_json::Value> {
        let total: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM nodes")
            .fetch_one(&*self.pool)
            .await?;
        
        let active: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM nodes WHERE status = 'active'")
            .fetch_one(&*self.pool)
            .await?;
        
        let dead: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM nodes WHERE status = 'dead'")
            .fetch_one(&*self.pool)
            .await?;
        
        Ok(serde_json::json!({
            "total": total.0,
            "active": active.0,
            "dead": dead.0,
        }))
    }
}

fn row_to_node(row: &SqliteRow) -> Node {
    Node {
        id: row
            .try_get::<String, _>("id")
            .ok()
            .and_then(|s: String| Uuid::parse_str(&s).ok())
            .unwrap_or_default(),
            
        node_type: row.try_get("node_type").unwrap_or_default(),
        address: row.try_get("address").unwrap_or_default(),
        port: row.try_get::<i64, _>("port").unwrap_or(0) as u16,
        uuid: row.try_get("uuid").unwrap_or_default(),
        flow: row.try_get("flow").unwrap_or(None),
        tls: row.try_get::<i64, _>("tls").unwrap_or(0) != 0,
        ws_path: row.try_get("ws_path").unwrap_or(None),
        status: row.try_get("status").unwrap_or_default(),
        
        created_at: row
            .try_get::<String, _>("created_at")
            .ok()
            .and_then(|s: String| DateTime::parse_from_rfc3339(&s).ok())
            .map(|dt: DateTime<chrono::prelude::FixedOffset>| dt.with_timezone(&Utc))
            .unwrap_or_else(Utc::now),
            
        last_check: row
            .try_get::<String, _>("last_check")
            .ok()
            .and_then(|s: String| DateTime::parse_from_rfc3339(&s).ok())
            .map(|dt: DateTime<chrono::prelude::FixedOffset>| dt.with_timezone(&Utc))
            .unwrap_or_else(Utc::now),
            
        kill_count: row.try_get::<i64, _>("kill_count").unwrap_or(0) as u32,
    }
}