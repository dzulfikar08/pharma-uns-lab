//! Historian: every UNS sample from MQTT into TimescaleDB, JSON or Sparkplug B.
//!
//! JSON: the tag is the topic below the area prefix.
//! Sparkplug B: aliases are learned from each DBIRTH; the `seq` of every message from a node is
//! checked (0-255, NBIRTH starts at 0); data for an alias it has no birth for asks the node to
//! rebirth (NCMD Node Control/Rebirth). The historian is the primary host application: it keeps
//! `spBv1.0/STATE/<id>` online while connected, and the broker sets it offline if it drops.
//!
//! Delivery: a persistent MQTT session, and a message is acknowledged (PUBACK) only after its rows
//! are committed. Rows are keyed on (tag, source_time, value, quality), so a value delivered twice
//! is stored once and the second copy is counted as a duplicate, while two different values with
//! the same source time are both kept, in arrival order.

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
    /// live, backfill (stored and sent after an outage) or birth (a Sparkplug birth's current value)
    via: &'static str,
}

/// The rows of one MQTT message, and the message to acknowledge once they are committed.
struct Item {
    rows: Vec<Row>,
    ack: Option<rumqttc::Publish>,
    /// Sparkplug alias state learned from this message (births, quality changes): kept in the
    /// database with the rows, so a restarted historian can decode data the broker queued for it.
    aliases: Vec<AliasRow>,
}

struct AliasRow {
    node: String,
    device: String,
    alias: i64,
    name: String,
    datatype: i32,
    quality: i16,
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
    /// A live value older than one already received for the same tag.
    out_of_order: AtomicU64,
    backfill: AtomicU64,
}

#[derive(Default)]
struct Stats {
    json: Counters,
    sparkplug: Counters,
    lat: std::sync::Mutex<Vec<i64>>,
    /// Sparkplug: historian receive time minus the payload timestamp (the edge's clock at send).
    edge_lag: std::sync::Mutex<Vec<i64>>,
    /// Rows stored and duplicates dropped, by how they came (live, backfill, birth).
    stored: [AtomicU64; 3],
    duplicates: [AtomicU64; 3],
    /// Per write: (messages, rows, ms from start of the transaction to commit).
    writes: std::sync::Mutex<Vec<(usize, usize, i64)>>,
}

