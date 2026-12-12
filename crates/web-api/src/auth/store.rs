//! Shared storage: no per-pod authentication state or fail-open fallback.
use redis::AsyncCommands;
use serde::{Serialize, de::DeserializeOwned};
use std::time::Duration;

#[derive(Clone)]
pub(super) struct Store {
    client: redis::Client,
    prefix: String,
}
const TIMEOUT: Duration = Duration::from_secs(3);
impl Store {
    pub fn new(url: &str, installation: &str) -> Result<Self, &'static str> {
        let parsed = reqwest::Url::parse(url).map_err(|_| "invalid Redis URL")?;
        if !["redis", "rediss"].contains(&parsed.scheme())
            || parsed.password().is_none_or(str::is_empty)
        {
            return Err("Redis requires authentication");
        }
        Ok(Self {
            client: redis::Client::open(url).map_err(|_| "invalid Redis configuration")?,
            prefix: format!("prokrust:{installation}:auth:"),
        })
    }
    async fn connection(&self) -> Result<redis::aio::MultiplexedConnection, &'static str> {
        tokio::time::timeout(TIMEOUT, self.client.get_multiplexed_async_connection())
            .await
            .map_err(|_| "session_store_unavailable")?
            .map_err(|_| "session_store_unavailable")
    }
    pub async fn revision(&self, revision: u64, digest: &str) -> Result<(), &'static str> {
        let mut conn = self.connection().await?;
        // Monotonic revision fences stale replicas. Equal revision/different bytes is invalid.
        let script = redis::Script::new(
            "local r=redis.call('HGET',KEYS[1],'revision'); if not r or tonumber(r)<tonumber(ARGV[1]) then redis.call('HSET',KEYS[1],'revision',ARGV[1],'digest',ARGV[2]); return 1 end; if r==ARGV[1] and redis.call('HGET',KEYS[1],'digest')==ARGV[2] then return 1 end; return 0",
        );
        let accepted: i32 = tokio::time::timeout(
            TIMEOUT,
            script
                .key(format!("{}config", self.prefix))
                .arg(revision)
                .arg(digest)
                .invoke_async(&mut conn),
        )
        .await
        .map_err(|_| "session_store_unavailable")?
        .map_err(|_| "session_store_unavailable")?;
        if accepted == 1 {
            Ok(())
        } else {
            Err("stale_auth_configuration")
        }
    }
    pub async fn put<T: Serialize>(
        &self,
        kind: &str,
        id: &str,
        value: &T,
        ttl: u64,
    ) -> Result<(), &'static str> {
        let data = serde_json::to_string(value).map_err(|_| "session_encoding_failed")?;
        let mut conn = self.connection().await?;
        let _: () = tokio::time::timeout(
            TIMEOUT,
            conn.set_ex(format!("{}{kind}:{id}", self.prefix), data, ttl),
        )
        .await
        .map_err(|_| "session_store_unavailable")?
        .map_err(|_| "session_store_unavailable")?;
        Ok(())
    }
    pub async fn replace_session<T: Serialize>(
        &self,
        id: &str,
        previous: Option<&str>,
        value: &T,
        ttl: u64,
    ) -> Result<(), &'static str> {
        let data = serde_json::to_string(value).map_err(|_| "session_encoding_failed")?;
        let mut conn = self.connection().await?;
        let key = format!("{}session:{id}", self.prefix);
        let previous_key = previous
            .map(|id| format!("{}session:{id}", self.prefix))
            .unwrap_or_else(|| key.clone());
        let script = redis::Script::new(
            "if not redis.call('SET',KEYS[1],ARGV[1],'EX',ARGV[2],'NX') then return 0 end; if KEYS[1]~=KEYS[2] then redis.call('DEL',KEYS[2]) end; return 1",
        );
        let replaced: i32 = tokio::time::timeout(
            TIMEOUT,
            script
                .key(key)
                .key(previous_key)
                .arg(data)
                .arg(ttl)
                .invoke_async(&mut conn),
        )
        .await
        .map_err(|_| "session_store_unavailable")?
        .map_err(|_| "session_store_unavailable")?;
        if replaced == 1 {
            Ok(())
        } else {
            Err("session_creation_failed")
        }
    }
    pub async fn get<T: DeserializeOwned>(
        &self,
        kind: &str,
        id: &str,
        consume: bool,
    ) -> Result<Option<T>, &'static str> {
        let mut conn = self.connection().await?;
        let command = if consume { "GETDEL" } else { "GET" };
        let data: Option<String> = tokio::time::timeout(
            TIMEOUT,
            redis::cmd(command)
                .arg(format!("{}{kind}:{id}", self.prefix))
                .query_async(&mut conn),
        )
        .await
        .map_err(|_| "session_store_unavailable")?
        .map_err(|_| "session_store_unavailable")?;
        data.map(|s| serde_json::from_str(&s).map_err(|_| "invalid_session"))
            .transpose()
    }
    pub async fn delete(&self, kind: &str, id: &str) -> Result<(), &'static str> {
        let mut conn = self.connection().await?;
        let _: usize =
            tokio::time::timeout(TIMEOUT, conn.del(format!("{}{kind}:{id}", self.prefix)))
                .await
                .map_err(|_| "session_store_unavailable")?
                .map_err(|_| "session_store_unavailable")?;
        Ok(())
    }
}
