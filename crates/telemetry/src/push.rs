//! Optional outbound push exporters for off-cluster deployments:
//! - Grafana Loki HTTP Push API (`/loki/api/v1/push`)
//! - VictoriaMetrics Prometheus Text Import API (`/api/v1/import/prometheus`)

use std::collections::BTreeMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use tracing::{debug, warn};

/// Optional remote push targets (leave `None` when using pull scraping / Alloy pod logs).
#[derive(Debug, Clone, Default)]
pub struct PushConfig {
    /// Full Loki push URL, e.g. `http://loki-gateway.monitoring.svc.cluster.local/loki/api/v1/push`.
    pub loki_push_url: Option<String>,
    /// Full VictoriaMetrics import URL, e.g. `http://vmsingle.../api/v1/import/prometheus`.
    pub vm_import_url: Option<String>,
}

/// Structured laser/bridge event pushed to Loki and logged as structured JSON.
#[derive(Debug, Clone, Serialize)]
pub struct LokiEvent {
    pub ts: DateTime<Utc>,
    pub level: String,
    pub event_type: String,
    pub controller: String,
    pub bridge_target: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra: Option<serde_json::Value>,
}

#[derive(Clone)]
pub struct TelemetryPusher {
    client: reqwest::Client,
    config: PushConfig,
}

impl TelemetryPusher {
    pub fn new(config: PushConfig) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(4))
            .build()
            .expect("reqwest rustls client");
        Self { client, config }
    }

    pub fn has_vm_push(&self) -> bool {
        self.config.vm_import_url.is_some()
    }

    pub fn has_loki_push(&self) -> bool {
        self.config.loki_push_url.is_some()
    }

    /// Push Prometheus exposition text directly to VictoriaMetrics `/api/v1/import/prometheus`.
    pub async fn push_vm_metrics(&self, prom_text: String) {
        let Some(url) = &self.config.vm_import_url else {
            return;
        };
        match self
            .client
            .post(url)
            .header("Content-Type", "text/plain; version=0.0.4")
            .body(prom_text)
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                debug!(%url, status = %resp.status(), "pushed metrics to VictoriaMetrics");
            }
            Ok(resp) => {
                warn!(%url, status = %resp.status(), "VictoriaMetrics push returned non-2xx");
            }
            Err(e) => {
                warn!(%url, error = %e, "failed to push metrics to VictoriaMetrics");
            }
        }
    }

    /// Push a single structured JSON event to Grafana Loki `/loki/api/v1/push`.
    pub async fn push_loki_event(&self, evt: &LokiEvent) {
        let Some(url) = &self.config.loki_push_url else {
            return;
        };
        let ts_ns = evt
            .ts
            .timestamp_nanos_opt()
            .unwrap_or_else(|| evt.ts.timestamp_millis() * 1_000_000)
            .to_string();
        let line = serde_json::to_string(evt).unwrap_or_else(|_| evt.message.clone());

        let mut stream = BTreeMap::new();
        stream.insert("app", "lbb-enhanced".to_string());
        stream.insert("level", evt.level.clone());
        stream.insert("event_type", evt.event_type.clone());
        stream.insert("controller", evt.controller.clone());

        let payload = serde_json::json!({
            "streams": [{
                "stream": stream,
                "values": [[ts_ns, line]]
            }]
        });

        match self.client.post(url).json(&payload).send().await {
            Ok(resp) if resp.status().is_success() => {
                debug!(%url, event_type = %evt.event_type, "pushed event to Loki");
            }
            Ok(resp) => {
                warn!(%url, status = %resp.status(), "Loki push returned non-2xx");
            }
            Err(e) => {
                warn!(%url, error = %e, "failed to push event to Loki");
            }
        }
    }
}
