"""Security probes for the qualification run (tools/oq.py). One JSON result per line on stdout.

Run inside a service's network namespace (`docker run --network container:<service> ...`) so a probe
reaches exactly what that container reaches.

  probe.py tcp HOST:PORT ...                  connect to each; open / refused / timeout / unreachable
  probe.py mqtt connect|publish|subscribe     MQTT 5 over TLS; reports CONNACK / PUBACK / SUBACK reason codes
  probe.py listen TOPIC SECONDS               subscribe and report what arrives (MQTT options as above)
  probe.py opcua connect|write                OPC UA session attempt, optionally a write
"""

from __future__ import annotations

import argparse
import asyncio
import errno
import json
import socket
import ssl
import sys
import time


def emit(**kw) -> None:
    print(json.dumps(kw), flush=True)


# ---- TCP ----------------------------------------------------------------------------------------

async def tcp_one(target: str, timeout: float) -> dict:
    host, port = target.rsplit(":", 1)
    try:
        r, w = await asyncio.wait_for(asyncio.open_connection(host, int(port)), timeout)
        w.close()
        return {"target": target, "result": "open"}
    except asyncio.TimeoutError:
        return {"target": target, "result": "timeout"}
    except ConnectionRefusedError:
        return {"target": target, "result": "refused"}
    except socket.gaierror:
        return {"target": target, "result": "unresolved"}
    except OSError as e:
        res = {errno.ENETUNREACH: "unreachable", errno.EHOSTUNREACH: "unreachable"}.get(e.errno, f"error {e.errno}")
        return {"target": target, "result": res}


async def tcp(targets: list[str], timeout: float) -> None:
    for r in await asyncio.gather(*(tcp_one(t, timeout) for t in targets)):
        emit(**r)


# ---- MQTT ---------------------------------------------------------------------------------------

def mqtt_client(a):
    import paho.mqtt.client as mqtt

    c = mqtt.Client(mqtt.CallbackAPIVersion.VERSION2, client_id=a.client_id, protocol=mqtt.MQTTv5)
    if a.ca:
        ctx = ssl.create_default_context(cafile=a.ca)
        if a.cert:
            ctx.load_cert_chain(a.cert, a.key)
        c.tls_set_context(ctx)
    if a.user is not None:
        pw = open(a.password_file).read().strip() if a.password_file else (a.password or "")
        c.username_pw_set(a.user, pw)
    return c


def mqtt_run(a) -> None:
    out: dict = {"action": a.action, "user": a.user, "cert": bool(a.cert)}
    done = {"connack": None, "ack": None, "messages": []}
    c = mqtt_client(a)

    def on_connect(client, userdata, flags, rc, props):
        done["connack"] = str(rc)
        if rc.is_failure:
            return
        if a.action == "publish":
            payload = bytes.fromhex(a.payload_hex) if a.payload_hex else b"probe"
            client.publish(a.topic, payload, qos=1, retain=a.retain)
        elif a.action in ("subscribe", "listen"):
            client.subscribe(a.topic, qos=1)

    def on_publish(client, userdata, mid, rc, props):
        done["ack"] = str(rc)

    def on_subscribe(client, userdata, mid, rcs, props):
        done["ack"] = ",".join(str(r) for r in rcs)

    def on_message(client, userdata, msg):
        done["messages"].append({"topic": msg.topic, "bytes": len(msg.payload), "hex": msg.payload.hex()[:400]})

    def on_disconnect(client, userdata, flags, rc, props):
        done.setdefault("disconnect", str(rc))

    c.on_connect, c.on_publish, c.on_subscribe, c.on_message, c.on_disconnect = (
        on_connect, on_publish, on_subscribe, on_message, on_disconnect)
    try:
        c.connect(a.host, a.port, keepalive=10)
    except ssl.SSLError as e:
        emit(**out, result="tls_refused", detail=type(e).__name__ + ": " + str(e)[:200])
        return
    except (ConnectionRefusedError, OSError) as e:
        emit(**out, result="tcp_failed", detail=str(e)[:200])
        return
    c.loop_start()
    deadline = time.time() + (a.seconds if a.action == "listen" else 8)
    while time.time() < deadline:
        if a.action != "listen" and done["connack"] is not None and (a.action == "connect" or done["ack"] is not None
                                                                     or "disconnect" in done or done["connack"] != "Success"):
            break
        time.sleep(0.1)
    time.sleep(0.3)
    c.loop_stop()
    try:
        c.disconnect()
    except Exception:
        pass
    if done["connack"] is None:
        # The TLS handshake can fail after connect() returns (client certificate checked late).
        emit(**out, result="no_connack", disconnect=done.get("disconnect"))
        return
    emit(**out, result="connected" if done["connack"] == "Success" else "refused", connack=done["connack"],
         ack=done["ack"], disconnect=done.get("disconnect"), messages=done["messages"])


