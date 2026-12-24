//! OPC UA client: one subscription on the DCS, one monitored item per mapped parameter.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, anyhow};
use opcua::client::{ClientBuilder, DataChangeCallback, IdentityToken};
use opcua::crypto::SecurityPolicy;
use opcua::types::{
    DataValue, EndpointDescription, MessageSecurityMode, MonitoredItemCreateRequest,
    MonitoringMode, MonitoringParameters, NodeId, ReadValueId, TimestampsToReturn, UserTokenPolicy,
    UserTokenType, Variant,
};
use tokio::sync::mpsc::UnboundedSender;
use tracing::{info, warn};
use uns::{Quality, Sample, Value};

use crate::config::{Config, Model};
use crate::publish::Stats;

fn to_value(v: &Variant) -> Option<Value> {
    Some(match v {
        Variant::Double(f) => Value::F64(*f),
        Variant::Float(f) => Value::F64(*f as f64),
        Variant::Boolean(b) => Value::Bool(*b),
        Variant::Int32(i) => Value::Int(*i as i64),
        Variant::Int64(i) => Value::Int(*i),
        Variant::UInt32(i) => Value::Int(*i as i64),
        Variant::String(s) => Value::Str(s.as_ref().to_string()),
        // A Bad value comes without one (OPC UA servers send null): keep the sample for its quality.
        Variant::Empty => Value::Null,
        _ => return None,
    })
}

pub fn to_sample(tag: u32, dv: &DataValue) -> Option<Sample> {
    let status = dv.status.unwrap_or_default();
    let quality = if status.is_good() {
        Quality::Good
    } else if status.is_uncertain() {
        Quality::Uncertain
    } else {
        Quality::Bad
    };
    let source_ms = dv
        .source_timestamp
        .as_ref()
        .map(|t| t.as_chrono().timestamp_millis())
        .unwrap_or_else(uns::now_ms);
    let value = dv.value.as_ref().and_then(to_value)?;
    Some(Sample {
        tag,
        value,
        quality,
        source_ms,
    })
}

pub async fn run(
    cfg: Config,
    model: Model,
    tx: UnboundedSender<Sample>,
    stats: Stats,
) -> anyhow::Result<()> {
    // OPCUA_SECURITY=sign-encrypt: Basic256Sha256 with SignAndEncrypt, the edge's own certificate
    // from OPCUA_PKI (own/, private/), the DCS certificate trusted only if it is in OPCUA_PKI/trusted,
    // and a username (OPCUA_USER, OPCUA_PASSWORD_FILE). Otherwise security mode None, anonymous
    // (parts 1 to 3).
    let secure = std::env::var("OPCUA_SECURITY").is_ok_and(|v| v == "sign-encrypt");
    let builder = ClientBuilder::new()
        .application_name("pharma-uns-lab edge")
        .application_uri("urn:pharma-uns-lab:edge")
        .session_retry_limit(-1);
    let builder = if secure {
        builder
            .pki_dir(std::env::var("OPCUA_PKI").unwrap_or_else(|_| "/pki".into()))
            .create_sample_keypair(false)
            .trust_server_certs(false)
            .verify_server_certs(true)
    } else {
        builder
            .pki_dir(std::env::temp_dir().join("pharma-uns-lab-pki"))
            .create_sample_keypair(true)
            .trust_server_certs(true)
    };
    let mut client = builder
        .client()
        .map_err(|e| anyhow!("opc ua client config: {e:?}"))?;
    let (endpoint, identity): (EndpointDescription, IdentityToken) = if secure {
        let user = std::env::var("OPCUA_USER").context("OPCUA_USER")?;
        let pw_file = std::env::var("OPCUA_PASSWORD_FILE").context("OPCUA_PASSWORD_FILE")?;
        let pw = uns::security::secret_file(&pw_file).map_err(|e| anyhow!(e))?;
        (
            (
                cfg.opcua_endpoint.as_str(),
                SecurityPolicy::Basic256Sha256.to_uri(),
                MessageSecurityMode::SignAndEncrypt,
                UserTokenPolicy {
                    token_type: UserTokenType::UserName,
                    ..Default::default()
                },
            )
                .into(),
            IdentityToken::UserName(user, pw.into()),
        )
    } else {
        (
            (
                cfg.opcua_endpoint.as_str(),
                "None",
                MessageSecurityMode::None,
                UserTokenPolicy::anonymous(),
            )
                .into(),
            IdentityToken::Anonymous,
        )
    };
    info!(
        security = if secure {
            "Basic256Sha256 SignAndEncrypt, username"
        } else {
            "None, anonymous"
        },
        "opc ua"
    );

    // The simulator may still be starting: retry the first connection.
    let (session, event_loop) = loop {
        match client
            .connect_to_matching_endpoint(endpoint.clone(), identity.clone())
            .await
        {
            Ok(s) => break s,
            Err(e) => {
                warn!("opc ua connect to {}: {e}; retrying", cfg.opcua_endpoint);
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    };
    let handle = event_loop.spawn();
    session.wait_for_connection().await;
    let ns = session
        .get_namespace_index(&cfg.opcua_ns_uri)
        .await
        .context("namespace index of the DCS")?;

    let by_node: HashMap<NodeId, u32> = model
        .opcua
        .iter()
        .map(|(s, tag)| (NodeId::new(ns, s.as_str()), *tag))
        .collect();
    let lookup = by_node.clone();
    // The first value of each item is the snapshot at subscribe time, not a change: keep it out of the delay stats.
    let mut seen = vec![false; model.tags.len()];
    let sub = session
        .create_subscription(
            Duration::from_millis(cfg.publish_ms),
            60,
            10,
            // async-opcua refuses arrays over 1,000 entries by default, so a publish with more data
            // changes than that drops the session. Cap it; the server sends the rest at once
            // (MoreNotifications).
            cfg.max_notifications,
            0,
            true,
            DataChangeCallback::new(move |dv, item| {
                let now = uns::now_ms();
                if let Some(tag) = lookup.get(&item.item_to_monitor().node_id) {
                    if let Some(s) = to_sample(*tag, &dv) {
                        if std::mem::replace(&mut seen[*tag as usize], true) {
                            stats.source_to_edge(now - s.source_ms);
                        }
                        let _ = tx.send(s);
                    }
                }
            }),
        )
        .await
        .context("create subscription")?;

    let items: Vec<MonitoredItemCreateRequest> = by_node
        .keys()
        .map(|nid| {
            MonitoredItemCreateRequest::new(
                ReadValueId::from(nid.clone()),
                MonitoringMode::Reporting,
                MonitoringParameters {
                    sampling_interval: 0.0,
                    queue_size: 10,
                    discard_oldest: true,
                    ..Default::default()
                },
            )
        })
        .collect();
    // Servers cap items per call; create them in chunks.
    let mut created = 0usize;
    for chunk in items.chunks(1000) {
        let res = session
            .create_monitored_items(sub, TimestampsToReturn::Both, chunk.to_vec())
            .await
            .context("create monitored items")?;
        created += res
            .iter()
            .filter(|r| r.result.status_code.is_good())
            .count();
    }
    info!(
        ns,
        subscription = sub,
        monitored = created,
        of = by_node.len(),
        "opc ua subscribed"
    );
    handle.await?;
    Err(anyhow!("opc ua session ended"))
}