fn via_index(via: &str) -> usize {
    match via {
        "live" => 0,
        "backfill" => 1,
        _ => 2,
    }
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
    let mut pg_url = env(
        "PG_URL",
        "host=127.0.0.1 port=5432 user=postgres password=postgres dbname=historian",
    );
    // The password from a file (part 4: a generated secret), not the environment.
    if let Ok(f) = std::env::var("PG_PASSWORD_FILE") {
        let pw = uns::security::secret_file(&f).map_err(|e| anyhow::anyhow!(e))?;
        pg_url = format!(
            "{pg_url} password='{}'",
            pw.replace('\\', "\\\\").replace('\'', "\\'")
        );
    }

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
    let (tx, rx) = mpsc::unbounded_channel::<Item>();
    tokio::spawn(report(pg.clone(), stats.clone()));

    let mut o = MqttOptions::new(
        env("MQTT_CLIENT_ID", "historian"),
        env("MQTT_HOST", "127.0.0.1"),
        env("MQTT_PORT", "1883").parse()?,
    );
    o.set_keep_alive(Duration::from_secs(15));
    o.set_max_packet_size(1 << 20, 1 << 20);
    // Persistent session: while the historian is away the broker queues its QoS 1 messages.
    o.set_clean_session(false);
    o.set_manual_acks(true);
    let security = uns::security::mqtt_security(&mut o, "").map_err(|e| anyhow::anyhow!(e))?;
    info!(%security, "mqtt");
    let host_id = env("PRIMARY_HOST_ID", "historian");
    let state_topic = format!("spBv1.0/STATE/{host_id}");
    let state_ts = uns::now_ms();
    let state = |online: bool| format!(r#"{{"online":{online},"timestamp":{state_ts}}}"#);
    o.set_last_will(rumqttc::LastWill::new(
        state_topic.clone(),
        state(false),
        QoS::AtLeastOnce,
        true,
    ));
    let (client, mut el) = AsyncClient::new(o, 10_000);
    let mut net = el.network_options();
    net.set_tcp_nodelay(
        std::env::var("MQTT_NODELAY")
            .map(|v| v != "0")
            .unwrap_or(true),
    );
    el.set_network_options(net);
    tokio::spawn(writer(pg_url.clone(), rx, client.clone(), stats.clone()));
    let json_filter = format!("{prefix}/#");
    let sp_filter = format!("spBv1.0/{group}/#");
    let mut nodes: HashMap<String, Node> = HashMap::new();
    // What earlier runs learned from births: data queued for this session may predate the next one.
    for r in pg
        .query(
            "select node, device, alias, name, datatype, quality from sparkplug_aliases",
            &[],
        )
        .await?
    {
        let (node, device, alias, name, dt, q): (String, String, i64, String, i32, i16) =
            (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4), r.get(5));
        nodes.entry(node).or_default().aliases.insert(
            (device, alias as u64),
            (name, dt as u32, Quality::from_code(q as i64)),
        );
    }
    let known: usize = nodes.values().map(|n| n.aliases.len()).sum();
    if known > 0 {
        info!(
            aliases = known,
            nodes = nodes.len(),
            "sparkplug aliases loaded"
        );
    }
    // Delay stats only count data newer than the publisher's first message (the snapshot at
    // subscribe time and birth values carry old source timestamps).
    let mut json_since: Option<i64> = None;
    // Newest live source time per tag, for the ordering check.
    let mut newest: HashMap<String, i64> = HashMap::new();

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
                // SUBSCRIBE_JSON=0: Sparkplug only (part 4: the DMZ broker lets the historian read
                // only the Sparkplug group).
                if env("SUBSCRIBE_JSON", "1") != "0" {
                    client
                        .subscribe(json_filter.clone(), QoS::AtLeastOnce)
                        .await?;
                }
                client
                    .subscribe(sp_filter.clone(), QoS::AtLeastOnce)
                    .await?;
                client
                    .publish(state_topic.clone(), QoS::AtLeastOnce, true, state(true))
                    .await?;
                info!(json = %json_filter, sparkplug = %sp_filter, state = %state_topic, "subscribed, STATE online");
            }
            Event::Incoming(Packet::Publish(p)) => {
                let recv_ms = uns::now_ms();
                let mut rows: Vec<Row> = Vec::new();
                let mut aliases: Vec<AliasRow> = Vec::new();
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
                            let via = if j.h { "backfill" } else { "live" };
                            if j.h {
                                c.backfill.fetch_add(1, Ordering::Relaxed);
                            } else {
                                let since = *json_since.get_or_insert(recv_ms);
                                if j.t >= since {
                                    stats.lat.lock().unwrap().push(recv_ms - j.t);
                                }
                                check_order(&mut newest, tag, j.t, c);
                            }
                            rows.push(Row {
                                source_ms: j.t,
                                tag: tag.to_string(),
                                value: j.v,
                                quality: j.q,
                                fmt: "json",
                                recv_ms,
                                via,
                            });
                        }
                        Err(e) => warn!(topic = %p.topic, "bad json: {e}"),
                    }
                } else if p.topic.starts_with("spBv1.0/") {
                    'sp: {
                        let c = &stats.sparkplug;
                        c.messages.fetch_add(1, Ordering::Relaxed);
                        c.bytes.fetch_add(size, Ordering::Relaxed);
                        let parts: Vec<&str> = p.topic.split('/').collect();
                        if parts.len() < 4 {
                            break 'sp;
                        }
                        let (mtype, node_id, device) = (
                            parts[2],
                            parts[3].to_string(),
                            parts.get(4).map(|s| s.to_string()),
                        );
                        if mtype == "NCMD" || mtype == "DCMD" || mtype == "STATE" {
                            break 'sp;
                        }
                        let pl = match Payload::decode(p.payload.as_ref()) {
                            Ok(pl) => pl,
                            Err(e) => {
                                warn!(topic = %p.topic, "bad sparkplug payload: {e}");
                                break 'sp;
                            }
                        };
                        let node = nodes.entry(node_id.clone()).or_default();
                        if mtype == "NDEATH" {
                            info!(node = %node_id, "NDEATH");
                            node.next_seq = None;
                            break 'sp;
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
                        let Some(dev) = device else { break 'sp };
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
                        if mtype == "DDATA" {
                            if let Some(ts) = pl.timestamp {
                                stats.edge_lag.lock().unwrap().push(recv_ms - ts as i64);
                            }
                        }
                        let mut unknown = false;
                        for m in &pl.metrics {
                            let key = (dev.clone(), m.alias.unwrap_or(u64::MAX));
                            if mtype == "DBIRTH" {
                                let (Some(name), Some(dt)) = (m.name.clone(), m.datatype) else {
                                    continue;
                                };
                                let q =
                                    uns::quality_from_props(&m.properties).unwrap_or(Quality::Good);
                                aliases.push(AliasRow {
                                    node: node_id.clone(),
                                    device: dev.clone(),
                                    alias: key.1 as i64,
                                    name: name.clone(),
                                    datatype: dt as i32,
                                    quality: q.code(),
                                });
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
                            let historical = m.is_historical == Some(true);
                            // Live data sends quality only when it changes; a stored value carries its
                            // own and must not change the tag's current quality.
                            let quality = if historical {
                                uns::quality_from_props(&m.properties).unwrap_or(Quality::Good)
                            } else {
                                if let Some(q) = uns::quality_from_props(&m.properties) {
                                    if q != entry.2 && mtype != "DBIRTH" {
                                        aliases.push(AliasRow {
                                            node: node_id.clone(),
                                            device: dev.clone(),
                                            alias: key.1 as i64,
                                            name: entry.0.clone(),
                                            datatype: entry.1 as i32,
                                            quality: q.code(),
                                        });
                                    }
                                    entry.2 = q;
                                }
                                entry.2
                            };
                            let Some(v) = uns::value_of(m, m.datatype.unwrap_or(entry.1)) else {
                                continue;
                            };
                            // A birth's null is a placeholder for a tag with no value yet (stamped
                            // with the birth time), not a value from the DCS: don't store it.
                            if v == Value::Null && mtype == "DBIRTH" {
                                continue;
                            }
                            let src = m.timestamp.or(pl.timestamp).unwrap_or(0) as i64;
                            c.samples.fetch_add(1, Ordering::Relaxed);
                            let via = if mtype == "DBIRTH" {
                                "birth"
                            } else if historical {
                                c.backfill.fetch_add(1, Ordering::Relaxed);
                                "backfill"
                            } else {
                                if src >= node.born_ms {
                                    stats.lat.lock().unwrap().push(recv_ms - src);
                                }
                                check_order(&mut newest, &entry.0, src, c);
                                "live"
                            };
                            rows.push(Row {
                                source_ms: src,
                                tag: entry.0.clone(),
                                value: v,
                                quality,
                                fmt: "sparkplug",
                                recv_ms,
                                via,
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
                                            uns::sparkplug::payload::metric::Value::BooleanValue(
                                                true,
                                            ),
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
                // Acknowledged by the writer once the rows are committed (in arrival order).
                let _ = tx.send(Item {
                    rows,
                    ack: Some(p),
                    aliases,
                });
            }
            _ => {}
        }
    }
}

fn check_order(newest: &mut HashMap<String, i64>, tag: &str, src: i64, c: &Counters) {
    match newest.get_mut(tag) {
        Some(t) if src < *t => {
            c.out_of_order.fetch_add(1, Ordering::Relaxed);
        }
        Some(t) => *t = src,
        None => {
            newest.insert(tag.to_string(), src);
        }
    }
}

/// Writes whatever messages are waiting, as one transaction: binary COPY into a staging table, then
/// insert what isn't there yet. The messages are acknowledged after the commit; a batch that fails
/// is retried, never dropped.
///
/// No timer: the broker sends a subscriber only so many unacknowledged messages (HiveMQ CE: 50), so
/// waiting to fill a batch caps throughput at 50 messages per wait. Writing as soon as anything is
/// there lets the batch grow with the load instead.
async fn writer(
    pg_url: String,
    mut rx: mpsc::UnboundedReceiver<Item>,
    client: AsyncClient,
    stats: Arc<Stats>,
) {
    let mut pg: Option<tokio_postgres::Client> = None;
    let mut items: Vec<Item> = Vec::new();
    let mut rows = 0usize;
    loop {
        let Some(it) = rx.recv().await else { return };
        rows += it.rows.len();
        items.push(it);
        while rows < 20_000 {
            match rx.try_recv() {
                Ok(it) => {
                    rows += it.rows.len();
                    items.push(it);
                }
                Err(_) => break,
            }
        }
        loop {
            if pg.is_none() {
                match connect(&pg_url).await {
                    Ok(c) => pg = Some(c),
                    Err(e) => {
                        warn!("postgres: {e:#}; retrying");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                }
            }
            let t0 = std::time::Instant::now();
            match write(pg.as_mut().unwrap(), &items).await {
                Ok((staged, stored)) => {
                    stats.writes.lock().unwrap().push((
                        items.len(),
                        rows,
                        t0.elapsed().as_millis() as i64,
                    ));
                    for k in 0..3 {
                        stats.stored[k].fetch_add(stored[k], Ordering::Relaxed);
                        stats.duplicates[k].fetch_add(staged[k] - stored[k], Ordering::Relaxed);
                    }
                    break;
                }
                Err(e) => {
                    warn!(rows, "write failed, retrying: {e:#}");
                    pg = None;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
        for it in items.drain(..) {
            if let Some(p) = it.ack {
                if let Err(e) = client.ack(&p).await {
                    warn!("ack: {e}");
                }
            }
        }
        rows = 0;
    }
}

async fn connect(url: &str) -> anyhow::Result<tokio_postgres::Client> {
    let (c, conn) = tokio_postgres::connect(url, tokio_postgres::NoTls).await?;
    tokio::spawn(async move {
        if let Err(e) = conn.await {
            warn!("postgres connection: {e}");
        }
    });
    c.batch_execute(
        "create temp table if not exists stage (
             source_time timestamptz, tag text, value double precision, value_text text,
             quality smallint, fmt text, recv_time timestamptz, via text, ord bigserial)",
    )
    .await?;
    Ok(c)
}

/// Rows staged and rows stored, by via (live, backfill, birth).
async fn write(
    pg: &mut tokio_postgres::Client,
    items: &[Item],
) -> anyhow::Result<([u64; 3], [u64; 3])> {
    let tx = pg.transaction().await?;
    tx.execute("truncate stage", &[]).await?;
    let sink = tx
        .copy_in("copy stage (source_time, tag, value, value_text, quality, fmt, recv_time, via) from stdin binary")
        .await?;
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
            Type::TEXT,
        ],
    );
    pin_mut!(w);
    let mut staged = [0u64; 3];
    for r in items.iter().flat_map(|i| &i.rows) {
        let (num, text): (Option<f64>, Option<&str>) = match &r.value {
            Value::F64(f) => (Some(*f), None),
            Value::Int(i) => (Some(*i as f64), None),
            Value::Bool(b) => (Some(if *b { 1.0 } else { 0.0 }), None),
            Value::Str(s) => (None, Some(s.as_str())),
            Value::Null => (None, None),
        };
        staged[via_index(r.via)] += 1;
        w.as_mut()
            .write(&[
                &ts(r.source_ms),
                &r.tag,
                &num,
                &text,
                &r.quality.code(),
                &r.fmt,
                &ts(r.recv_ms),
                &r.via,
            ])
            .await?;
    }
    w.finish().await.context("finish copy")?;
    let res = tx
        .query(
            "with ins as (
                 insert into samples (source_time, tag, value, value_text, quality, fmt, recv_time, via)
                 select source_time, tag, value, value_text, quality, fmt, recv_time, via from stage order by ord
                 on conflict (tag, source_time, value, value_text, quality) do nothing
                 returning via)
             select via, count(*) from ins group by via",
            &[],
        )
        .await?;
    // Last state per alias in this batch (a key may appear more than once).
    let mut last: HashMap<(&str, &str, i64), &AliasRow> = HashMap::new();
    for a in items.iter().flat_map(|i| &i.aliases) {
        last.insert((a.node.as_str(), a.device.as_str(), a.alias), a);
    }
    if !last.is_empty() {
        let v: Vec<&AliasRow> = last.into_values().collect();
        let node: Vec<&str> = v.iter().map(|a| a.node.as_str()).collect();
        let device: Vec<&str> = v.iter().map(|a| a.device.as_str()).collect();
        let alias: Vec<i64> = v.iter().map(|a| a.alias).collect();
        let name: Vec<&str> = v.iter().map(|a| a.name.as_str()).collect();
        let dt: Vec<i32> = v.iter().map(|a| a.datatype).collect();
        let q: Vec<i16> = v.iter().map(|a| a.quality).collect();
        tx.execute(
            "insert into sparkplug_aliases (node, device, alias, name, datatype, quality)
             select * from unnest($1::text[], $2::text[], $3::bigint[], $4::text[], $5::int[], $6::smallint[])
             on conflict (node, device, alias) do update
               set name = excluded.name, datatype = excluded.datatype, quality = excluded.quality",
            &[&node, &device, &alias, &name, &dt, &q],
        )
        .await?;
    }
    tx.commit().await?;
    let mut stored = [0u64; 3];
    for r in res {
        let via: String = r.get(0);
        let n: i64 = r.get(1);
        stored[via_index(&via)] = n as u64;
    }
    Ok((staged, stored))
}

async fn report(pg: Arc<tokio_postgres::Client>, stats: Arc<Stats>) {
    let mut t = tokio::time::interval(Duration::from_secs(10));
    t.tick().await;
    loop {
        t.tick().await;
        let pct = |v: &mut Vec<i64>, q: f64| -> i64 {
            v.sort_unstable();
            v.get(((v.len() as f64 - 1.0) * q).round() as usize)
                .copied()
                .unwrap_or(-1)
        };
        let mut lat = std::mem::take(&mut *stats.lat.lock().unwrap());
        let (p50, p99) = (pct(&mut lat, 0.5), pct(&mut lat, 0.99));
        let mut lag = std::mem::take(&mut *stats.edge_lag.lock().unwrap());
        let lag50 = (!lag.is_empty()).then(|| pct(&mut lag, 0.5));
        let mut w = std::mem::take(&mut *stats.writes.lock().unwrap());
        if !w.is_empty() {
            let n = w.len();
            let msgs: usize = w.iter().map(|x| x.0).sum();
            let wrows: usize = w.iter().map(|x| x.1).sum();
            let mut ms: Vec<i64> = w.drain(..).map(|x| x.2).collect();
            info!(
                writes = n,
                msgs_per_write = msgs / n,
                rows_per_write = wrows / n,
                write_p50_ms = pct(&mut ms, 0.5),
                write_p99_ms = pct(&mut ms, 0.99),
                "writer (10 s)"
            );
        }
        let stored = stats
            .stored
            .each_ref()
            .map(|a| a.swap(0, Ordering::Relaxed) as i64);
        let dups = stats
            .duplicates
            .each_ref()
            .map(|a| a.swap(0, Ordering::Relaxed) as i64);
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
                &c.out_of_order,
                &c.backfill,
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
                backfill = vals[9],
                seq_gaps = vals[3],
                seq_late = vals[6],
                seq_lost = vals[7],
                unknown_alias = vals[4],
                rebirths = vals[5],
                out_of_order = vals[8],
                stored = ?stored,
                duplicates = ?dups,
                src_hist_p50_ms = p50,
                src_hist_p99_ms = p99,
                edge_lag_p50_ms = ?lag50,
                "ingested (10 s)"
            );
            let r = pg
                .execute(
                    "insert into ingest_stats (fmt, messages, bytes, samples, seq_gaps, unknown_alias, rebirth_requests, seq_late, seq_lost,
                         out_of_order, backfill, stored_live, stored_backfill, stored_birth, dup_live, dup_backfill, dup_birth, edge_lag_p50_ms)
                     values ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18)",
                    &[&fmt, &vals[0], &vals[1], &vals[2], &vals[3], &vals[4], &vals[5], &vals[6], &vals[7],
                      &vals[8], &vals[9], &stored[0], &stored[1], &stored[2], &dups[0], &dups[1], &dups[2], &lag50],
                )
                .await;
            if let Err(e) = r {
                warn!("stats insert: {e}");
            }
        }
    }
}
