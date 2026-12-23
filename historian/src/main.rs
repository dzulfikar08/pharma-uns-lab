//! Historian: every UNS sample from MQTT into TimescaleDB, JSON or Sparkplug B.
//!
//! JSON: the tag is the topic below the area prefix.
//! Sparkplug B: aliases are learned from each DBIRTH; the `seq` of every message from a node is
//! checked (0-255, NBIRTH starts at 0); data for an alias it has no birth for asks the node to
//! rebirth (NCMD Node Control/Rebirth).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use futures_util::pin_mut;
use prost::Message;
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use tokio::sync::mpsc;
use tokio_postgres::binary_copy::BinaryCopyInWriter;
use tokio_postgres::types::Type;
use tracing::{info, warn};
use uns::sparkplug::Payload;
use uns::{JsonPayload, Quality, Value};

struct Row {
    source_ms: i64,
    tag: String,
    value: Value,
    quality: Quality,
    fmt: &'static str,
    recv_ms: i64,
}

#[derive(Default)]
struct Counters {
    messages: AtomicU64,
    bytes: AtomicU64,
    samples: AtomicU64,
    seq_gaps: AtomicU64,
    seq_late: AtomicU64,
    seq_lost: AtomicU64,
    births_late: AtomicU64,
    unknown_alias: AtomicU64,
    rebirths: AtomicU64,
}

#[derive(Default)]
struct Stats {
    json: Counters,
    sparkplug: Counters,
    lat: std::sync::Mutex<Vec<i64>>,
}

/// What the historian knows about one Sparkplug edge node.
#[derive(Default)]
struct Node {
    next_seq: Option<u64>,
    /// (device, alias) -> (metric name, datatype, last quality)
    aliases: HashMap<(String, u64), (String, u32, Quality)>,
    last_rebirth_ask: Option<std::time::Instant>,
    /// recv time of the last NBIRTH: delay stats count data from after it.
    born_ms: i64,
    /// Sequence numbers skipped over, and when: if one arrives within 2 s it was reordered, not lost.
    skipped: HashMap<u64, std::time::Instant>,
    /// Devices whose data came with an alias the historian had no birth for, and when.
    unknown_devices: HashMap<String, std::time::Instant>,
    rebirth_ask_ms: i64,
}

fn env(k: &str, d: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| d.to_string())
}