# ---- OPC UA -------------------------------------------------------------------------------------

async def opcua_run(a) -> None:
    from asyncua import Client, ua

    c = Client(a.url, timeout=8)
    c.application_uri = "urn:pharma-uns-lab:edge" if a.app_uri is None else a.app_uri
    out: dict = {"action": a.action, "security": a.security, "user": a.user}
    try:
        if a.security == "sign-encrypt":
            await c.set_security_string(f"Basic256Sha256,SignAndEncrypt,{a.cert},{a.key},{a.server_cert}")
        if a.user is not None:
            c.set_user(a.user)
            c.set_password(open(a.password_file).read().strip() if a.password_file else (a.password or ""))
        await c.connect()
    except Exception as e:
        emit(**out, result="refused", detail=f"{type(e).__name__}: {str(e)[:200]}")
        return
    res = {"result": "connected"}
    try:
        if a.action == "write":
            ns = await c.get_namespace_index("urn:pharma-uns-lab:dcs-sim")
            node = c.get_node(ua.NodeId(a.node, ns))
            before = await node.read_value()
            try:
                await node.write_value(float(a.value), ua.VariantType.Double)
                res["write"] = "accepted"
            except Exception as e:
                res["write"] = f"{type(e).__name__}: {str(e)[:150]}"
            res["value_before"] = before
            res["value_after"] = await node.read_value()
    finally:
        await c.disconnect()
    emit(**out, **res)


def main() -> None:
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    t = sub.add_parser("tcp")
    t.add_argument("targets", nargs="+")
    t.add_argument("--timeout", type=float, default=2.0)
    for name in ("mqtt", "listen"):
        m = sub.add_parser(name)
        if name == "mqtt":
            m.add_argument("action", choices=["connect", "publish", "subscribe"])
            m.add_argument("--topic", default="")
        else:
            m.add_argument("topic")
            m.add_argument("seconds", type=float)
        m.add_argument("--host", required=True)
        m.add_argument("--port", type=int, default=8883)
        m.add_argument("--ca")
        m.add_argument("--cert")
        m.add_argument("--key")
        m.add_argument("--user")
        m.add_argument("--password")
        m.add_argument("--password-file")
        m.add_argument("--client-id", default="probe")
        m.add_argument("--payload-hex")
        m.add_argument("--retain", action="store_true")
    o = sub.add_parser("opcua")
    o.add_argument("action", choices=["connect", "write"])
    o.add_argument("--url", required=True)
    o.add_argument("--security", choices=["none", "sign-encrypt"], default="none")
    o.add_argument("--cert")
    o.add_argument("--key")
    o.add_argument("--server-cert")
    o.add_argument("--app-uri")
    o.add_argument("--user")
    o.add_argument("--password")
    o.add_argument("--password-file")
    o.add_argument("--node", default="")
    o.add_argument("--value", default="0")
    a = ap.parse_args()
    if a.cmd == "tcp":
        asyncio.run(tcp(a.targets, a.timeout))
    elif a.cmd == "mqtt":
        mqtt_run(a)
    elif a.cmd == "listen":
        a.action = "listen"
        mqtt_run(a)
    else:
        asyncio.run(opcua_run(a))


if __name__ == "__main__":
    sys.exit(main())
