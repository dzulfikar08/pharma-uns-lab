//! MQTT TLS and login from the environment, shared by the edge, the bridge and the historian.
//!
//! With `<P>MQTT_CA` set, the connection is TLS: the broker's certificate must chain to that CA
//! and name the host the client connects to, and `<P>MQTT_CERT`/`<P>MQTT_KEY` (PEM) are presented as
//! the client certificate. `<P>MQTT_USER` and `<P>MQTT_PASSWORD_FILE` are the login. Without
//! `<P>MQTT_CA` the connection is plain TCP, as in parts 1 to 3. `<P>` is "" for one connection, or
//! `SITE_`/`DMZ_` for the bridge.

use rumqttc::{MqttOptions, TlsConfiguration, Transport};

fn var(prefix: &str, k: &str) -> Option<String> {
    std::env::var(format!("{prefix}{k}"))
        .ok()
        .filter(|v| !v.is_empty())
}

fn read(path: &str) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{path}: {e}"))
}

/// A secret from a file (trailing newline removed).
pub fn secret_file(path: &str) -> Result<String, String> {
    let s = String::from_utf8(read(path)?).map_err(|_| format!("{path}: not UTF-8"))?;
    Ok(s.trim_end_matches(['\r', '\n']).to_string())
}

/// Applies TLS and the login to `o`. Returns a description for the log (no secrets).
pub fn mqtt_security(o: &mut MqttOptions, prefix: &str) -> Result<String, String> {
    let mut desc = Vec::new();
    if let Some(ca) = var(prefix, "MQTT_CA") {
        let client_auth = match (var(prefix, "MQTT_CERT"), var(prefix, "MQTT_KEY")) {
            (Some(c), Some(k)) => Some((read(&c)?, read(&k)?)),
            (None, None) => None,
            _ => {
                return Err(format!(
                    "{prefix}MQTT_CERT and {prefix}MQTT_KEY go together"
                ));
            }
        };
        desc.push(if client_auth.is_some() {
            "tls, client certificate"
        } else {
            "tls"
        });
        o.set_transport(Transport::Tls(TlsConfiguration::Simple {
            ca: read(&ca)?,
            alpn: None,
            client_auth,
        }));
    } else {
        desc.push("plain tcp");
    }
    if let Some(user) = var(prefix, "MQTT_USER") {
        let pw = match var(prefix, "MQTT_PASSWORD_FILE") {
            Some(f) => secret_file(&f)?,
            None => {
                return Err(format!(
                    "{prefix}MQTT_USER needs {prefix}MQTT_PASSWORD_FILE"
                ));
            }
        };
        o.set_credentials(user, pw);
        desc.push("login");
    }
    Ok(desc.join(", "))
}
