//! Bridge from the site broker (site operations zone) to the DMZ broker, run in the site zone so
//! every connection across the zone boundary starts on the plant side.
//!
//! * Up: every Sparkplug data message (N/D BIRTH, DATA, DEATH) of the group, QoS 1. A message is
//!   acknowledged to the site broker only after the DMZ broker has acknowledged it, so custody passes
//!   hop by hop and nothing is acknowledged that the next broker doesn't have. If the DMZ link drops,
//!   everything not yet acknowledged by the DMZ broker is sent again on the next connection
//!   (duplicates are possible; the historian drops exact copies).
//! * Host state: the edge publishes only while its primary host application (the historian) is
//!   online. The historian's STATE lives on the DMZ broker, so the bridge publishes it to the site
//!   broker, as online only while the DMZ link is up and the historian is online there. When the
//!   link drops, or the bridge dies (its will), the site sees the host offline and the edge keeps
//!   data in its journal instead of queueing it on the site broker.
//! * Down: only rebirth commands (an NCMD whose every metric is `Node Control/Rebirth` = true).
//!   Any other command is dropped and logged. Device commands (DCMD) are never subscribed.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use prost::Message;
use rumqttc::{AsyncClient, Event, LastWill, MqttOptions, Outgoing, Packet, Publish, QoS};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tracing::{info, warn};
use uns::sparkplug::Payload;
use uns::sparkplug::payload::metric::Value as MV;

fn env(k: &str, d: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| d.to_string())
}

enum Ev {
    SiteUp,
    SiteDown,
    SiteMsg(Publish),
    DmzUp(u64, AsyncClient),
    DmzDown(u64),
    DmzSent(u64, u16),
    DmzAcked(u64, u16),
    HostState(u64, bool),
    Command(u64, Publish),
}

fn options(id: &str, host_var: &str, port_var: &str, prefix: &str) -> anyhow::Result<MqttOptions> {
    let mut o = MqttOptions::new(
        id,
        env(host_var, "127.0.0.1"),
        env(port_var, "8883").parse()?,
    );
    o.set_keep_alive(Duration::from_secs(5));
    o.set_max_packet_size(1 << 20, 1 << 20);
    o.set_inflight(1000);
    let security = uns::security::mqtt_security(&mut o, prefix).map_err(|e| anyhow::anyhow!(e))?;
    info!(prefix, %security, "mqtt");
    Ok(o)
}

fn nodelay(el: &mut rumqttc::EventLoop) {
    let mut n = el.network_options();
    n.set_tcp_nodelay(true);
    el.set_network_options(n);
}

