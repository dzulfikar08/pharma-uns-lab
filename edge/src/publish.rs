//! MQTT publisher with store-and-forward: plain JSON UNS topics, or Sparkplug B.
//!
//! Every sample is appended to the journal first. While the link is up (and, for Sparkplug, the
//! primary host application's STATE is online) it is also published at once, and the PUBACK of the
//! message that carried it marks it delivered. After an outage, a broker restart or an edge restart,
//! the undelivered rows go out again flagged historical (Sparkplug `is_historical`, JSON `"h":true`),
//! so a subscriber never takes a stored value for the tag's current one.
//!
//! The connection is rebuilt from scratch after every failure: anything rumqttc still held is
//! dropped, because the journal has it.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use prost::Message;
use rumqttc::{AsyncClient, Event, LastWill, MqttOptions, Outgoing, Packet, QoS};
use tokio::sync::Notify;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tracing::{info, warn};
use uns::sparkplug::payload::metric::Value as MV;
use uns::sparkplug::{Payload, payload::Metric};
use uns::{JsonPayload, Quality, Sample, Value};

use crate::config::{Config, Model};
use crate::store::{Store, Stored};

#[derive(Clone, Default)]
pub struct Stats(Arc<StatsInner>);

#[derive(Default)]
struct StatsInner {
    samples: AtomicU64,
    messages: AtomicU64,
    bytes: AtomicU64,
    backfill_samples: AtomicU64,
    src_to_edge: Mutex<Vec<i64>>,
    append_us: Mutex<Vec<i64>>,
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
            let h = self.0.backfill_samples.swap(0, Ordering::Relaxed) as f64 / secs;
            let p = |v: &mut Vec<i64>, q: f64| {
                v.get(((v.len() as f64 - 1.0) * q).round() as usize)
                    .copied()
                    .unwrap_or(-1)
            };
            let mut lat = std::mem::take(&mut *self.0.src_to_edge.lock().unwrap());
            lat.sort_unstable();
            let mut app = std::mem::take(&mut *self.0.append_us.lock().unwrap());
            app.sort_unstable();
            info!(
                samples_s = s.round(),
                backfill_samples_s = h.round(),
                messages_s = m.round(),
                bytes_s = b.round(),
                src_edge_p50_ms = p(&mut lat, 0.5),
                src_edge_p99_ms = p(&mut lat, 0.99),
                journal_append_p50_us = p(&mut app, 0.5),
                journal_append_p99_us = p(&mut app, 0.99),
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
    if let Err(e) = uns::security::mqtt_security(&mut o, "") {
        panic!("mqtt security config: {e}");
    }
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

/// What the connection task tells the publisher. Every event carries the connection's generation,
/// so nothing from a connection that has been dropped is taken for the current one.
enum Ev {
    Up(u64, AsyncClient),
    Down(u64),
    /// rumqttc wrote a PUBLISH with this packet id (in the order they were queued).
    Sent(u64, u16),
    Acked(u64, u16),
    Rebirth(u64),
    Host(u64, bool),
}

fn bd_seq(base: u64, generation: u64) -> u64 {
    (base + generation) % 256
}

fn bd_metric(bd: u64) -> Metric {
    Metric {
        name: Some("bdSeq".into()),
        datatype: Some(uns::dt::UINT64),
        value: Some(MV::LongValue(bd)),
        ..Default::default()
    }
}

async fn link(cfg: Config, group: String, base: u64, ev: UnboundedSender<Ev>, kill: Arc<Notify>) {
    let sp = cfg.format == "sparkplug";
    let node = cfg.edge_node.clone();
    let ncmd = format!("spBv1.0/{group}/NCMD/{node}");
    let state = format!("spBv1.0/STATE/{}", cfg.primary_host);
    let mut generation = 0u64;
    loop {
        generation += 1;
        let mut o = mqtt(
            &cfg,
            &if sp {
                node.clone()
            } else {
                format!("{node}-json")
            },
        );
        if sp {
            // The broker publishes this NDEATH if the connection is lost; its bdSeq matches the NBIRTH.
            let death = Payload {
                timestamp: Some(uns::now_ms() as u64),
                metrics: vec![bd_metric(bd_seq(base, generation))],
                ..Default::default()
            };
            o.set_last_will(LastWill::new(
                format!("spBv1.0/{group}/NDEATH/{node}"),
                death.encode_to_vec(),
                QoS::AtLeastOnce,
                false,
            ));
        }
        let (client, mut el) = AsyncClient::new(o, 10_000);
        nodelay(&mut el);
        let mut up = false;
        loop {
            let r = tokio::select! {
                r = el.poll() => Some(r),
                _ = kill.notified() => None,
            };
            let Some(r) = r else {
                warn!(generation, "dropping the connection");
                break;
            };
            match r {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    if sp {
                        let _ = client.subscribe(ncmd.clone(), QoS::AtLeastOnce).await;
                        if !cfg.primary_host.is_empty() {
                            let _ = client.subscribe(state.clone(), QoS::AtLeastOnce).await;
                        }
                    }
                    info!(generation, "mqtt connected");
                    up = true;
                    let _ = ev.send(Ev::Up(generation, client.clone()));
                }
                Ok(Event::Outgoing(Outgoing::Publish(pkid))) => {
                    let _ = ev.send(Ev::Sent(generation, pkid));
                }
                Ok(Event::Incoming(Packet::PubAck(a))) => {
                    let _ = ev.send(Ev::Acked(generation, a.pkid));
                }
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    if p.topic == ncmd {
                        let wants = Payload::decode(p.payload.as_ref()).is_ok_and(|pl| {
                            pl.metrics.iter().any(|m| {
                                m.name.as_deref() == Some("Node Control/Rebirth")
                                    && matches!(m.value, Some(MV::BooleanValue(true)))
                            })
                        });
                        if wants {
                            let _ = ev.send(Ev::Rebirth(generation));
                        }
                    } else if p.topic == state {
                        let online = serde_json::from_slice::<serde_json::Value>(&p.payload)
                            .ok()
                            .and_then(|v| v.get("online")?.as_bool())
                            .unwrap_or(false);
                        let _ = ev.send(Ev::Host(generation, online));
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    warn!(generation, "mqtt: {e}");
                    break;
                }
            }
        }
        if up {
            let _ = ev.send(Ev::Down(generation));
        }
        drop(client);
        drop(el);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// A queued PUBLISH: the journal rows it carries.
struct Out {
    ids: Vec<i64>,
    backfill: bool,
}

#[derive(Default)]
struct Backfill {
    active: bool,
    /// No undelivered rows left to read: the rest is in flight.
    exhausted: bool,
    cursor: i64,
    before: i64,
    outstanding: usize,
    rows: u64,
    messages: u64,
    started: Option<Instant>,
}

struct Publisher {
    cfg: Config,
    model: Model,
    store: Store,
    stats: Stats,
    sp: bool,
    topics: Vec<String>,
    devices: Vec<String>,
    base: u64,
    kill: Arc<Notify>,

    generation: u64,
    client: Option<AsyncClient>,
    link_up: bool,
    host_online: bool,
    warm: bool,
    ready: bool,
    started: Instant,

    sent: VecDeque<Out>,
    inflight: HashMap<u16, Out>,
    to_ack: Vec<i64>,
    last_ack: Instant,
    bf: Backfill,

    seq: u64,
    last: Vec<Option<Sample>>,
    have: usize,
    sent_quality: Vec<Quality>,
}

pub async fn run(
    cfg: Config,
    model: Model,
    mut rx: UnboundedReceiver<Sample>,
    stats: Stats,
) -> anyhow::Result<()> {
    let tags: Vec<String> = model.tags.iter().map(|t| t.path.clone()).collect();
    let store = Store::open(
        &cfg.store_path,
        &cfg.store_sync,
        Duration::from_secs(cfg.retain_s),
        &tags,
    )?;
    let sp = cfg.format == "sparkplug";
    let base = uns::now_ms() as u64 % 256;
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let kill = Arc::new(Notify::new());
    tokio::spawn(link(
        cfg.clone(),
        model.group.clone(),
        base,
        ev_tx,
        kill.clone(),
    ));

    let n = model.tags.len();
    let mut devices: Vec<String> = model.tags.iter().map(|t| t.device.clone()).collect();
    devices.sort();
    devices.dedup();
    let mut p = Publisher {
        topics: model
            .tags
            .iter()
            .map(|t| format!("{}/{}", model.prefix, t.path))
            .collect(),
        devices,
        cfg,
        model,
        store,
        stats,
        sp,
        base,
        kill,
        generation: 0,
        client: None,
        link_up: false,
        host_online: false,
        // Sparkplug births want a value for every metric: wait for the first snapshot (or 10 s).
        warm: !sp,
        ready: false,
        started: Instant::now(),
        sent: VecDeque::new(),
        inflight: HashMap::new(),
        to_ack: Vec::new(),
        last_ack: Instant::now(),
        bf: Backfill::default(),
        seq: 0,
        last: vec![None; n],
        have: 0,
        sent_quality: vec![Quality::Good; n],
    };

    let mut tick = tokio::time::interval(Duration::from_millis(200));
    let mut status_at = Instant::now();
    loop {
        tokio::select! {
            s = rx.recv() => {
                let Some(s) = s else { return Ok(()) };
                // One OPC UA publish arrives as a burst: take everything already queued.
                let mut batch = vec![s];
                while batch.len() < 20_000 {
                    match rx.try_recv() {
                        Ok(s) => batch.push(s),
                        Err(_) => break,
                    }
                }
                p.samples(batch).await?;
            }
            Some(e) = ev_rx.recv() => p.event(e).await?,
            _ = tick.tick() => {
                p.tick().await?;
                if status_at.elapsed() >= Duration::from_secs(10) {
                    status_at = Instant::now();
                    let (next, undelivered) = p.store.status().await?;
                    info!(next_id = next, undelivered, ready = p.ready, link_up = p.link_up, host_online = p.host_online,
                        inflight = p.inflight.len(), backfill = p.bf.active, backfill_rows = p.bf.rows, "journal");
                }
            }
        }
        p.pump().await?;
    }
}

impl Publisher {
    fn live(&self) -> bool {
        self.ready && !(self.cfg.backfill == "in-order" && self.bf.active && !self.bf.exhausted)
    }

    async fn samples(&mut self, batch: Vec<Sample>) -> anyhow::Result<()> {
        let t0 = Instant::now();
        let ids = self.store.append(batch.clone()).await?;
        self.stats
            .0
            .append_us
            .lock()
            .unwrap()
            .push(t0.elapsed().as_micros() as i64);
        for s in &batch {
            let i = s.tag as usize;
            if self.last[i].is_none() {
                self.have += 1;
            }
            self.last[i] = Some(s.clone());
        }
        if self.live() {
            self.publish(batch.into_iter().zip(ids).collect(), false)
                .await?;
        }
        Ok(())
    }

    /// Queue one PUBLISH and remember which journal rows it carries.
    async fn send(&mut self, topic: String, body: Vec<u8>, out: Out) {
        let Some(client) = self.client.clone() else {
            return;
        };
        self.sent.push_back(out);
        if client
            .publish(topic, QoS::AtLeastOnce, false, body)
            .await
            .is_err()
        {
            // The connection task has gone: nothing was queued, the rows stay undelivered.
            self.sent.pop_back();
        }
    }

    /// Publish rows: live (as they come) or from the journal (flagged historical).
    async fn publish(&mut self, rows: Vec<(Sample, i64)>, historical: bool) -> anyhow::Result<()> {
        let n = rows.len() as u64;
        if historical {
            self.bf.rows += n;
            self.stats
                .0
                .backfill_samples
                .fetch_add(n, Ordering::Relaxed);
        }
        if !self.sp {
            for (s, id) in rows {
                let body = serde_json::to_vec(&JsonPayload {
                    v: s.value,
                    q: s.quality,
                    t: s.source_ms,
                    h: historical,
                })?;
                let topic = self.topics[s.tag as usize].clone();
                self.stats.published(1, (topic.len() + body.len()) as u64);
                if historical {
                    self.bf.outstanding += 1;
                    self.bf.messages += 1;
                }
                self.send(
                    topic,
                    body,
                    Out {
                        ids: vec![id],
                        backfill: historical,
                    },
                )
                .await;
            }
            return Ok(());
        }
        let mut by_dev: BTreeMap<String, (Vec<Metric>, Vec<i64>)> = BTreeMap::new();
        for (s, id) in rows {
            let i = s.tag as usize;
            let mut m = Metric {
                alias: Some(i as u64),
                timestamp: Some(s.source_ms as u64),
                value: uns::metric_value(&s.value),
                is_null: (s.value == Value::Null).then_some(true),
                ..Default::default()
            };
            if historical {
                // Quality goes on every stored value that isn't good: the live stream only sends
                // changes, and a stored value must not change what the host thinks is current.
                m.is_historical = Some(true);
                if s.quality != Quality::Good {
                    m.properties = Some(uns::quality_props(s.quality));
                }
            } else if s.quality != self.sent_quality[i] {
                m.properties = Some(uns::quality_props(s.quality));
                self.sent_quality[i] = s.quality;
            }
            if let Value::Str(_) = s.value {
                m.datatype = Some(uns::dt::STRING);
            }
            let e = by_dev.entry(self.model.tags[i].device.clone()).or_default();
            e.0.push(m);
            e.1.push(id);
        }
        let node = self.cfg.edge_node.clone();
        let g = self.model.group.clone();
        for (dev, (metrics, ids)) in by_dev {
            let p = Payload {
                timestamp: Some(uns::now_ms() as u64),
                seq: Some(self.next_seq()),
                metrics,
                ..Default::default()
            };
            let topic = format!("spBv1.0/{g}/DDATA/{node}/{dev}");
            let body = p.encode_to_vec();
            self.stats
                .published(ids.len() as u64, (topic.len() + body.len()) as u64);
            if historical {
                self.bf.outstanding += 1;
                self.bf.messages += 1;
            }
            self.send(
                topic,
                body,
                Out {
                    ids,
                    backfill: historical,
                },
            )
            .await;
        }
        Ok(())
    }

    fn next_seq(&mut self) -> u64 {
        let s = self.seq;
        self.seq = (self.seq + 1) % 256;
        s
    }

    async fn births(&mut self) {
        let node = self.cfg.edge_node.clone();
        let g = self.model.group.clone();
        let bd = bd_seq(self.base, self.generation);
        self.seq = 0;
        let nb = Payload {
            timestamp: Some(uns::now_ms() as u64),
            seq: Some(self.next_seq()),
            metrics: vec![
                bd_metric(bd),
                Metric {
                    name: Some("Node Control/Rebirth".into()),
                    datatype: Some(uns::dt::BOOLEAN),
                    value: Some(MV::BooleanValue(false)),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut msgs = vec![(format!("spBv1.0/{g}/NBIRTH/{node}"), nb.encode_to_vec())];
        for d in self.devices.clone() {
            // Every metric of the device goes in its birth: one without a value yet is sent as
            // is_null with its declared datatype, so later data never carries an unknown alias.
            let mut metrics = Vec::new();
            for (i, t) in self.model.tags.iter().enumerate() {
                if t.device != d {
                    continue;
                }
                metrics.push(match &self.last[i] {
                    Some(s) => {
                        self.sent_quality[i] = s.quality;
                        Metric {
                            name: Some(t.path.clone()),
                            alias: Some(i as u64),
                            timestamp: Some(s.source_ms as u64),
                            datatype: Some(t.datatype),
                            properties: Some(uns::quality_props(s.quality)),
                            value: uns::metric_value(&s.value),
                            is_null: (s.value == Value::Null).then_some(true),
                            ..Default::default()
                        }
                    }
                    None => Metric {
                        name: Some(t.path.clone()),
                        alias: Some(i as u64),
                        timestamp: Some(uns::now_ms() as u64),
                        datatype: Some(t.datatype),
                        is_null: Some(true),
                        properties: Some(uns::quality_props(Quality::Bad)),
                        ..Default::default()
                    },
                });
            }
            let db = Payload {
                timestamp: Some(uns::now_ms() as u64),
                seq: Some(self.next_seq()),
                metrics,
                ..Default::default()
            };
            msgs.push((format!("spBv1.0/{g}/DBIRTH/{node}/{d}"), db.encode_to_vec()));
        }
        let count = msgs.len();
        for (t, b) in msgs {
            self.stats.published(0, (t.len() + b.len()) as u64);
            self.send(
                t,
                b,
                Out {
                    ids: vec![],
                    backfill: false,
                },
            )
            .await;
        }
        info!(messages = count, bd_seq = bd, "sparkplug births sent");
    }

    async fn update_ready(&mut self) -> anyhow::Result<()> {
        let r = self.link_up && self.host_online && self.warm;
        if r == self.ready {
            return Ok(());
        }
        self.ready = r;
        if !r {
            info!(
                link_up = self.link_up,
                host_online = self.host_online,
                "publishing paused: journal only"
            );
            return Ok(());
        }
        if self.sp {
            self.births().await;
        }
        let (next, undelivered) = self.store.status().await?;
        let inorder = self.cfg.backfill == "in-order";
        self.bf = Backfill {
            active: undelivered > 0,
            before: if inorder { i64::MAX } else { next },
            started: Some(Instant::now()),
            ..Default::default()
        };
        info!(undelivered, mode = %self.cfg.backfill, "publishing");
        Ok(())
    }

    async fn event(&mut self, e: Ev) -> anyhow::Result<()> {
        match e {
            Ev::Up(generation, client) => {
                self.generation = generation;
                self.client = Some(client);
                self.link_up = true;
                self.host_online = !self.sp || self.cfg.primary_host.is_empty();
                self.sent.clear();
                self.inflight.clear();
                self.bf.outstanding = 0;
                self.last_ack = Instant::now();
                self.update_ready().await?;
            }
            Ev::Down(generation) if generation == self.generation => {
                self.link_up = false;
                self.client = None;
                // Whatever was queued or in flight stays undelivered in the journal.
                self.sent.clear();
                self.inflight.clear();
                self.bf.outstanding = 0;
                self.update_ready().await?;
            }
            Ev::Sent(generation, pkid) if generation == self.generation => {
                if let Some(o) = self.sent.pop_front() {
                    if self.inflight.is_empty() {
                        self.last_ack = Instant::now();
                    }
                    self.inflight.insert(pkid, o);
                }
            }
            Ev::Acked(generation, pkid) if generation == self.generation => {
                self.last_ack = Instant::now();
                if let Some(o) = self.inflight.remove(&pkid) {
                    if o.backfill {
                        self.bf.outstanding = self.bf.outstanding.saturating_sub(1);
                    }
                    self.to_ack.extend(o.ids);
                }
            }
            Ev::Rebirth(generation) if generation == self.generation => {
                if self.ready && self.sp {
                    info!("rebirth requested");
                    self.births().await;
                }
            }
            Ev::Host(generation, online) if generation == self.generation => {
                info!(host = %self.cfg.primary_host, online, "primary host STATE");
                self.host_online = online;
                self.update_ready().await?;
            }
            _ => {}
        }
        Ok(())
    }

    async fn tick(&mut self) -> anyhow::Result<()> {
        self.store.ack(std::mem::take(&mut self.to_ack));
        if !self.warm
            && (self.have == self.last.len() || self.started.elapsed() > Duration::from_secs(10))
        {
            if self.have < self.last.len() {
                warn!(
                    have = self.have,
                    of = self.last.len(),
                    "births before every tag had a value: those go out as null"
                );
            }
            self.warm = true;
            self.update_ready().await?;
        }
        // A link cut without a FIN or RST looks alive to TCP; keepalive pings don't go out while
        // publishes do. No PUBACK for ACK_TIMEOUT_MS with messages waiting: rebuild the connection.
        let waiting = !self.inflight.is_empty() || !self.sent.is_empty();
        if self.link_up
            && waiting
            && self.last_ack.elapsed() > Duration::from_millis(self.cfg.ack_timeout_ms)
        {
            warn!(
                inflight = self.inflight.len(),
                queued = self.sent.len(),
                "no PUBACK for {} ms",
                self.cfg.ack_timeout_ms
            );
            self.last_ack = Instant::now();
            self.kill.notify_waiters();
        }
        Ok(())
    }

    /// Send the next part of the backlog if there is room.
    async fn pump(&mut self) -> anyhow::Result<()> {
        if !self.ready || !self.bf.active {
            return Ok(());
        }
        let window = self.cfg.backfill_window;
        if self.bf.exhausted {
            if self.bf.outstanding == 0 {
                self.store.ack(std::mem::take(&mut self.to_ack));
                info!(
                    rows = self.bf.rows,
                    messages = self.bf.messages,
                    ms = self
                        .bf
                        .started
                        .map(|t| t.elapsed().as_millis() as u64)
                        .unwrap_or(0),
                    "backfill done"
                );
                self.bf.active = false;
            }
            return Ok(());
        }
        if self.bf.outstanding > window / 2 {
            return Ok(());
        }
        let mut limit = if self.sp {
            self.cfg.backfill_chunk
        } else {
            window - self.bf.outstanding
        };
        if self.cfg.backfill_rate > 0 {
            let elapsed = self
                .bf
                .started
                .map(|t| t.elapsed().as_secs_f64())
                .unwrap_or(0.0);
            let allowed = (self.cfg.backfill_rate as f64 * elapsed) as i64 - self.bf.rows as i64;
            // Sparkplug: wait for a whole chunk, so a message still carries many values per device.
            if allowed <= 0 || (self.sp && allowed < limit as i64) {
                return Ok(());
            }
            limit = limit.min(allowed as usize);
        }
        let rows: Vec<Stored> = self
            .store
            .fetch(self.bf.cursor, self.bf.before, limit)
            .await?;
        let Some(last) = rows.last() else {
            self.bf.exhausted = true;
            return Ok(());
        };
        self.bf.cursor = last.id;
        self.publish(rows.into_iter().map(|r| (r.sample, r.id)).collect(), true)
            .await
    }
}
