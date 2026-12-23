//! MQTT publishers: plain JSON UNS topics, or Sparkplug B.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use prost::Message;
use rumqttc::{AsyncClient, Event, LastWill, MqttOptions, Packet, QoS};
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tracing::{info, warn};
use uns::sparkplug::{Payload, payload::Metric};
use uns::{JsonPayload, Quality, Sample, Value};

use crate::config::{Config, Model};

#[derive(Clone, Default)]
pub struct Stats(Arc<StatsInner>);

#[derive(Default)]
struct StatsInner {
    samples: AtomicU64,
    messages: AtomicU64,
    bytes: AtomicU64,
    src_to_edge: Mutex<Vec<i64>>,
}

impl Stats {
    pub fn source_to_edge(&self, ms: i64) {
        self.0.src_to_edge.lock().unwrap().push(ms);
    }
    fn published(&self, samples: u64, bytes: u64) {
        self.0.samples.fetch_add(samples, Ordering::Relaxed);
        self.0.messages.fetch_add(1, Ordering::Relaxed);
        self.0.bytes.fetch_add(bytes, Ordering::Relaxed);
    }
    pub async fn report(self, every: Duration) {
        let mut t = tokio::time::interval(every);
        t.tick().await;
        loop {
            t.tick().await;
            let secs = every.as_secs_f64();
            let s = self.0.samples.swap(0, Ordering::Relaxed) as f64 / secs;
            let m = self.0.messages.swap(0, Ordering::Relaxed) as f64 / secs;
            let b = self.0.bytes.swap(0, Ordering::Relaxed) as f64 / secs;
            let mut lat = std::mem::take(&mut *self.0.src_to_edge.lock().unwrap());
            lat.sort_unstable();
            let p = |q: f64| {
                lat.get(((lat.len() as f64 - 1.0) * q).round() as usize)
                    .copied()
                    .unwrap_or(-1)
            };
            info!(
                samples_s = s.round(),
                messages_s = m.round(),
                bytes_s = b.round(),
                src_edge_p50_ms = p(0.5),
                src_edge_p99_ms = p(0.99),
                "published"
            );
        }
    }
}

fn mqtt(cfg: &Config, id: &str) -> MqttOptions {
    let mut o = MqttOptions::new(id, &cfg.mqtt_host, cfg.mqtt_port);
    o.set_keep_alive(Duration::from_secs(15));
    o.set_max_packet_size(1 << 20, 1 << 20);
    o.set_inflight(1000);
    o
}

/// rumqttc writes and flushes each packet; with Nagle on, small publishes wait for the previous ACK.
pub fn nodelay(el: &mut rumqttc::EventLoop) {
    let mut n = el.network_options();
    n.set_tcp_nodelay(
        std::env::var("MQTT_NODELAY")
            .map(|v| v != "0")
            .unwrap_or(true),
    );
    el.set_network_options(n);
}

pub async fn run(
    cfg: Config,
    model: Model,
    rx: UnboundedReceiver<Sample>,
    stats: Stats,
) -> anyhow::Result<()> {
    if cfg.format == "sparkplug" {
        sparkplug(cfg, model, rx, stats).await
    } else {
        json(cfg, model, rx, stats).await
    }
}

