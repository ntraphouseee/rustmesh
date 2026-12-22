# rustmesh

![Rust](https://img.shields.io/badge/rust-1.89%2B-black?logo=rust&logoColor=white)
![Node](https://img.shields.io/badge/node-20-black?logo=node.js&logoColor=white)
![Docker Compose](https://img.shields.io/badge/docker--compose-up--build-black?logo=docker&logoColor=white)
![License](https://img.shields.io/badge/license-MIT-black)

A tiny service mesh I built to actually understand what a sidecar proxy does,
instead of just reading about Istio/Envoy and nodding along. No control
plane, no xDS, no mTLS — just the stuff that matters on a Tuesday when a
downstream service starts timing out: canary routing, retries, a circuit
breaker, request tracing, and metrics you can actually query.

Everything mesh-related (proxying, routing, retries, breaker, metrics) lives
in one Rust binary that gets reused as both `order-sidecar` and
`payment-sidecar`, just wired up with different env vars. The "business"
services are deliberately dumb Node/Express apps that have no idea a mesh is
sitting in front of them — which is the whole point of a sidecar.

## Why

Most service mesh demos either hide everything behind Istio's control plane
or skip straight to "here's a YAML file, trust me." I wanted something small
enough to read in one sitting where you can see exactly where a request gets
retried, exactly when the breaker flips open, and exactly which header gets
stamped on at which hop. Rust for the proxy because that's where you actually
care about overhead; Node for the fake backends because nobody should care
how `/pay` is implemented.

## Stack

- **Sidecar proxy** — Rust, Axum, Tokio, Reqwest (rustls, no OpenSSL)
- **Fake services** — Node.js + Express
- **Metrics** — Prometheus text exposition, hand-rolled (no client library)
- **Dashboards / alerts** — Prometheus + Grafana, both provisioned on boot
- **Glue** — Docker Compose, one bridge network

## How it's wired

```mermaid
flowchart LR
    client(("curl"))

    subgraph order[" "]
        direction TB
        os["order-sidecar<br/>:8080"]
        ord["order-service<br/>:3000"]
    end

    subgraph payment[" "]
        direction TB
        ps["payment-sidecar<br/>:8081"]
        v1["payment-v1<br/>:3001"]
        v2["payment-v2<br/>:3002"]
    end

    prom["Prometheus<br/>:9090"]
    graf["Grafana<br/>:3000"]

    client -->|"POST /checkout"| os
    os --> ord
    ord -->|"POST /pay, x-request-id"| ps
    ps -->|"~80%"| v1
    ps -->|"~20% (canary)"| v2
    prom -. "scrape /metrics every 5s" .-> os
    prom -. "scrape /metrics every 5s" .-> ps
    graf -. "query" .-> prom
```

There's no database in this project, so there's no real ERD to draw. The
closest equivalent — how the pieces actually relate to each other at request
time — is the sequence below. This is more useful here than an entity
diagram would be anyway, since the interesting part is _timing_, not schema.

```mermaid
sequenceDiagram
    participant C as client
    participant OS as order-sidecar
    participant O as order-service
    participant PS as payment-sidecar
    participant P as payment-v1 / v2

    C->>OS: POST /checkout (x-request-id?)
    OS->>OS: breaker check (closed)
    OS->>O: forward + inject x-request-id
    O->>PS: POST /pay, propagate x-request-id
    PS->>PS: breaker check + pick upstream (canary weight)
    PS->>P: forward request

    alt upstream healthy
        P-->>PS: 200 paid
        PS-->>O: 200 + x-mesh-sidecar
    else 5xx or timeout
        P-->>PS: 500
        PS->>PS: backoff, retry (up to MAX_RETRIES)
        PS->>P: retry
        P-->>PS: 200 or 500
        PS->>PS: record failure, maybe open breaker
        PS-->>O: 502 / 503 if retries exhausted
    end

    O-->>OS: combined order + payment response
    OS-->>C: 200 / 502 / 503
```

And the breaker itself, per sidecar, per process:

```mermaid
stateDiagram-v2
    [*] --> Closed
    Closed --> Open: consecutive failures >= CB_FAILURE_THRESHOLD
    Open --> Open: request arrives before timeout -> fail fast (503)
    Open --> HalfOpen: CB_RECOVERY_TIMEOUT_SECS elapsed
    HalfOpen --> Closed: next request succeeds
    HalfOpen --> Open: next request fails
```

## Project layout

```
rustmesh/
├── docker-compose.yml
├── observability/
│   ├── prometheus.yml
│   ├── prometheus/
│   │   └── alerts.yml           CircuitBreakerOpen, HighErrorRate
│   └── grafana/
│       ├── provisioning/
│       │   ├── datasources/prometheus.yml
│       │   └── dashboards/dashboard.yml
│       └── dashboards/rustmesh.json
├── sidecar/                      one image, reused as both sidecars
│   ├── Cargo.toml
│   ├── Dockerfile
│   └── src/
│       ├── main.rs               proxy, retries, tracing headers
│       ├── config.rs             env var parsing
│       ├── circuit_breaker.rs    Closed / Open / HalfOpen
│       ├── router.rs             weighted canary pick
│       └── metrics.rs            prometheus text output
└── services/
    ├── order-service/            POST /checkout
    └── payment-service/          POST /pay, reused for v1 and v2
```

## Running it

Just Docker and Docker Compose, nothing else.

```sh
cd rustmesh
docker compose up --build
```

Ports once it's up:

| Port   | What's there                   |
| ------ | ------------------------------ |
| `8080` | `order-sidecar` — hit this one |
| `8081` | `payment-sidecar`              |
| `9090` | Prometheus                     |
| `3000` | Grafana (`admin` / `admin`)    |

## Poking at it

> The `curl` loops below use Bash syntax. On Windows PowerShell, run them in Git Bash or swap them for `Invoke-RestMethod` (and escape inner JSON quotes inside `docker compose exec` as `{\"failRate\":1.0}`).

### 1. Normal request, and watching the canary split

```sh
curl -s -X POST http://localhost:8080/checkout \
  -H "Content-Type: application/json" \
  -d '{"orderId": "order-1", "amount": 42.50}'
```

The response carries `paymentVersion`, so you can see which payment backend
actually handled it. `payment-sidecar` runs with `CANARY_WEIGHT_V2=20`, so
fire off a batch and count:

```sh
for i in $(seq 1 30); do
  curl -s -X POST http://localhost:8080/checkout \
    -H "Content-Type: application/json" \
    -d "{\"orderId\": \"order-$i\", \"amount\": 10}" \
    | grep -o '"paymentVersion":"[^"]*"'
done | sort | uniq -c
```

Should land somewhere around 80/20, not exactly — it's a weighted coin flip
per request, not a round-robin counter.

### 2. Popping the circuit breaker

Both payment services expose `POST /admin/fail-rate` so you can flip their
failure rate without restarting anything. Hitting this directly through
`docker compose exec` instead of through the sidecar, since going through
the sidecar would just get randomly canary-routed:

```sh
docker compose exec payment-v1 curl -s -X POST http://localhost:3001/admin/fail-rate \
  -H "Content-Type: application/json" -d "{\"failRate\": 1.0}"

docker compose exec payment-v2 curl -s -X POST http://localhost:3002/admin/fail-rate \
  -H "Content-Type: application/json" -d "{\"failRate\": 1.0}"
```

`payment-sidecar` has `CB_FAILURE_THRESHOLD=5`, so after 5 straight failures
it stops even trying the upstream and just returns `503` immediately:

```sh
for i in $(seq 1 8); do
  curl -s -o /dev/null -w "%{http_code}\n" -X POST http://localhost:8080/checkout \
    -H "Content-Type: application/json" -d '{"orderId": "fail-test", "amount": 1}'
done
```

```sh
curl -s http://localhost:8081/health
# {"status":"ok","service":"payment-sidecar","circuit_breaker":"open"}
```

Put the fail rate back to `0.0` on both, wait past
`CB_RECOVERY_TIMEOUT_SECS` (10s), send one more request, and it goes
`half_open` -> `closed` again:

```sh
docker compose exec payment-v1 curl -s -X POST http://localhost:3001/admin/fail-rate \
  -H "Content-Type: application/json" -d "{\"failRate\": 0.0}"

docker compose exec payment-v2 curl -s -X POST http://localhost:3002/admin/fail-rate \
  -H "Content-Type: application/json" -d "{\"failRate\": 0.0}"

sleep 10

curl -s -X POST http://localhost:8080/checkout \
  -H "Content-Type: application/json" -d '{"orderId": "recovery-test", "amount": 1}'

curl -s http://localhost:8081/health
```

### 3. Metrics

Raw exposition, straight from each sidecar:

```sh
curl -s http://localhost:8080/metrics
curl -s http://localhost:8081/metrics
```

```
rustmesh_requests_total{service="payment-sidecar",upstream="v1",status="200"} 24
rustmesh_requests_total{service="payment-sidecar",upstream="v2",status="200"} 6
rustmesh_retries_total{service="payment-sidecar"} 3
rustmesh_circuit_breaker_state{service="payment-sidecar"} 0
rustmesh_request_duration_ms_sum{service="payment-sidecar"} 842.17
rustmesh_request_duration_ms_count{service="payment-sidecar"} 30
```

Some queries worth trying in Prometheus (`http://localhost:9090`):

```
rustmesh_circuit_breaker_state{service="payment-sidecar"}
rate(rustmesh_requests_total[1m])
rustmesh_request_duration_ms_sum / rustmesh_request_duration_ms_count
```

Grafana doesn't need any setup — the Prometheus datasource and a dashboard
called **rustmesh - Service Mesh Overview** are both provisioned on first
boot. Open `http://localhost:3000` (`admin` / `admin`) and it's already
there, with:

1. requests/sec by upstream + status (the v1/v2 split)
2. retry rate
3. breaker state timeline (0 closed, 1 open, 2 half-open)
4. average latency (`rate(duration_sum) / rate(duration_count)`)

There's a `service` dropdown at the top to flip between `order-sidecar` and
`payment-sidecar`.

### 4. Alerts

Two rules, evaluated by Prometheus itself, no Alertmanager — just the
`/alerts` page. Reuse the same fail-rate trick from step 2 to trigger both at
once:

```sh
docker compose exec payment-v1 curl -s -X POST http://localhost:3001/admin/fail-rate \
  -H "Content-Type: application/json" -d "{\"failRate\": 1.0}"

docker compose exec payment-v2 curl -s -X POST http://localhost:3002/admin/fail-rate \
  -H "Content-Type: application/json" -d "{\"failRate\": 1.0}"

for i in $(seq 1 10); do
  curl -s -o /dev/null -X POST http://localhost:8080/checkout \
    -H "Content-Type: application/json" -d '{"orderId": "alert-test", "amount": 1}'
  sleep 1
done
```

Check `http://localhost:9090/alerts` after 15-30 seconds. `HighErrorRate`
usually fires first since the error ratio crosses 20% almost immediately,
then `CircuitBreakerOpen` once the breaker actually trips and stays open
past its `for: 15s`. Setting `failRate` back to `0.0` clears both once the
breaker closes.

## Config reference (sidecar)

The sidecar is one binary, driven entirely by env vars — same idea as how
you'd configure Envoy or linkerd2-proxy from a control plane, just without
the control plane.

| Variable                   | Required | Default | What it does                                   |
| -------------------------- | -------- | ------- | ---------------------------------------------- |
| `SERVICE_NAME`             | yes      | —       | label used in logs and metrics                 |
| `LISTEN_PORT`              | no       | `8080`  | port the sidecar binds to                      |
| `UPSTREAM_V1`              | yes      | —       | primary upstream base URL                      |
| `UPSTREAM_V2`              | no       | —       | canary upstream base URL                       |
| `CANARY_WEIGHT_V2`         | no       | `0`     | % of traffic sent to v2 (0-100)                |
| `MAX_RETRIES`              | no       | `2`     | retries on network error or 5xx                |
| `RETRY_BACKOFF_MS`         | no       | `150`   | base backoff, doubles per retry                |
| `CB_FAILURE_THRESHOLD`     | no       | `5`     | consecutive failures before the breaker opens  |
| `CB_RECOVERY_TIMEOUT_SECS` | no       | `10`    | how long the breaker stays open before probing |

## Alert rules

Defined in `observability/prometheus/alerts.yml`, loaded via `rule_files`.

| Alert                | Fires when                                              | For   | Severity |
| -------------------- | ------------------------------------------------------- | ----- | -------- |
| `CircuitBreakerOpen` | `rustmesh_circuit_breaker_state == 1`                   | `15s` | critical |
| `HighErrorRate`      | 5xx rate over the last 1m exceeds 20% of total requests | `30s` | warning  |

## Things that are deliberately missing

This is a learning/portfolio project, not something you'd run in front of
real traffic. Cut corners, on purpose:

- **No mTLS, no Envoy xDS, no control plane.** The sidecar is configured by
  plain env vars at container start, not dynamically pushed config.
- **Canary routing is a per-request coin flip**, not a sticky/consistent-hash
  split. Two requests from the "same user" can land on different versions.
- **The circuit breaker is in-memory, per process.** Scale a sidecar to N
  replicas and you get N independent breakers, not a shared one. That's
  actually how most real sidecar proxies behave too, for what it's worth.
- **No Alertmanager**, by choice — the Prometheus `/alerts` page is enough
  for a local demo, and wiring up notification routing for a toy project
  felt like overkill.
- **Retries aren't idempotency-aware.** `/pay` happens to be safe to retry
  in this demo, but a real payment integration would need idempotency keys
  before you bolt on automatic retries.

## License

MIT, see [LICENSE](LICENSE).
