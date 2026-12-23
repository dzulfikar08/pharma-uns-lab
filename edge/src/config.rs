use std::collections::HashMap;

use anyhow::{Context, bail};
use serde::Deserialize;
use uns::TagDef;

#[derive(Debug, Clone)]
pub struct Config {
    pub format: String,
    pub units: u32,
    /// Energy meters on the Modbus server: one per unit for the first METERS units (Modbus ids stop at 247).
    pub meters: u32,
    pub uns_file: String,
    pub opcua_endpoint: String,
    pub opcua_ns_uri: String,
    pub modbus_addr: String,
    pub mqtt_host: String,
    pub mqtt_port: u16,
    pub publish_ms: u64,
    pub max_notifications: u32,
    pub modbus_poll_ms: u64,
    pub edge_node: String,
    /// Store-and-forward journal (SQLite file), its `synchronous` setting and how long delivered rows are kept.
    pub store_path: String,
    pub store_sync: String,
    pub retain_s: u64,
    /// After an outage: `live-first` publishes live data at once and the backlog beside it (flagged
    /// historical); `in-order` holds live data until the backlog is out.
    pub backfill: String,
    /// Backlog messages in flight at once, and rows read from the journal per fetch.
    pub backfill_window: usize,
    pub backfill_chunk: usize,
    /// Backlog samples per second, at most (0 = as fast as the broker acknowledges). A PUBACK only
    /// means the broker has the message: faster than the historian takes it, the broker's queue for
    /// the historian fills and the rest is dropped.
    pub backfill_rate: u64,
    /// Sparkplug primary host application id: publish only while its STATE is online ("" = don't wait).
    pub primary_host: String,
    /// No PUBACK for this long with messages in flight: treat the link as dead and reconnect.
    pub ack_timeout_ms: u64,
}

fn env(k: &str, d: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| d.to_string())
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let c = Config {
            format: env("FORMAT", "json"),
            units: env("UNITS", "1").parse()?,
            meters: 0,
            uns_file: env("UNS_FILE", "config/uns.yaml"),
            opcua_endpoint: env("OPCUA_ENDPOINT", "opc.tcp://127.0.0.1:4840/dcs"),
            opcua_ns_uri: env("OPCUA_NS_URI", "urn:pharma-uns-lab:dcs-sim"),
            modbus_addr: env("MODBUS_ADDR", "127.0.0.1:5020"),
            mqtt_host: env("MQTT_HOST", "127.0.0.1"),
            mqtt_port: env("MQTT_PORT", "1883").parse()?,
            publish_ms: env("PUBLISH_MS", "250").parse()?,
            max_notifications: env("MAX_NOTIFICATIONS", "500").parse()?,
            modbus_poll_ms: env("MODBUS_POLL_MS", "1000").parse()?,
            edge_node: env("EDGE_NODE", "edge-adc1"),
            store_path: env("STORE_PATH", "data/journal.db"),
            store_sync: env("STORE_SYNC", "NORMAL"),
            retain_s: env("RETAIN_S", "7200").parse()?,
            backfill: env("BACKFILL", "live-first"),
            backfill_window: env("BACKFILL_WINDOW", "200").parse()?,
            backfill_chunk: env("BACKFILL_CHUNK", "20000").parse()?,
            backfill_rate: env("BACKFILL_RATE", "10000").parse()?,
            primary_host: env("PRIMARY_HOST", "historian"),
            ack_timeout_ms: env("ACK_TIMEOUT_MS", "10000").parse()?,
        };
        let mut c = c;
        c.meters = env("METERS", &c.units.min(50).to_string()).parse()?;
        if c.meters > 247 {
            bail!("METERS must be at most 247 (Modbus device ids)");
        }
        if c.format != "json" && c.format != "sparkplug" {
            bail!("FORMAT must be json or sparkplug, got {}", c.format);
        }
        if c.backfill != "live-first" && c.backfill != "in-order" {
            bail!(
                "BACKFILL must be live-first or in-order, got {}",
                c.backfill
            );
        }
        Ok(c)
    }
}

#[derive(Deserialize)]
struct UnsFile {
    enterprise: String,
    site: String,
    area: String,
    opcua_tags: Vec<OpcTemplate>,
    modbus_tags: Vec<ModbusTemplate>,
}

#[derive(Deserialize)]
struct OpcTemplate {
    node: String,
    path: String,
    unit: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize)]
struct ModbusTemplate {
    register: u16,
    path: String,
    unit: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ModbusTag {
    pub device: u8,
    pub register: u16,
    pub tag: u32,
}

/// Every tag of the run, numbered; tag ids index `tags`.
#[derive(Debug, Clone)]
pub struct Model {
    /// `labpharma/sg01/adc-suite-1`
    pub prefix: String,
    /// Sparkplug group id: `labpharma-sg01`
    pub group: String,
    pub tags: Vec<TagDef>,
    /// DCS node string id -> tag id
    pub opcua: HashMap<String, u32>,
    pub modbus: Vec<ModbusTag>,
}

fn fill(t: &str, n: u32) -> String {
    t.replace("{cr}", &(100 + n).to_string())
        .replace("{uf}", &(200 + n).to_string())
        .replace("{n}", &n.to_string())
}

impl Model {
    pub fn load(cfg: &Config) -> anyhow::Result<Self> {
        let f: UnsFile = serde_yaml::from_str(
            &std::fs::read_to_string(&cfg.uns_file)
                .with_context(|| format!("read {}", cfg.uns_file))?,
        )?;
        let mut tags = Vec::new();
        let mut opcua = HashMap::new();
        let mut modbus = Vec::new();
        for n in 1..=cfg.units {
            for t in &f.opcua_tags {
                let path = fill(&t.path, n);
                opcua.insert(fill(&t.node, n), tags.len() as u32);
                tags.push(TagDef {
                    device: uns::device_of(&path),
                    path,
                    unit: t.unit.clone(),
                    datatype: uns::datatype_named(t.kind.as_deref()),
                });
            }
            for t in f.modbus_tags.iter().filter(|_| n <= cfg.meters) {
                let path = fill(&t.path, n);
                modbus.push(ModbusTag {
                    device: n as u8,
                    register: t.register,
                    tag: tags.len() as u32,
                });
                tags.push(TagDef {
                    device: uns::device_of(&path),
                    path,
                    unit: t.unit.clone(),
                    datatype: uns::dt::DOUBLE,
                });
            }
        }
        Ok(Model {
            prefix: format!("{}/{}/{}", f.enterprise, f.site, f.area),
            group: format!("{}-{}", f.enterprise, f.site),
            tags,
            opcua,
            modbus,
        })
    }
}