async fn json(
    cfg: Config,
    model: Model,
    mut rx: UnboundedReceiver<Sample>,
    stats: Stats,
) -> anyhow::Result<()> {
    let (client, mut el) = AsyncClient::new(mqtt(&cfg, &format!("{}-json", cfg.edge_node)), 10_000);
    nodelay(&mut el);
    tokio::spawn(async move {
        loop {
            if let Err(e) = el.poll().await {
                warn!("mqtt: {e}");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    });
    let topics: Vec<String> = model
        .tags
        .iter()
        .map(|t| format!("{}/{}", model.prefix, t.path))
        .collect();
    while let Some(s) = rx.recv().await {
        let body = serde_json::to_vec(&JsonPayload {
            v: s.value,
            q: s.quality,
            t: s.source_ms,
        })?;
        let topic = &topics[s.tag as usize];
        stats.published(1, (topic.len() + body.len()) as u64);
        client
            .publish(topic.as_str(), QoS::AtLeastOnce, false, body)
            .await?;
    }
    Ok(())
}

struct Sp {
    seq: u64,
    last: Vec<Option<Sample>>,
    sent_quality: Vec<Quality>,
}

impl Sp {
    fn next_seq(&mut self) -> u64 {
        let s = self.seq;
        self.seq = (self.seq + 1) % 256;
        s
    }
}

fn birth_metric(model: &Model, tag: u32, s: &Sample) -> Metric {
    Metric {
        name: Some(model.tags[tag as usize].path.clone()),
        alias: Some(tag as u64),
        timestamp: Some(s.source_ms as u64),
        datatype: Some(model.tags[tag as usize].datatype),
        properties: Some(uns::quality_props(s.quality)),
        value: Some(uns::metric_value(&s.value)),
        ..Default::default()
    }
}

async fn sparkplug(
    cfg: Config,
    model: Model,
    mut rx: UnboundedReceiver<Sample>,
    stats: Stats,
) -> anyhow::Result<()> {
    let ns = "spBv1.0";
    let g = &model.group;
    let node = &cfg.edge_node;
    let bd_seq: u64 = uns::now_ms() as u64 % 256;
    let death = Payload {
        timestamp: Some(uns::now_ms() as u64),
        metrics: vec![Metric {
            name: Some("bdSeq".into()),
            datatype: Some(uns::dt::UINT64),
            value: Some(uns::sparkplug::payload::metric::Value::LongValue(bd_seq)),
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut opts = mqtt(&cfg, node);
    opts.set_last_will(LastWill::new(
        format!("{ns}/{g}/NDEATH/{node}"),
        death.encode_to_vec(),
        QoS::AtLeastOnce,
        false,
    ));
    let (client, mut el) = AsyncClient::new(opts, 10_000);
    nodelay(&mut el);

    // Rebirth requests (NCMD Node Control/Rebirth) from the event loop.
    let (rebirth_tx, mut rebirth_rx) = mpsc::unbounded_channel::<()>();
    let ncmd = format!("{ns}/{g}/NCMD/{node}");
    client.subscribe(ncmd.clone(), QoS::AtLeastOnce).await?;
    tokio::spawn(async move {
        loop {
            match el.poll().await {
                Ok(Event::Incoming(Packet::Publish(p))) if p.topic == ncmd => {
                    if let Ok(pl) = Payload::decode(p.payload.as_ref()) {
                        let wants = pl.metrics.iter().any(|m| {
                            m.name.as_deref() == Some("Node Control/Rebirth")
                                && matches!(
                                    m.value,
                                    Some(uns::sparkplug::payload::metric::Value::BooleanValue(
                                        true
                                    ))
                                )
                        });
                        if wants {
                            let _ = rebirth_tx.send(());
                        }
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    warn!("mqtt: {e}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    });

    let n = model.tags.len();
    let mut st = Sp {
        seq: 0,
        last: vec![None; n],
        sent_quality: vec![Quality::Good; n],
    };

    // Births need a value for every metric: wait for the first snapshot (or 10 s).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut have = 0usize;
    while have < n {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some(s)) => {
                let i = s.tag as usize;
                if st.last[i].is_none() {
                    have += 1;
                }
                st.last[i] = Some(s);
            }
            Ok(None) => return Ok(()),
            Err(_) => {
                let missing: Vec<&str> = st
                    .last
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| v.is_none())
                    .map(|(i, _)| model.tags[i].path.as_str())
                    .take(5)
                    .collect();
                warn!(
                    have,
                    of = n,
                    ?missing,
                    "births sent before every tag had a value: those go out as null"
                );
                break;
            }
        }
    }

    let devices: Vec<String> = {
        let mut d: Vec<String> = model.tags.iter().map(|t| t.device.clone()).collect();
        d.sort();
        d.dedup();
        d
    };

    let births = |st: &mut Sp| -> Vec<(String, Vec<u8>)> {
        st.seq = 0;
        let mut out = Vec::new();
        let nb = Payload {
            timestamp: Some(uns::now_ms() as u64),
            seq: Some(st.next_seq()),
            metrics: vec![
                Metric {
                    name: Some("bdSeq".into()),
                    datatype: Some(uns::dt::UINT64),
                    value: Some(uns::sparkplug::payload::metric::Value::LongValue(bd_seq)),
                    ..Default::default()
                },
                Metric {
                    name: Some("Node Control/Rebirth".into()),
                    datatype: Some(uns::dt::BOOLEAN),
                    value: Some(uns::sparkplug::payload::metric::Value::BooleanValue(false)),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        out.push((format!("{ns}/{g}/NBIRTH/{node}"), nb.encode_to_vec()));
        for d in &devices {
            // Every metric of the device goes in its birth: one without a value yet is sent as
            // is_null with its declared datatype, so later data never carries an unknown alias.
            let metrics: Vec<Metric> = model
                .tags
                .iter()
                .enumerate()
                .filter(|(_, t)| &t.device == d)
                .map(|(i, t)| match st.last[i].as_ref() {
                    Some(s) => birth_metric(&model, i as u32, s),
                    None => Metric {
                        name: Some(t.path.clone()),
                        alias: Some(i as u64),
                        timestamp: Some(uns::now_ms() as u64),
                        datatype: Some(t.datatype),
                        is_null: Some(true),
                        properties: Some(uns::quality_props(Quality::Bad)),
                        ..Default::default()
                    },
                })
                .collect();
            for (i, t) in model.tags.iter().enumerate() {
                if &t.device == d {
                    if let Some(s) = &st.last[i] {
                        st.sent_quality[i] = s.quality;
                    }
                }
            }
            let db = Payload {
                timestamp: Some(uns::now_ms() as u64),
                seq: Some(st.next_seq()),
                metrics,
                ..Default::default()
            };
            out.push((format!("{ns}/{g}/DBIRTH/{node}/{d}"), db.encode_to_vec()));
        }
        out
    };

    let send_births = |client: &AsyncClient, msgs: Vec<(String, Vec<u8>)>, stats: &Stats| {
        let client = client.clone();
        let stats = stats.clone();
        async move {
            for (t, b) in msgs {
                stats.published(0, (t.len() + b.len()) as u64);
                client.publish(t, QoS::AtLeastOnce, false, b).await?;
            }
            anyhow::Ok(())
        }
    };
    send_births(&client, births(&mut st), &stats).await?;
    info!(
        devices = devices.len(),
        metrics = n,
        bd_seq,
        "sparkplug births sent"
    );

    let mut batch: Vec<Sample> = Vec::with_capacity(4096);
    loop {
        tokio::select! {
            Some(()) = rebirth_rx.recv() => {
                info!("rebirth requested");
                send_births(&client, births(&mut st), &stats).await?;
                continue;
            }
            s = rx.recv() => match s {
                Some(s) => batch.push(s),
                None => return Ok(()),
            }
        }
        // One OPC UA publish arrives as a burst: take everything already queued.
        while let Ok(s) = rx.try_recv() {
            batch.push(s);
        }
        let mut by_dev: std::collections::BTreeMap<&str, Vec<Metric>> = Default::default();
        let mut counts: std::collections::BTreeMap<&str, u64> = Default::default();
        for s in batch.drain(..) {
            let i = s.tag as usize;
            let dev = model.tags[i].device.as_str();
            let mut m = Metric {
                alias: Some(i as u64),
                timestamp: Some(s.source_ms as u64),
                value: Some(uns::metric_value(&s.value)),
                ..Default::default()
            };
            if s.quality != st.sent_quality[i] {
                m.properties = Some(uns::quality_props(s.quality));
                st.sent_quality[i] = s.quality;
            }
            if let Value::Str(_) = s.value {
                m.datatype = Some(uns::dt::STRING);
            }
            st.last[i] = Some(s);
            by_dev.entry(dev).or_default().push(m);
            *counts.entry(dev).or_default() += 1;
        }
        for (dev, metrics) in by_dev {
            let p = Payload {
                timestamp: Some(uns::now_ms() as u64),
                seq: Some(st.next_seq()),
                metrics,
                ..Default::default()
            };
            let topic = format!("{ns}/{g}/DDATA/{node}/{dev}");
            let body = p.encode_to_vec();
            stats.published(counts[dev], (topic.len() + body.len()) as u64);
            client.publish(topic, QoS::AtLeastOnce, false, body).await?;
        }
    }
}
