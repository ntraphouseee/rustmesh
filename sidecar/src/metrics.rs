use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Mutex;

pub struct Metrics {
    service_name: String,
    requests_total: Mutex<HashMap<(String, String), u64>>,
    retries_total: Mutex<u64>,
    duration_sum_ms: Mutex<f64>,
    duration_count: Mutex<u64>,
}

impl Metrics {
    pub fn new(service_name: String) -> Self {
        Metrics {
            service_name,
            requests_total: Mutex::new(HashMap::new()),
            retries_total: Mutex::new(0),
            duration_sum_ms: Mutex::new(0.0),
            duration_count: Mutex::new(0),
        }
    }

    pub fn record_request(&self, upstream: &str, status: u16, duration_ms: f64) {
        {
            let mut map = self.requests_total.lock().unwrap();
            let key = (upstream.to_string(), status.to_string());
            *map.entry(key).or_insert(0) += 1;
        }
        {
            let mut sum = self.duration_sum_ms.lock().unwrap();
            *sum += duration_ms;
        }
        {
            let mut count = self.duration_count.lock().unwrap();
            *count += 1;
        }
    }

    pub fn record_retry(&self) {
        let mut retries = self.retries_total.lock().unwrap();
        *retries += 1;
    }

    pub fn render(&self, cb_state_code: u8) -> String {
        let mut out = String::new();

        let _ = writeln!(
            out,
            "# HELP rustmesh_requests_total Total number of requests handled by the sidecar"
        );
        let _ = writeln!(out, "# TYPE rustmesh_requests_total counter");
        {
            let map = self.requests_total.lock().unwrap();
            for ((upstream, status), count) in map.iter() {
                let _ = writeln!(
                    out,
                    "rustmesh_requests_total{{service=\"{}\",upstream=\"{}\",status=\"{}\"}} {}",
                    self.service_name, upstream, status, count
                );
            }
        }

        let _ = writeln!(
            out,
            "# HELP rustmesh_retries_total Total number of retried requests"
        );
        let _ = writeln!(out, "# TYPE rustmesh_retries_total counter");
        {
            let retries = self.retries_total.lock().unwrap();
            let _ = writeln!(
                out,
                "rustmesh_retries_total{{service=\"{}\"}} {}",
                self.service_name, retries
            );
        }

        let _ = writeln!(
            out,
            "# HELP rustmesh_circuit_breaker_state Current circuit breaker state (0=closed, 1=open, 2=half_open)"
        );
        let _ = writeln!(out, "# TYPE rustmesh_circuit_breaker_state gauge");
        let _ = writeln!(
            out,
            "rustmesh_circuit_breaker_state{{service=\"{}\"}} {}",
            self.service_name, cb_state_code
        );

        let _ = writeln!(
            out,
            "# HELP rustmesh_request_duration_ms Request duration in milliseconds"
        );
        let _ = writeln!(out, "# TYPE rustmesh_request_duration_ms summary");
        {
            let sum = self.duration_sum_ms.lock().unwrap();
            let count = self.duration_count.lock().unwrap();
            let _ = writeln!(
                out,
                "rustmesh_request_duration_ms_sum{{service=\"{}\"}} {}",
                self.service_name, *sum
            );
            let _ = writeln!(
                out,
                "rustmesh_request_duration_ms_count{{service=\"{}\"}} {}",
                self.service_name, *count
            );
        }

        out
    }
}
