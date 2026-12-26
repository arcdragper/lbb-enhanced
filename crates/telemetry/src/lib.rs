//! First-class observability exporters for `lbb-enhanced`.
//!
//! Designed to integrate cleanly with Prometheus, VictoriaMetrics (`VMAgent` scrape
//! or `/api/v1/import/prometheus` push), Grafana Loki (`/loki/api/v1/push` or stdout
//! JSON via Grafana Alloy), and Grafana dashboards.

pub mod prometheus;
pub mod push;

use bridge_core::BridgeEvent;
use tokio::sync::broadcast;
use tracing::debug;

pub use prometheus::{render_prometheus_metrics, LaserMetricSample, PROMETHEUS_CONTENT_TYPE};
pub use push::{LokiEvent, PushConfig, TelemetryPusher};

/// Background event logger for `bridge-core` relay events.
pub async fn run_event_logger(mut rx: broadcast::Receiver<BridgeEvent>) {
    while let Ok(evt) = rx.recv().await {
        debug!(?evt, "telemetry observed bridge event");
    }
}
