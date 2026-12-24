//! The lab's data model: one sample of one UNS tag, and the two ways it goes over MQTT.
//!
//! * JSON: one message per sample on its full UNS topic,
//!   `labpharma/sg01/adc-suite-1/conjugation/cr-101/tic-101/pv` with `{"v":37.1,"q":"good","t":1798000000000}`.
//! * Sparkplug B: one DDATA message per device with every metric that changed, by alias after the
//!   DBIRTH. The metric name is the same path below the area, so both formats give the historian the
//!   same tag names.

pub mod sparkplug {
    #![allow(clippy::all)]
    include!(concat!(env!("OUT_DIR"), "/org.eclipse.tahu.protobuf.rs"));
}

pub mod security;

use serde::{Deserialize, Serialize};

/// OPC UA quality folded to the three classes a historian keeps (Sparkplug/Ignition integers).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Good,
    Uncertain,
    Bad,
}

impl Quality {
    pub fn code(self) -> i16 {
        match self {
            Quality::Good => 192,
            Quality::Uncertain => 64,
            Quality::Bad => 0,
        }
    }
    pub fn from_code(c: i64) -> Quality {
        match c {
            192.. => Quality::Good,
            64..=191 => Quality::Uncertain,
            _ => Quality::Bad,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Bool(bool),
    Int(i64),
    F64(f64),
    Str(String),
    /// No value: OPC UA sends a Bad value without one. Kept so the quality is not lost.
    Null,
}

/// One value of one tag. `path` is relative to the area: `conjugation/cr-101/tic-101/pv`.
#[derive(Debug, Clone)]
pub struct Sample {
    pub tag: u32,
    pub value: Value,
    pub quality: Quality,
    /// Source timestamp, ms since the Unix epoch (from the DCS or, for Modbus, the poll).
    pub source_ms: i64,
}

#[derive(Serialize, Deserialize)]
pub struct JsonPayload {
    pub v: Value,
    pub q: Quality,
    pub t: i64,
    /// Store-and-forward: a stored value sent after an outage, not the tag's current value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub h: bool,
}

/// The tag model shared by edge and historian.
#[derive(Debug, Clone)]
pub struct TagDef {
    /// Path below the area, e.g. `conjugation/cr-101/tic-101/pv`.
    pub path: String,
    /// Sparkplug device: the second path segment (`cr-101`).
    pub device: String,
    pub unit: Option<String>,
    /// Sparkplug datatype code (dt::*), declared in the UNS model.
    pub datatype: u32,
}

pub fn datatype_named(name: Option<&str>) -> u32 {
    match name.unwrap_or("double") {
        "string" => dt::STRING,
        "bool" => dt::BOOLEAN,
        "int" => dt::INT64,
        _ => dt::DOUBLE,
    }
}

pub fn device_of(path: &str) -> String {
    path.split('/').nth(1).unwrap_or("unknown").to_string()
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Sparkplug B datatype codes used here.
pub mod dt {
    pub const INT32: u32 = 3;
    pub const INT64: u32 = 4;
    pub const UINT64: u32 = 8;
    pub const DOUBLE: u32 = 10;
    pub const BOOLEAN: u32 = 11;
    pub const STRING: u32 = 12;
}

use sparkplug::payload::{Metric, PropertySet, PropertyValue, metric, property_value};

pub fn datatype_of(v: &Value) -> u32 {
    match v {
        Value::Bool(_) => dt::BOOLEAN,
        Value::Int(_) => dt::INT64,
        Value::F64(_) => dt::DOUBLE,
        Value::Str(_) => dt::STRING,
        Value::Null => dt::DOUBLE,
    }
}

/// The metric value; None for Value::Null, which goes as `is_null`.
pub fn metric_value(v: &Value) -> Option<metric::Value> {
    Some(match v {
        Value::Bool(b) => metric::Value::BooleanValue(*b),
        Value::Int(i) => metric::Value::LongValue(*i as u64),
        Value::F64(f) => metric::Value::DoubleValue(*f),
        Value::Str(s) => metric::Value::StringValue(s.clone()),
        Value::Null => return None,
    })
}

pub fn value_of(m: &Metric, datatype: u32) -> Option<Value> {
    if m.is_null == Some(true) {
        return Some(Value::Null);
    }
    Some(match m.value.as_ref()? {
        metric::Value::BooleanValue(b) => Value::Bool(*b),
        metric::Value::LongValue(l) if datatype == dt::INT64 => Value::Int(*l as i64),
        metric::Value::LongValue(l) => Value::Int(*l as i64),
        metric::Value::IntValue(i) => Value::Int(*i as i32 as i64),
        metric::Value::DoubleValue(f) => Value::F64(*f),
        metric::Value::FloatValue(f) => Value::F64(*f as f64),
        metric::Value::StringValue(s) => Value::Str(s.clone()),
        _ => return None,
    })
}

/// Quality as a Sparkplug property set (`Quality` = 192/64/0, the convention Ignition uses).
pub fn quality_props(q: Quality) -> PropertySet {
    PropertySet {
        keys: vec!["Quality".into()],
        values: vec![PropertyValue {
            r#type: Some(dt::INT32),
            is_null: None,
            value: Some(property_value::Value::IntValue(q.code() as u32)),
        }],
    }
}

pub fn quality_from_props(p: &Option<PropertySet>) -> Option<Quality> {
    let p = p.as_ref()?;
    let i = p.keys.iter().position(|k| k == "Quality")?;
    match p.values.get(i)?.value.as_ref()? {
        property_value::Value::IntValue(c) => Some(Quality::from_code(*c as i64)),
        property_value::Value::LongValue(c) => Some(Quality::from_code(*c as i64)),
        _ => None,
    }
}