fn ts(ms: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(ms.max(0) as u64)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_target(false).init();
    let prefix = env("UNS_PREFIX", "labpharma/sg01/adc-suite-1");
    let group = env("SPARKPLUG_GROUP", "labpharma-sg01");
    let pg_url = env(
        "PG_URL",
        "host=127.0.0.1 port=5432 user=postgres password=postgres dbname=historian",
    );

    let (pg, conn) = loop {
        match tokio_postgres::connect(&pg_url, tokio_postgres::NoTls).await {
            Ok(c) => break c,
            Err(e) => {
                warn!("postgres: {e}; retrying");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    };
    tokio::spawn(async move {
        if let Err(e) = conn.await {
            warn!("postgres connection: {e}");
        }
    });
    let pg = Arc::new(pg);

    let stats = Arc::new(Stats::default());
    let (tx, rx) = mpsc::unbounded_channel::<Row>();
    tokio::spawn(writer(pg.clone(), rx));
    tokio::spawn(report(pg.clone(), stats.clone()));

    let mut o = MqttOptions::new(
        env("MQTT_CLIENT_ID", "historian"),
        env("MQTT_HOST", "127.0.0.1"),
        env("MQTT_PORT", "1883").parse()?,
    );
    o.set_keep_alive(Duration::from_secs(15));
    o.set_max_packet_size(1 << 20, 1 << 20);
    o.set_clean_session(true);
    let (client, mut el) = AsyncClient::new(o, 10_000);
    let mut net = el.network_options();
    net.set_tcp_nodelay(
        std::env::var("MQTT_NODELAY")
            .map(|v| v != "0")
            .unwrap_or(true),
    );
    el.set_network_options(net);
    let json_filter = format!("{prefix}/#");
    let sp_filter = format!("spBv1.0/{group}/#");
    let mut nodes: HashMap<String, Node> = HashMap::new();
    // Delay stats only count data newer than the publisher's first message (the snapshot at
    // subscribe time and birth values carry old source timestamps).
    let mut json_since: Option<i64> = None;

    loop {
        let ev = match el.poll().await {
            Ok(ev) => ev,
            Err(e) => {
                warn!("mqtt: {e}");
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
        };
        match ev {
            Event::Incoming(Packet::ConnAck(_)) => {
                client
                    .subscribe(json_filter.clone(), QoS::AtLeastOnce)
                    .await?;
                client
                    .subscribe(sp_filter.clone(), QoS::AtLeastOnce)
                    .await?;
                info!(json = %json_filter, sparkplug = %sp_filter, "subscribed");
            }
            Event::Incoming(Packet::Publish(p)) => {
                let recv_ms = uns::now_ms();
                let size = (p.topic.len() + p.payload.len()) as u64;
                if let Some(tag) = p
                    .topic
                    .strip_prefix(&prefix)
                    .and_then(|t| t.strip_prefix('/'))
                {
                    let c = &stats.json;
                    c.messages.fetch_add(1, Ordering::Relaxed);
                    c.bytes.fetch_add(size, Ordering::Relaxed);
                    match serde_json::from_slice::<JsonPayload>(&p.payload) {
                        Ok(j) => {
                            c.samples.fetch_add(1, Ordering::Relaxed);
                            let since = *json_since.get_or_insert(recv_ms);
                            if j.t >= since {
                                stats.lat.lock().unwrap().push(recv_ms - j.t);
                            }
                            let _ = tx.send(Row {
                                source_ms: j.t,
                                tag: tag.to_string(),
                                value: j.v,
                                quality: j.q,
                                fmt: "json",
                                recv_ms,
                            });
                        }
                        Err(e) => warn!(topic = %p.topic, "bad json: {e}"),
                    }
                } else if p.topic.starts_with("spBv1.0/") {
                    let c = &stats.sparkplug;
                    c.messages.fetch_add(1, Ordering::Relaxed);
                    c.bytes.fetch_add(size, Ordering::Relaxed);
                    let parts: Vec<&str> = p.topic.split('/').collect();
                    if parts.len() < 4 {
                        continue;
                    }
                    let (mtype, node_id, device) = (
                        parts[2],
                        parts[3].to_string(),
                        parts.get(4).map(|s| s.to_string()),
                    );
                    if mtype == "NCMD" || mtype == "DCMD" || mtype == "STATE" {
                        continue;
                    }
                    let pl = match Payload::decode(p.payload.as_ref()) {
                        Ok(pl) => pl,
                        Err(e) => {
                            warn!(topic = %p.topic, "bad sparkplug payload: {e}");
                            continue;
                        }
                    };
                    let node = nodes.entry(node_id.clone()).or_default();
                    if mtype == "NDEATH" {
                        info!(node = %node_id, "NDEATH");
                        node.next_seq = None;
                        continue;
                    }
                    // Sequence check across every message of the node. MQTT keeps order per topic,
                    // Sparkplug numbers messages across all of a node's topics: tell a number that
                    // arrives late (reordered) from one that never comes (lost).
                    let late_seq = matches!(pl.seq, Some(seq) if mtype != "NBIRTH" && node.skipped.remove(&seq).is_some());
                    if late_seq {
                        c.seq_late.fetch_add(1, Ordering::Relaxed);
                    } else if let Some(seq) = pl.seq {
                        if mtype == "NBIRTH" {
                            node.aliases.clear();
                            node.born_ms = recv_ms;
                            node.skipped.clear();
                        } else if let Some(want) = node.next_seq {
                            if seq != want {
                                c.seq_gaps.fetch_add(1, Ordering::Relaxed);
                                let now = std::time::Instant::now();
                                let mut s = want;
                                while s != seq && node.skipped.len() < 4096 {
                                    node.skipped.insert(s, now);
                                    s = (s + 1) % 256;
                                }
                            }
                        }
                        node.next_seq = Some((seq + 1) % 256);
                    }
                    let expired: Vec<u64> = node
                        .skipped
                        .iter()
                        .filter(|(_, t)| t.elapsed() > Duration::from_secs(2))
                        .map(|(s, _)| *s)
                        .collect();
                    for s in expired {
                        node.skipped.remove(&s);
                        c.seq_lost.fetch_add(1, Ordering::Relaxed);
                    }
                    let Some(dev) = device else { continue };
                    if mtype == "DBIRTH" {
                        if let Some(t) = node.unknown_devices.remove(&dev) {
                            // Stamped before the rebirth was requested: the original birth, delivered late.
                            let original = pl
                                .timestamp
                                .is_some_and(|ts| (ts as i64) < node.rebirth_ask_ms);
                            warn!(node = %node_id, device = %dev, after_ms = t.elapsed().as_millis() as u64, seq = ?pl.seq, original,
                                "DBIRTH arrived after data for the same device");
                            if original {
                                c.births_late.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                    let mut unknown = false;
                    for m in &pl.metrics {
                        let key = (dev.clone(), m.alias.unwrap_or(u64::MAX));
                        if mtype == "DBIRTH" {
                            let (Some(name), Some(dt)) = (m.name.clone(), m.datatype) else {
                                continue;
                            };
                            let q = uns::quality_from_props(&m.properties).unwrap_or(Quality::Good);
                            node.aliases.insert(key.clone(), (name, dt, q));
                        }
                        let Some(entry) = node.aliases.get_mut(&key) else {
                            if !unknown {
                                let births_for_dev =
                                    node.aliases.keys().filter(|(d, _)| d == &dev).count();
                                warn!(node = %node_id, device = %dev, alias = key.1, mtype, seq = ?pl.seq, births_for_dev, known = node.aliases.len(), "unknown alias");
                            }
                            unknown = true;
                            node.unknown_devices
                                .entry(dev.clone())
                                .or_insert_with(std::time::Instant::now);
                            continue;
                        };
                        if let Some(q) = uns::quality_from_props(&m.properties) {
                            entry.2 = q;
                        }
                        let Some(v) = uns::value_of(m, m.datatype.unwrap_or(entry.1)) else {
                            continue;
                        };
                        let src = m.timestamp.or(pl.timestamp).unwrap_or(0) as i64;
                        c.samples.fetch_add(1, Ordering::Relaxed);
                        if mtype == "DDATA" && src >= node.born_ms {
                            stats.lat.lock().unwrap().push(recv_ms - src);
                        }
                        let _ = tx.send(Row {
                            source_ms: src,
                            tag: entry.0.clone(),
                            value: v,
                            quality: entry.2,
                            fmt: "sparkplug",
                            recv_ms,
                        });
                    }
                    if unknown {
                        c.unknown_alias.fetch_add(1, Ordering::Relaxed);
                        let due = node
                            .last_rebirth_ask
                            .is_none_or(|t| t.elapsed() > Duration::from_secs(5));
                        if due {
                            node.last_rebirth_ask = Some(std::time::Instant::now());
                            node.rebirth_ask_ms = uns::now_ms();
                            c.rebirths.fetch_add(1, Ordering::Relaxed);
                            let ask = Payload {
                                timestamp: Some(uns::now_ms() as u64),
                                metrics: vec![uns::sparkplug::payload::Metric {
                                    name: Some("Node Control/Rebirth".into()),
                                    datatype: Some(uns::dt::BOOLEAN),
                                    value: Some(
                                        uns::sparkplug::payload::metric::Value::BooleanValue(true),
                                    ),
                                    ..Default::default()
                                }],
                                ..Default::default()
                            };
                            warn!(node = %node_id, "data for an unknown alias: asking for a rebirth");
                            client
                                .publish(
                                    format!("spBv1.0/{group}/NCMD/{node_id}"),
                                    QoS::AtLeastOnce,
                                    false,
                                    ask.encode_to_vec(),
                                )
                                .await?;
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// Batches rows and writes them with binary COPY: every 200 ms or 5,000 rows.
async fn writer(pg: Arc<tokio_postgres::Client>, mut rx: mpsc::UnboundedReceiver<Row>) {
    let mut buf: Vec<Row> = Vec::with_capacity(5000);
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    loop {
        tokio::select! {
            r = rx.recv() => match r {
                Some(r) => { buf.push(r); if buf.len() < 5000 { continue; } }
                None => return,
            },
            _ = tick.tick() => {}
        }
        if buf.is_empty() {
            continue;
        }
        if let Err(e) = copy(&pg, &buf).await {
            warn!(rows = buf.len(), "write failed: {e:#}");
        }
        buf.clear();
    }
}

async fn copy(pg: &tokio_postgres::Client, rows: &[Row]) -> anyhow::Result<()> {
    let sink = pg.copy_in("copy samples (source_time, tag, value, value_text, quality, fmt, recv_time) from stdin binary").await?;
    let w = BinaryCopyInWriter::new(
        sink,
        &[
            Type::TIMESTAMPTZ,
            Type::TEXT,
            Type::FLOAT8,
            Type::TEXT,
            Type::INT2,
            Type::TEXT,
            Type::TIMESTAMPTZ,
        ],
    );
    pin_mut!(w);
    for r in rows {
        let (num, text): (Option<f64>, Option<&str>) = match &r.value {
            Value::F64(f) => (Some(*f), None),
            Value::Int(i) => (Some(*i as f64), None),
            Value::Bool(b) => (Some(if *b { 1.0 } else { 0.0 }), None),
            Value::Str(s) => (None, Some(s.as_str())),
        };
        w.as_mut()
            .write(&[
                &ts(r.source_ms),
                &r.tag,
                &num,
                &text,
                &r.quality.code(),
                &r.fmt,
                &ts(r.recv_ms),
            ])
            .await?;
    }
    w.finish().await.context("finish copy")?;
    Ok(())
}

async fn report(pg: Arc<tokio_postgres::Client>, stats: Arc<Stats>) {
    let mut t = tokio::time::interval(Duration::from_secs(10));
    t.tick().await;
    loop {
        t.tick().await;
        let mut lat = std::mem::take(&mut *stats.lat.lock().unwrap());
        lat.sort_unstable();
        let p = |q: f64| {
            lat.get(((lat.len() as f64 - 1.0) * q).round() as usize)
                .copied()
                .unwrap_or(-1)
        };
        for (fmt, c) in [("json", &stats.json), ("sparkplug", &stats.sparkplug)] {
            let vals = [
                &c.messages,
                &c.bytes,
                &c.samples,
                &c.seq_gaps,
                &c.unknown_alias,
                &c.rebirths,
                &c.seq_late,
                &c.seq_lost,
            ]
            .map(|a| a.swap(0, Ordering::Relaxed) as i64);
            if vals[0] == 0 {
                continue;
            }
            info!(
                fmt,
                messages = vals[0],
                bytes = vals[1],
                samples = vals[2],
                seq_gaps = vals[3],
                seq_late = vals[6],
                seq_lost = vals[7],
                unknown_alias = vals[4],
                rebirths = vals[5],
                src_hist_p50_ms = p(0.5),
                src_hist_p99_ms = p(0.99),
                "ingested (10 s)"
            );
            let r = pg
                .execute(
                    "insert into ingest_stats (fmt, messages, bytes, samples, seq_gaps, unknown_alias, rebirth_requests, seq_late, seq_lost) values ($1,$2,$3,$4,$5,$6,$7,$8,$9)",
                    &[&fmt, &vals[0], &vals[1], &vals[2], &vals[3], &vals[4], &vals[5], &vals[6], &vals[7]],
                )
                .await;
            if let Err(e) = r {
                warn!("stats insert: {e}");
            }
        }
    }
}
