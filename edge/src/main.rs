//! Edge gateway: the DCS over OPC UA and the energy meters over Modbus TCP, into the UNS on MQTT.
//!
//! FORMAT=json       one message per sample on its full UNS topic
//! FORMAT=sparkplug  Sparkplug B: NBIRTH/DBIRTH, then one DDATA per device per batch, metrics by alias
//!
//! Source timestamps come from the DCS (OPC UA SourceTimestamp) or, for Modbus, from the poll.
//! Every sample goes through a store-and-forward journal (store.rs) before it is published.

mod config;
mod modbus;
mod opcua;
mod publish;
mod store;

use std::time::Duration;

use tokio::sync::mpsc;
use tracing::info;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_target(false)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,opcua=warn".into()),
        )
        .init();
    let cfg = config::Config::from_env()?;
    let model = config::Model::load(&cfg)?;
    info!(
        format = %cfg.format, units = cfg.units, tags = model.tags.len(), opcua = model.opcua.len(), modbus = model.modbus.len(),
        publish_ms = cfg.publish_ms, "edge starting"
    );

    let (tx, rx) = mpsc::unbounded_channel();
    let stats = publish::Stats::default();

    let opc = tokio::spawn(opcua::run(
        cfg.clone(),
        model.clone(),
        tx.clone(),
        stats.clone(),
    ));
    let mb = tokio::spawn(modbus::run(
        cfg.clone(),
        model.clone(),
        tx.clone(),
        stats.clone(),
    ));
    let pubt = tokio::spawn(publish::run(cfg.clone(), model.clone(), rx, stats.clone()));
    tokio::spawn(stats.clone().report(Duration::from_secs(10)));

    tokio::select! {
        r = opc => r??,
        r = mb => r??,
        r = pubt => r??,
        _ = tokio::signal::ctrl_c() => info!("stopping"),
    }
    Ok(())
}