/// The site connection: one persistent session, acknowledged by hand.
async fn site_loop(mut el: rumqttc::EventLoop, ev: UnboundedSender<Ev>) {
    loop {
        match el.poll().await {
            Ok(Event::Incoming(Packet::ConnAck(_))) => {
                let _ = ev.send(Ev::SiteUp);
            }
            Ok(Event::Incoming(Packet::Publish(p))) => {
                let _ = ev.send(Ev::SiteMsg(p));
            }
            Ok(_) => {}
            Err(e) => {
                warn!("site mqtt: {e}");
                let _ = ev.send(Ev::SiteDown);
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

/// The DMZ connection: a new client per connection (generation), so nothing from a dropped
/// connection is taken for the current one; what it had in flight is resent by the main loop.
async fn dmz_loop(
    base: MqttOptions,
    subs: Vec<String>,
    state_topic: String,
    ev: UnboundedSender<Ev>,
) {
    let mut generation = 0u64;
    loop {
        generation += 1;
        let (client, mut el) = AsyncClient::new(base.clone(), 10_000);
        nodelay(&mut el);
        let mut up = false;
        let mut last_ack = Instant::now();
        let mut waiting = 0usize;
        loop {
            let r = tokio::select! {
                r = el.poll() => Some(r),
                _ = tokio::time::sleep(Duration::from_secs(1)) => None,
            };
            // No PUBACK for 10 s with messages in flight: the link is dead (a cut sends no RST).
            if waiting > 0 && last_ack.elapsed() > Duration::from_secs(10) {
                warn!(
                    generation,
                    "no PUBACK from the DMZ broker for 10 s: dropping the connection"
                );
                break;
            }
            let Some(r) = r else { continue };
            match r {
                Ok(Event::Incoming(Packet::ConnAck(_))) => {
                    for s in &subs {
                        let _ = client.subscribe(s.clone(), QoS::AtLeastOnce).await;
                    }
                    up = true;
                    last_ack = Instant::now();
                    info!(generation, "dmz connected");
                    let _ = ev.send(Ev::DmzUp(generation, client.clone()));
                }
                Ok(Event::Outgoing(Outgoing::Publish(pkid))) => {
                    if waiting == 0 {
                        last_ack = Instant::now();
                    }
                    waiting += 1;
                    let _ = ev.send(Ev::DmzSent(generation, pkid));
                }
                Ok(Event::Incoming(Packet::PubAck(a))) => {
                    waiting = waiting.saturating_sub(1);
                    last_ack = Instant::now();
                    let _ = ev.send(Ev::DmzAcked(generation, a.pkid));
                }
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    if p.topic == state_topic {
                        let online = std::str::from_utf8(&p.payload)
                            .ok()
                            .and_then(|s| {
                                let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
                                if s.contains("\"online\":true") {
                                    Some(true)
                                } else if s.contains("\"online\":false") {
                                    Some(false)
                                } else {
                                    None
                                }
                            })
                            .unwrap_or(false);
                        let _ = ev.send(Ev::HostState(generation, online));
                    } else {
                        let _ = ev.send(Ev::Command(generation, p));
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    warn!(generation, "dmz mqtt: {e}");
                    break;
                }
            }
        }
        if up {
            let _ = ev.send(Ev::DmzDown(generation));
        }
        drop(client);
        drop(el);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// A rebirth request and nothing else.
fn is_rebirth_only(payload: &[u8]) -> bool {
    Payload::decode(payload).is_ok_and(|p| {
        !p.metrics.is_empty()
            && p.metrics.iter().all(|m| {
                m.name.as_deref() == Some("Node Control/Rebirth")
                    && matches!(m.value, Some(MV::BooleanValue(true)))
            })
    })
}

struct Item {
    seq: u64,
    p: Publish,
    acked: bool,
}

#[derive(Default)]
struct Counters {
    forwarded: u64,
    resent: u64,
    commands: u64,
    commands_dropped: u64,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_target(false).init();
    let group = env("SPARKPLUG_GROUP", "labpharma-sg01");
    let host_id = env("PRIMARY_HOST", "historian");
    let id = env("BRIDGE_ID", "bridge");
    let g = format!("spBv1.0/{group}");
    let state_topic = format!("spBv1.0/STATE/{host_id}");
    let data_filters: Vec<String> = [
        "NBIRTH/+",
        "NDEATH/+",
        "NDATA/+",
        "DBIRTH/+/+",
        "DDEATH/+/+",
        "DDATA/+/+",
    ]
    .iter()
    .map(|t| format!("{g}/{t}"))
    .collect();
    let ncmd_prefix = format!("{g}/NCMD/");

    // Every STATE the bridge publishes on the site carries the timestamp of its will (Sparkplug: a
    // host's birth and death certificates share the timestamp).
    let will_ts = uns::now_ms();
    let state = |online: bool| format!(r#"{{"online":{online},"timestamp":{will_ts}}}"#);

    let mut so = options(&id, "SITE_MQTT_HOST", "SITE_MQTT_PORT", "SITE_")?;
    so.set_clean_session(false);
    so.set_manual_acks(true);
    so.set_last_will(LastWill::new(
        state_topic.clone(),
        state(false),
        QoS::AtLeastOnce,
        true,
    ));
    let (site, mut site_el) = AsyncClient::new(so, 10_000);
    nodelay(&mut site_el);
    let dmz_opts = options(&id, "DMZ_MQTT_HOST", "DMZ_MQTT_PORT", "DMZ_")?;

    let (tx, mut rx) = unbounded_channel::<Ev>();
    tokio::spawn(site_loop(site_el, tx.clone()));
    tokio::spawn(dmz_loop(
        dmz_opts,
        vec![format!("{ncmd_prefix}+"), state_topic.clone()],
        state_topic.clone(),
        tx.clone(),
    ));

    // Site messages not yet acknowledged to the site broker, in arrival order.
    let mut queue: VecDeque<Item> = VecDeque::new();
    let mut next_seq = 0u64;
    // Index into `queue` of the first item not yet handed to the current DMZ client.
    let mut next_send = 0usize;
    // Handed to the DMZ client, waiting for its packet id (in order), then for the PUBACK.
    let mut awaiting: VecDeque<u64> = VecDeque::new();
    let mut inflight: HashMap<u16, u64> = HashMap::new();
    let mut dmz: Option<(u64, AsyncClient)> = None;
    let mut site_up = false;
    let mut host_online = false;
    let mut published_state: Option<bool> = None;
    let mut c = Counters::default();
    let mut tick = tokio::time::interval(Duration::from_secs(10));
    let mut sent_before: std::collections::HashSet<u64> = Default::default();

    loop {
        let e = tokio::select! {
            e = rx.recv() => e,
            _ = tick.tick() => {
                info!(queued = queue.len(), dmz_inflight = inflight.len(), dmz_up = dmz.is_some(), host_online,
                      forwarded = c.forwarded, resent = c.resent, commands = c.commands,
                      commands_dropped = c.commands_dropped, "bridge");
                continue;
            }
        };
        let Some(e) = e else { break };
        match e {
            Ev::SiteUp => {
                site_up = true;
                published_state = None;
                for f in &data_filters {
                    let _ = site.subscribe(f.clone(), QoS::AtLeastOnce).await;
                }
                info!("site connected");
            }
            Ev::SiteDown => {
                // The site broker redelivers what we haven't acknowledged on the next connection.
                site_up = false;
                queue.clear();
                next_send = 0;
                awaiting.clear();
                inflight.clear();
            }
            Ev::SiteMsg(p) => {
                queue.push_back(Item {
                    seq: next_seq,
                    p,
                    acked: false,
                });
                next_seq += 1;
            }
            Ev::DmzUp(generation, client) => {
                dmz = Some((generation, client));
                next_send = 0;
                awaiting.clear();
                inflight.clear();
            }
            Ev::DmzDown(generation) => {
                if dmz.as_ref().is_some_and(|(g, _)| *g == generation) {
                    warn!(
                        unacked = queue.len(),
                        "dmz link down: resending on the next connection"
                    );
                    dmz = None;
                    next_send = 0;
                    awaiting.clear();
                    inflight.clear();
                }
            }
            Ev::DmzSent(generation, pkid) => {
                if dmz.as_ref().is_some_and(|(g, _)| *g == generation)
                    && let Some(seq) = awaiting.pop_front()
                {
                    inflight.insert(pkid, seq);
                }
            }
            Ev::DmzAcked(generation, pkid) => {
                if dmz.as_ref().is_some_and(|(g, _)| *g == generation)
                    && let Some(seq) = inflight.remove(&pkid)
                    && let Some(front) = queue.front().map(|i| i.seq)
                    && seq >= front
                {
                    let idx = (seq - front) as usize;
                    if let Some(it) = queue.get_mut(idx) {
                        it.acked = true;
                    }
                }
                // Acknowledge to the site in arrival order.
                while queue.front().is_some_and(|i| i.acked) {
                    let it = queue.pop_front().unwrap();
                    next_send = next_send.saturating_sub(1);
                    sent_before.remove(&it.seq);
                    if site_up {
                        let _ = site.ack(&it.p).await;
                    }
                    c.forwarded += 1;
                }
            }
            Ev::HostState(generation, online) => {
                if dmz.as_ref().is_some_and(|(g, _)| *g == generation) {
                    host_online = online;
                }
            }
            Ev::Command(generation, p) => {
                if dmz.as_ref().is_none_or(|(g, _)| *g != generation) {
                    continue;
                }
                let node = p.topic.strip_prefix(&ncmd_prefix).unwrap_or("");
                if !node.is_empty() && !node.contains('/') && is_rebirth_only(&p.payload) {
                    c.commands += 1;
                    info!(topic = %p.topic, "rebirth request forwarded to the site");
                    let _ = site.try_publish(
                        p.topic.clone(),
                        QoS::AtLeastOnce,
                        false,
                        p.payload.clone(),
                    );
                } else {
                    c.commands_dropped += 1;
                    warn!(topic = %p.topic, bytes = p.payload.len(), "command dropped: only rebirth requests go down");
                }
            }
        }

        // Hand what hasn't gone to the DMZ client yet.
        if let Some((_, client)) = &dmz {
            while next_send < queue.len() {
                let it = &queue[next_send];
                match client.try_publish(
                    it.p.topic.clone(),
                    QoS::AtLeastOnce,
                    false,
                    it.p.payload.clone(),
                ) {
                    Ok(()) => {
                        awaiting.push_back(it.seq);
                        if !sent_before.insert(it.seq) {
                            c.resent += 1;
                        }
                        next_send += 1;
                    }
                    // The client's request queue is full: hand the rest after its next PUBACKs.
                    Err(_) => break,
                }
            }
        }

        // The host state the edge should see on the site.
        let want = dmz.is_some() && host_online;
        if site_up && published_state != Some(want) {
            match site.try_publish(state_topic.clone(), QoS::AtLeastOnce, true, state(want)) {
                Ok(()) => {
                    info!(online = want, "host STATE published to the site");
                    published_state = Some(want);
                }
                Err(e) => warn!("site STATE publish: {e}"),
            }
        }
    }
    Ok(())
}
