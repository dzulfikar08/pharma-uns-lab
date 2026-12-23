//! Modbus TCP poller for the energy meters: float32 big-endian in holding registers.

use std::time::Duration;

use tokio::sync::mpsc::UnboundedSender;
use tokio_modbus::prelude::*;
use tracing::{info, warn};
use uns::{Quality, Sample, Value};

use crate::config::{Config, Model};
use crate::publish::Stats;

pub async fn run(
    cfg: Config,
    model: Model,
    tx: UnboundedSender<Sample>,
    _stats: Stats,
) -> anyhow::Result<()> {
    if model.modbus.is_empty() {
        return std::future::pending().await;
    }
    let addr = tokio::net::lookup_host(&cfg.modbus_addr)
        .await?
        .next()
        .ok_or_else(|| anyhow::anyhow!("resolve {}", cfg.modbus_addr))?;
    let mut devices: Vec<u8> = model.modbus.iter().map(|m| m.device).collect();
    devices.dedup();
    let span = model
        .modbus
        .iter()
        .map(|m| m.register + 2)
        .max()
        .unwrap_or(2);
    let mut tick = tokio::time::interval(Duration::from_millis(cfg.modbus_poll_ms));
    let mut ctx: Option<tokio_modbus::client::Context> = None;
    let mut last_ok = false;
    loop {
        tick.tick().await;
        if ctx.is_none() {
            match tcp::connect(addr).await {
                Ok(c) => {
                    info!(%addr, meters = devices.len(), "modbus connected");
                    ctx = Some(c)
                }
                Err(e) => {
                    warn!("modbus connect {addr}: {e}");
                    continue;
                }
            }
        }
        let c = ctx.as_mut().unwrap();
        let mut failed = false;
        for &dev in &devices {
            c.set_slave(Slave(dev));
            let now = uns::now_ms();
            match c.read_holding_registers(0, span).await {
                Ok(Ok(regs)) => {
                    for m in model.modbus.iter().filter(|m| m.device == dev) {
                        let r = m.register as usize;
                        let bits = ((regs[r] as u32) << 16) | regs[r + 1] as u32;
                        let v = f32::from_bits(bits) as f64;
                        let _ = tx.send(Sample {
                            tag: m.tag,
                            value: Value::F64((v * 1000.0).round() / 1000.0),
                            quality: Quality::Good,
                            source_ms: now,
                        });
                    }
                }
                Ok(Err(exc)) => warn!(dev, "modbus exception {exc:?}"),
                Err(e) => {
                    warn!(dev, "modbus read: {e}");
                    failed = true;
                    break;
                }
            }
        }
        if failed {
            ctx = None;
            last_ok = false;
        } else if !last_ok {
            last_ok = true;
        }
    }
}
