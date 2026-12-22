use std::env;

#[derive(Debug, Clone)]
pub struct Config {
    pub service_name: String,
    pub listen_port: u16,
    pub upstream_v1: String,
    pub upstream_v2: Option<String>,
    pub canary_weight_v2: u8,
    pub max_retries: u32,
    pub retry_backoff_ms: u64,
    pub cb_failure_threshold: u32,
    pub cb_recovery_timeout_secs: u64,
}

fn env_or(key: &str, default: &str) -> String {
    env::var(key).unwrap_or_else(|_| default.to_string())
}

fn env_parse<T: std::str::FromStr>(key: &str, default: T) -> T {
    env::var(key)
        .ok()
        .and_then(|v| v.parse::<T>().ok())
        .unwrap_or(default)
}

impl Config {
    pub fn from_env() -> Self {
        let service_name = env_or("SERVICE_NAME", "sidecar");
        let listen_port: u16 = env_parse("LISTEN_PORT", 8080);
        let upstream_v1 =
            env::var("UPSTREAM_V1").expect("UPSTREAM_V1 environment variable is required");
        let upstream_v2 = env::var("UPSTREAM_V2").ok().filter(|v| !v.is_empty());
        let canary_weight_v2: u8 = env_parse("CANARY_WEIGHT_V2", 0);
        let max_retries: u32 = env_parse("MAX_RETRIES", 2);
        let retry_backoff_ms: u64 = env_parse("RETRY_BACKOFF_MS", 150);
        let cb_failure_threshold: u32 = env_parse("CB_FAILURE_THRESHOLD", 5);
        let cb_recovery_timeout_secs: u64 = env_parse("CB_RECOVERY_TIMEOUT_SECS", 10);

        Config {
            service_name,
            listen_port,
            upstream_v1,
            upstream_v2,
            canary_weight_v2: canary_weight_v2.min(100),
            max_retries,
            retry_backoff_ms,
            cb_failure_threshold,
            cb_recovery_timeout_secs,
        }
    }
}
