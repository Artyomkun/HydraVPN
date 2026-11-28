pub mod api;
pub mod node;
pub mod db;
pub mod connection;
pub mod proxy;
pub mod relocation;
pub mod security;
pub mod monitoring;
pub mod config;
pub mod notifications;

pub use api::mobile::MobileState;
pub use node::pool::NodePool;
pub use node::scaler::NodeScaler;
pub use node::generator::NodeGenerator;
pub use node::watcher::NodeWatcher;
pub use db::repository::Database;
pub use relocation::RelocationManager;
pub use proxy::manager::ProxyManager;
pub use proxy::protocol::{ProtocolRegistry, TrafficMeter, register_wireguard};
pub use proxy::{
    VlessHandler, ShadowsocksHandler,
    TrojanHandler, Hysteria2Handler,
};
pub use config::HydraConfig;
pub use api::create_routes;
pub use monitoring::dashboard::MetricsCollector;
pub use connection::pool::ConnectionPool;
pub use connection::backpressure::{BackpressureManager, SystemMetrics, BackpressureDecision};
pub use security::rate_limiter::RateLimiter;
pub use notifications::web_socket::WebSocketNotifier;
