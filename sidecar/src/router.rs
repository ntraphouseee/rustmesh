use crate::config::Config;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upstream {
    V1,
    V2,
}

impl Upstream {
    pub fn as_label(&self) -> &'static str {
        match self {
            Upstream::V1 => "v1",
            Upstream::V2 => "v2",
        }
    }
}

fn pseudo_random_percent() -> u8 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    (nanos % 100) as u8
}

pub fn pick_upstream(config: &Config) -> (Upstream, String) {
    match &config.upstream_v2 {
        Some(v2_url) if config.canary_weight_v2 > 0 => {
            let roll = pseudo_random_percent();
            if roll < config.canary_weight_v2 {
                (Upstream::V2, v2_url.clone())
            } else {
                (Upstream::V1, config.upstream_v1.clone())
            }
        }
        _ => (Upstream::V1, config.upstream_v1.clone()),
    }
}
