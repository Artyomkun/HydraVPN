use std::net::SocketAddr;
use std::sync::LazyLock;
use metrics_exporter_prometheus::{PrometheusBuilder, PrometheusHandle};

pub static METRICS_HANDLE: LazyLock<PrometheusHandle> = LazyLock::new(|| {
    let addr: SocketAddr = "0.0.0.0:9090".parse().unwrap();
    PrometheusBuilder::new().with_http_listener(addr).install_recorder().expect("Failed to install Prometheus exporter")
});

pub async fn metrics_handler() -> String {
    METRICS_HANDLE.render()
}

pub async fn health_handler() -> &'static str {
    "OK"
}
