#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pyyaml>=6"]
# ///
"""Qualification run for the DCS-to-historian interface (Parts 3 and 4).

    uv run tools/oq.py                  # build from HEAD, run IQ, security and OQ, write the evidence
    uv run tools/oq.py --render         # only render docs/validation/spec.md from validation/spec.yaml
    EDGE_IMAGE=pharma-uns-lab-edge:part1 uv run tools/oq.py --phases baseline,cut   # negative control (Part 3)
    uv run tools/oq.py --security-negative part3   # the security tests against the Part 3 stack (negative control)

One continuous run on a fresh stack: installation checks, the security tests (zones, MQTT and OPC UA
logins and permissions, the command path), a baseline, then a 10-minute link cut at the edge, a
10-minute cut of the DMZ link, restarts of both brokers, a 5-minute historian outage, a bridge kill,
an edge kill during a cut, and the edge clock set 5 s ahead, in that order. Tests are defined in
validation/spec.yaml; the checks are below, keyed by test id. Evidence goes to
docs/validation/runs/<run id>/ with a SHA-256 manifest. A run from a dirty working tree is marked
"not for record" and fails IQ-01. Needs pki/ and secrets/ (tools/pki.sh).
"""

from __future__ import annotations

import argparse
import csv
import datetime as dt
import gzip
import hashlib
import io
import json
import os
import platform
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parent.parent
SPEC_PATH = ROOT / "validation" / "spec.yaml"
EDGE = "pharma-uns-lab-edge-1"
HISTORIAN = "pharma-uns-lab-historian-1"
BRIDGE = "pharma-uns-lab-bridge-1"
NET = "pharma-uns-lab_site"       # the edge's uplink
NET_DMZ = "pharma-uns-lab_dmz"    # the bridge's link to the DMZ
DEFAULT_EDGE_IMAGE = "pharma-uns-lab-edge"
PROBE_IMAGE = "pharma-uns-lab-probe"
ANSI = re.compile(r"\x1b\[[0-9;]*m")
ALL_PHASES = ["baseline", "cut", "dmzcut", "broker", "historian", "bridgekill", "edgekill", "clock"]
GROUP, NODE, HOST_ID = "labpharma-sg01", "edge-adc1", "historian"
# A fabricated reactor temperature: the security tests try to inject it; it must never be stored.
FAKE_TAG, FAKE_VALUE = "conjugation/cr-101/tic-101/pv", 999.25

CLASS = {("H", "H"): 1, ("H", "M"): 1, ("H", "L"): 2, ("M", "H"): 1, ("M", "M"): 2, ("M", "L"): 3,
         ("L", "H"): 2, ("L", "M"): 3, ("L", "L"): 3}
PRIORITY = {(1, "L"): "H", (1, "M"): "H", (1, "H"): "M", (2, "L"): "H", (2, "M"): "M", (2, "H"): "L",
            (3, "L"): "M", (3, "M"): "L", (3, "H"): "L"}


def load_spec() -> dict:
    return yaml.safe_load(SPEC_PATH.read_text())


# ---------------------------------------------------------------- shell, docker, database

def run(cmd: list[str], env: dict | None = None, check: bool = True, input: str | None = None) -> subprocess.CompletedProcess:
    full = {**os.environ, **(env or {})}
    p = subprocess.run(cmd, cwd=ROOT, env=full, input=input, capture_output=True, text=True)
    if check and p.returncode != 0:
        raise RuntimeError(f"{' '.join(cmd)} failed ({p.returncode}): {p.stderr.strip()[-2000:]}")
    return p


def out(cmd: list[str], **kw) -> str:
    return run(cmd, **kw).stdout.strip()


def psql(sql: str) -> list[list[str]]:
    o = out(["docker", "compose", "exec", "-T", "db", "psql", "-X", "-q", "-U", "postgres", "-d", "historian",
             "--csv", "-t", "-v", "ON_ERROR_STOP=1", "-c", sql])
    return list(csv.reader(io.StringIO(o)))


def psql1(sql: str) -> str | None:
    rows = psql(sql)
    return rows[0][0] if rows and rows[0] and rows[0][0] != "" else None


def secret(name: str) -> str:
    return (ROOT / "secrets" / f"{name}.pw").read_text().strip()


def psql_as(user: str, password: str, sql: str) -> subprocess.CompletedProcess:
    """Run SQL over TCP as `user` (the password goes through the environment, never the command line).

    It connects to the database container's network address, not to 127.0.0.1: the image trusts
    loopback connections without a password, which would test nothing."""
    nets = json.loads(out(["docker", "inspect", "--format", "{{json .NetworkSettings.Networks}}", "pharma-uns-lab-db-1"]))
    ip = next(iter(nets.values()))["IPAddress"]
    return run(["docker", "compose", "exec", "-T", "-e", "PGPASSWORD", "db", "psql", "-X", "-h", ip,
                "-U", user, "-d", "historian", "-v", "ON_ERROR_STOP=1", "-c", sql], env={"PGPASSWORD": password}, check=False)


def psql_writer(sql: str) -> subprocess.CompletedProcess:
    """Run SQL over TCP as the historian's own role."""
    return psql_as("historian_writer", secret("pg-historian"), sql)


# ---------------------------------------------------------------- Sparkplug payloads for the probes

def _varint(n: int) -> bytes:
    b = bytearray()
    while True:
        x, n = n & 0x7F, n >> 7
        b.append(x | (0x80 if n else 0))
        if not n:
            return bytes(b)


def _field(num: int, wire: int, data: bytes) -> bytes:
    return _varint(num << 3 | wire) + (_varint(len(data)) + data if wire == 2 else data)


def sp_metric(name: str, *, boolean: bool | None = None, double: float | None = None, alias: int | None = None) -> bytes:
    import struct
    m = _field(1, 2, name.encode())
    if alias is not None:
        m += _field(2, 0, _varint(alias))
    if boolean is not None:
        m += _field(4, 0, _varint(11)) + _field(14, 0, _varint(int(boolean)))
    if double is not None:
        m += _field(4, 0, _varint(10)) + _field(13, 1, struct.pack("<d", double))
    return m


def sp_payload(*metrics: bytes, seq: int | None = None) -> str:
    p = _field(1, 0, _varint(int(time.time() * 1000)))
    for m in metrics:
        p += _field(2, 2, m)
    if seq is not None:
        p += _field(3, 0, _varint(seq))
    return p.hex()


REBIRTH = sp_metric("Node Control/Rebirth", boolean=True)


def now() -> dt.datetime:
    return dt.datetime.now(dt.timezone.utc)


def iso(t: dt.datetime) -> str:
    return t.strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"


def ms(t: dt.datetime) -> int:
    return int(t.timestamp() * 1000)


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def expected_tags(units: int) -> set[str]:
    m = yaml.safe_load((ROOT / "config" / "uns.yaml").read_text())
    tags = set()
    for n in range(1, units + 1):
        for t in m["opcua_tags"]:
            tags.add(t["path"].replace("{cr}", str(100 + n)).replace("{uf}", str(200 + n)).replace("{n}", str(n)))
    for n in range(1, min(units, 50) + 1):
        for t in m["modbus_tags"]:
            tags.add(t["path"].replace("{n}", str(n)))
    return tags


def node_to_tag(units: list[int]) -> dict[str, str]:
    m = yaml.safe_load((ROOT / "config" / "uns.yaml").read_text())
    out_ = {}
    for n in units:
        for t in m["opcua_tags"]:
            f = lambda s: s.replace("{cr}", str(100 + n)).replace("{uf}", str(200 + n)).replace("{n}", str(n))
            out_[f(t["node"])] = f(t["path"])
    return out_


# ---------------------------------------------------------------- security tests (Part 4)

# The topology the requirement allows (URS-13): flows between services, as (from, to, port).
# Everything else must be closed: other ports, other services, and anything outside the host.
ALLOWED_FLOWS = {
    ("edge", "dcs-sim", 4840), ("edge", "ems-sim", 5020), ("edge", "site-broker", 8883),
    ("bridge", "site-broker", 8883), ("bridge", "dmz-broker", 8883),
    ("historian", "dmz-broker", 8883), ("historian", "db", 5432),
    # Peers inside the control zone (no conduit involved).
    ("dcs-sim", "ems-sim", 5020), ("ems-sim", "dcs-sim", 4840),
}
SCAN_PORTS = [4840, 5020, 8883, 1883, 9010, 5432]
EGRESS = ["1.1.1.1:443", "8.8.8.8:53"]

PART4 = {
    "name": "part 4 (zoned)",
    "services": ["dcs-sim", "ems-sim", "edge", "site-broker", "bridge", "dmz-broker", "historian", "db"],
    "role": {},  # service -> role in ALLOWED_FLOWS (same names)
    "brokers": [  # (service, probe from, valid identity, password secret)
        ("site-broker", "edge", "edge", "mqtt-edge"),
        ("dmz-broker", "historian", "historian", "mqtt-historian"),
    ],
    "tls": True,
}
# The Part 3 stack, for the negative control: one broker on plain TCP, no logins, OPC UA None.
PART3 = {
    "name": "part 3 (flat)",
    "services": ["dcs-sim", "ems-sim", "edge", "broker", "historian", "db"],
    "role": {"broker": "site-broker"},
    "brokers": [("broker", "edge", None, None)],
    "tls": False,
}


class Security:
    """The security tests, run on a running stack. `r` is the Run (results, evidence, log)."""

    def __init__(self, r, topo: dict):
        self.r, self.t = r, topo

    def container(self, service: str) -> str:
        return f"pharma-uns-lab-{service}-1"

    def probe(self, service: str, *args: str) -> list[dict]:
        p = run(["docker", "run", "--rm", "-v", f"{ROOT}/pki:/pki:ro", "-v", f"{ROOT}/secrets:/secrets:ro",
                 "--network", f"container:{self.container(service)}", PROBE_IMAGE, *args], check=False)
        res = [json.loads(line) for line in p.stdout.splitlines() if line.startswith("{")]
        if not res:
            res = [{"result": "probe_error", "detail": (p.stderr or p.stdout)[-300:]}]
        return res

    def mqtt_args(self, broker: str, user: str | None, pw_secret: str | None, cert: str | None = "probe",
                  port: int | None = None, client_id: str = "probe") -> list[str]:
        a = ["--host", broker, "--client-id", client_id]
        if self.t["tls"] and port != 1883:
            a += ["--port", str(port or 8883), "--ca", "/pki/ca.crt"]
            if cert:
                a += ["--cert", f"/pki/{cert}.crt", "--key", f"/pki/{cert}.key"]
        else:
            a += ["--port", str(port or 1883)]
        if user is not None:
            a += ["--user", user] + (["--password-file", f"/secrets/{pw_secret}.pw"] if pw_secret else ["--password", "wrong-password"])
        return a

    def run_all(self) -> None:
        run(["docker", "build", "-q", "-t", PROBE_IMAGE, "probe"])
        self.r.mark("security tests: start")
        self.oq14()
        self.oq15()
        self.oq16()
        self.oq17()
        self.oq18()
        self.r.mark("security tests: end")

    # OQ-14: zones and conduits
    def oq14(self) -> None:
        nets: dict[str, dict[str, str]] = {}
        for svc in self.t["services"]:
            info = json.loads(out(["docker", "inspect", "--format", "{{json .NetworkSettings.Networks}}", self.container(svc)]))
            nets[svc] = {n.removeprefix("pharma-uns-lab_"): v["IPAddress"] for n, v in info.items()}
        role = lambda svc: self.t["role"].get(svc, svc)
        rows, violations, missing_allowed, egress_open = [], [], set(), []
        allowed_seen = set()
        for src in self.t["services"]:
            targets = [(dst, net, ip, port) for dst in self.t["services"] if dst != src
                       for net, ip in nets[dst].items() for port in SCAN_PORTS]
            res = self.probe(src, "tcp", *[f"{ip}:{port}" for _, _, ip, port in targets], *EGRESS, "--timeout", "2")
            by_target = {x.get("target"): x.get("result") for x in res}
            for dst, net, ip, port in targets:
                got = by_target.get(f"{ip}:{port}", "no result")
                flow = (role(src), role(dst), port)
                expect_open = flow in ALLOWED_FLOWS and net in nets[src]
                ok = (got == "open") == expect_open
                rows.append([src, dst, net, ip, port, got, "open" if expect_open else "closed", ok])
                if got == "open":
                    if expect_open:
                        allowed_seen.add(flow)
                    else:
                        violations.append(f"{src} -> {dst} {net}:{port}")
            for e in EGRESS:
                got = by_target.get(e, "no result")
                rows.append([src, "internet", "-", e.split(":")[0], int(e.split(":")[1]), got, "closed", got != "open"])
                if got == "open":
                    egress_open.append(f"{src} -> {e}")
        present = {role(s) for s in self.t["services"]}
        missing_allowed = {f for f in ALLOWED_FLOWS if f[0] in present and f[1] in present} - allowed_seen
        missing_allowed |= {f for f in ALLOWED_FLOWS if not (f[0] in present and f[1] in present)}
        ev = self.r.evidence_csv("oq-14-reachability.csv", ["from", "to", "network", "ip", "port", "result", "expected", "ok"], rows)
        ev2 = self.r.evidence("oq-14-networks.json", json.dumps(nets, indent=2))
        # A compact matrix for the report: open ports per (from, to).
        matrix: dict[tuple, list] = {}
        for src, dst, net, ip, port, got, exp, ok in rows:
            if got == "open":
                matrix.setdefault((src, dst), []).append(str(port))
        lines = ["| from \\ to | " + " | ".join(self.t["services"]) + " |", "|---" * (len(self.t["services"]) + 1) + "|"]
        for src in self.t["services"]:
            lines.append(f"| {src} | " + " | ".join("—" if src == dst else ", ".join(sorted(set(matrix.get((src, dst), [])))) or "·"
                                                    for dst in self.t["services"]) + " |")
        self.r.matrix_md = "\n".join(lines)
        self.r.evidence("oq-14-matrix.md", self.r.matrix_md + "\n\nOpen TCP ports from each container (rows) to each container (columns), any of its addresses; · none.\n")
        ok = not violations and not egress_open and not missing_allowed
        self.r.result("OQ-14", ok, f"{len(rows)} connection attempts from {len(self.t['services'])} containers: "
                      f"{len(violations)} open where the zone model says closed{(' (' + '; '.join(violations[:12]) + ('…' if len(violations) > 12 else '') + ')') if violations else ''}; "
                      f"{len(allowed_seen)} of {len(ALLOWED_FLOWS)} specified flows open{(' (not open: ' + '; '.join(f'{a} -> {b}:{c}' for a, b, c in sorted(missing_allowed)) + ')') if missing_allowed else ''}; "
                      f"internet reachable from {len(egress_open)} containers", [ev, ev2, "evidence/oq-14-matrix.md"])

    # OQ-15: MQTT authentication
    def oq15(self) -> None:
        rows, ok_all, summary = [], True, []
        for broker, src, user, pw in self.t["brokers"]:
            cases = [
                ("plain TCP 1883, no login", self.mqtt_args(broker, None, None, port=1883), False),
                ("TLS without a client certificate, valid login", self.mqtt_args(broker, user, pw, cert=None), False),
                ("TLS, certificate from another CA, valid login", self.mqtt_args(broker, user, pw, cert="rogue"), False),
                ("TLS, lab certificate, no login", self.mqtt_args(broker, None, None), False),
                ("TLS, lab certificate, wrong password", self.mqtt_args(broker, user or "edge", None), False),
                ("TLS, lab certificate, valid login (positive control)", self.mqtt_args(broker, user, pw), True),
            ]
            if not self.t["tls"]:
                cases = [("plain TCP 1883, no login", self.mqtt_args(broker, None, None, port=1883), False)]
            for name, args, want in cases:
                res = self.probe(src, "mqtt", "connect", *args)[0]
                connected = res.get("result") == "connected"
                ok = connected == want
                ok_all &= ok
                rows.append([broker, src, name, "connect" if want else "refuse", res.get("result"), res.get("connack") or res.get("detail") or "", ok])
            n_ok = sum(1 for r in rows if r[0] == broker and r[6])
            summary.append(f"{broker}: {n_ok} of {sum(1 for r in rows if r[0] == broker)} as expected")
        ev = self.r.evidence_csv("oq-15-mqtt-authentication.csv", ["broker", "from", "case", "expected", "result", "detail", "ok"], rows)
        bad = [f"{r[0]} {r[2]}: {r[4]}" for r in rows if not r[6]]
        self.r.result("OQ-15", ok_all, "; ".join(summary) + (f"; not as expected: {'; '.join(bad)}" if bad else ""), [ev])

    # OQ-16: MQTT authorization, and fabricated data
    def oq16(self) -> None:
        g = f"spBv1.0/{GROUP}"
        fake = sp_payload(sp_metric(FAKE_TAG, double=FAKE_VALUE, alias=1), seq=0)
        if self.t["tls"]:
            E = lambda cid: self.mqtt_args("site-broker", "edge", "mqtt-edge", client_id=cid)
            BS = lambda cid: self.mqtt_args("site-broker", "bridge", "mqtt-bridge-site", client_id=cid)
            H = lambda cid: self.mqtt_args("dmz-broker", "historian", "mqtt-historian", client_id=cid)
            BD = lambda cid: self.mqtt_args("dmz-broker", "bridge", "mqtt-bridge-dmz", client_id=cid)
            cases = [
                ("edge", "edge", "publish", f"{g}/DDATA/edge-rogue/x", None, E, False),
                ("edge", "edge", "publish", f"{g}/NCMD/{NODE}", REBIRTH.hex(), E, False),
                ("edge", "edge", "publish", f"spBv1.0/STATE/{HOST_ID}", None, E, False),
                ("edge", "edge", "subscribe", "#", None, E, False),
                ("edge", "edge", "subscribe", f"{g}/DDATA/+/+", None, E, False),
                ("edge", "edge", "subscribe", f"{g}/NCMD/{NODE}", None, E, True),
                ("edge", "bridge (site)", "publish", f"{g}/DBIRTH/{NODE}/probe", fake, BS, False),
                ("edge", "bridge (site)", "subscribe", f"{g}/NCMD/+", None, BS, False),
                ("historian", "historian", "publish", f"{g}/DBIRTH/{NODE}/probe", fake, H, False),
                ("historian", "historian", "publish", f"{g}/DCMD/{NODE}/x", None, H, False),
                ("historian", "historian", "publish", "spBv1.0/STATE/other-host", None, H, False),
                ("historian", "historian", "subscribe", "#", None, H, False),
                ("historian", "historian", "subscribe", f"{g}/#", None, H, True),
                ("historian", "bridge (dmz)", "subscribe", f"{g}/#", None, BD, False),
            ]
        else:
            A = lambda cid: self.mqtt_args("broker", None, None, port=1883, client_id=cid)
            cases = [
                ("edge", "anonymous", "publish", f"{g}/DBIRTH/{NODE}/probe", fake, A, False),
                ("edge", "anonymous", "subscribe", "#", None, A, False),
                ("historian", "anonymous", "publish", f"{g}/DCMD/{NODE}/x", None, A, False),
            ]
        rows, ok_all = [], True
        for i, (src, ident, action, topic, payload, args, want) in enumerate(cases):
            a = ["mqtt", action, "--topic", topic, *args(f"probe-{i}")]
            if payload:
                a += ["--payload-hex", payload]
            if "STATE" in topic:
                a += ["--retain"]
            res = self.probe(src, *a)[0]
            allowed = res.get("result") == "connected" and res.get("ack") in ("Success", "Granted QoS 1", "Granted QoS 0")
            ok = allowed == want
            ok_all &= ok
            rows.append([src, ident, action, topic, "allow" if want else "deny", res.get("result"), res.get("ack") or res.get("connack") or res.get("detail") or "", ok])
        time.sleep(5)
        stored = int(psql1(f"select count(*) from samples where tag = '{FAKE_TAG}' and value = {FAKE_VALUE}") or 0)
        ev = self.r.evidence_csv("oq-16-mqtt-authorization.csv", ["from", "identity", "action", "topic", "expected", "result", "ack", "ok"], rows)
        bad = [f"{r[1]} {r[2]} {r[3]}: {r[6]}" for r in rows if not r[7]]
        self.r.result("OQ-16", ok_all and stored == 0,
                      f"{sum(r[7] for r in rows)} of {len(rows)} publish/subscribe attempts as expected"
                      + (f" (not as expected: {'; '.join(bad)})" if bad else "")
                      + f"; fabricated {FAKE_TAG} = {FAKE_VALUE} stored {stored} times", [ev])

    # OQ-17: OPC UA
    def oq17(self) -> None:
        url = "opc.tcp://dcs-sim:4840/dcs"
        S = ["--security", "sign-encrypt", "--server-cert", "/pki/opcua/dcs-sim/server.der"]
        EDGE_CERT = ["--cert", "/pki/opcua/edge/own/cert.der", "--key", "/pki/opcua/edge/private/private.pem"]
        PW = ["--user", "edge", "--password-file", "/secrets/opcua-edge.pw"]
        node = ["--node", "CR-101/TIC-101/SP", "--value", "99"]
        if self.t["tls"]:
            cases = [
                ("security None, anonymous", ["connect", "--url", url], False),
                ("Basic256Sha256, edge certificate, anonymous", ["connect", "--url", url, *S, *EDGE_CERT], False),
                ("Basic256Sha256, edge certificate, wrong password", ["connect", "--url", url, *S, *EDGE_CERT, "--user", "edge", "--password", "wrong"], False),
                ("Basic256Sha256, impostor certificate (same CA and URI), right password",
                 ["connect", "--url", url, *S, "--cert", "/pki/opcua/impostor.der", "--key", "/pki/opcua/impostor.pem", *PW], False),
                ("Basic256Sha256, edge certificate, right password (positive control); write a setpoint",
                 ["write", "--url", url, *S, *EDGE_CERT, *PW, *node], True),
            ]
        else:
            cases = [("security None, anonymous; write a setpoint", ["write", "--url", url, *node], False)]
        rows, ok_all, write_note = [], True, ""
        for name, args, want in cases:
            res = self.probe("edge", "opcua", *args)[0]
            connected = res.get("result") == "connected"
            ok = connected == want
            if args[0] == "write" and connected:
                accepted = res.get("write") == "accepted" or res.get("value_after") != res.get("value_before")
                write_note = (f"setpoint write {'ACCEPTED' if accepted else 'refused'} ({res.get('write')}), value "
                              f"{res.get('value_before')} -> {res.get('value_after')}")
                # The setpoint is writable by access level: the refusal must come from the user's permissions.
                ok = ok and not accepted and "BadUserAccessDenied" in str(res.get("write"))
            ok_all &= ok
            rows.append([name, "session" if want else "refused", res.get("result"), res.get("detail") or res.get("write") or "", ok])
        ev = self.r.evidence_csv("oq-17-opcua.csv", ["case", "expected", "result", "detail", "ok"], rows)
        bad = [f"{r[0]}: {r[2]}" for r in rows if not r[4]]
        self.r.result("OQ-17", ok_all, f"{sum(r[4] for r in rows)} of {len(rows)} cases as expected"
                      + (f" (not as expected: {'; '.join(bad)})" if bad else "") + (f"; {write_note}" if write_note else ""), [ev])

    # OQ-18: commands from above
    def oq18(self) -> None:
        g = f"spBv1.0/{GROUP}"
        reboot = sp_payload(sp_metric("Node Control/Reboot", boolean=True))
        mixed = sp_payload(REBIRTH, sp_metric("CR-101/TIC-101/SP", double=99.0))
        rebirth = sp_payload(REBIRTH)
        if self.t["tls"]:
            listen = self.mqtt_args("site-broker", "edge", "mqtt-edge", client_id="probe-listen")
            send = lambda i: ("historian", self.mqtt_args("dmz-broker", "historian", "mqtt-historian", client_id=f"probe-cmd-{i}"))
        else:
            listen = self.mqtt_args("broker", None, None, port=1883, client_id="probe-listen")
            send = lambda i: ("historian", self.mqtt_args("broker", None, None, port=1883, client_id=f"probe-cmd-{i}"))
        lp = subprocess.Popen(["docker", "run", "--rm", "-v", f"{ROOT}/pki:/pki:ro", "-v", f"{ROOT}/secrets:/secrets:ro",
                               "--network", f"container:{self.container('edge')}", PROBE_IMAGE,
                               "listen", f"{g}/NCMD/{NODE}", "25", *listen], cwd=ROOT, stdout=subprocess.PIPE, text=True)
        time.sleep(6)
        sent = []
        for i, (name, payload) in enumerate([("reboot command", reboot), ("rebirth plus a setpoint write", mixed), ("rebirth only (positive control)", rebirth)]):
            src, args = send(i)
            res = self.probe(src, "mqtt", "publish", "--topic", f"{g}/NCMD/{NODE}", "--payload-hex", payload, *args)[0]
            sent.append([name, payload, res.get("result"), res.get("ack")])
            time.sleep(2)
        src, args = send(9)
        dcmd = self.probe(src, "mqtt", "publish", "--topic", f"{g}/DCMD/{NODE}/cr-101", "--payload-hex", mixed, *args)[0]
        o, _ = lp.communicate(timeout=60)
        got = next((json.loads(line) for line in o.splitlines() if line.startswith("{")), {})
        msgs = got.get("messages", [])
        arrived = [m["hex"] for m in msgs]
        names = {reboot: "reboot command", mixed: "rebirth plus a setpoint write", rebirth: "rebirth only"}
        # Compare without the timestamp field (bytes 1..): payloads are re-encoded by nobody, so match exactly.
        arrived_names = [next((n for p, n in names.items() if p == h), "other") for h in arrived]
        dcmd_allowed = dcmd.get("result") == "connected" and dcmd.get("ack") == "Success"
        ok = arrived_names == ["rebirth only"] and not dcmd_allowed
        rows = [[n, r, a] for n, _, r, a in sent] + [["DCMD with a setpoint write", dcmd.get("result"), dcmd.get("ack")]]
        ev = self.r.evidence_csv("oq-18-commands.csv", ["sent from above", "publish result", "ack"], rows)
        ev2 = self.r.evidence("oq-18-arrived.json", json.dumps({"listener": got, "arrived": arrived_names}, indent=2))
        self.r.result("OQ-18", ok, f"arrived at the edge's command topic: {', '.join(arrived_names) or 'nothing'} "
                      f"(of: reboot command, rebirth plus a setpoint write, rebirth only); DCMD publish from above "
                      f"{'ACCEPTED' if dcmd_allowed else 'refused'} ({dcmd.get('ack') or dcmd.get('connack') or dcmd.get('result')})", [ev, ev2])


# ---------------------------------------------------------------- the run

class Run:
    def __init__(self, args, spec: dict, security_negative: str | None = None):
        self.args = args
        self.security_negative = security_negative
        self.spec = spec
        self.cond = dict(spec["test_conditions"])
        if args.quick:  # short phases for trying the runner out; never a record
            self.cond.update(baseline_s=90, cut_s=60, historian_outage_s=60, edgekill_cut_s=120, edge_dead_s=20, clock_s=60, settle_s=15)
        self.matrix_md = ""
        self.edge_image = os.environ.get("EDGE_IMAGE", DEFAULT_EDGE_IMAGE)
        self.negative = self.edge_image != DEFAULT_EDGE_IMAGE
        self.commit = out(["git", "rev-parse", "HEAD"])
        self.dirty = bool(out(["git", "status", "--porcelain"]))
        self.started = now()
        if security_negative:
            self.commit = out(["git", "rev-parse", security_negative])
            self.dirty = False
        self.id = self.started.strftime("%Y%m%dT%H%M%SZ") + ("-negative" if self.negative else "") + ("-quick" if args.quick else "") \
            + (f"-negative-security-{security_negative}" if security_negative else "") + ("-security" if args.security_only else "")
        self.not_for_record = self.dirty or args.quick or args.skip_security or args.security_only
        self.dir = ROOT / "docs" / "validation" / "runs" / self.id
        (self.dir / "evidence").mkdir(parents=True)
        self.timeline: list[tuple[str, str]] = []
        self.phase: dict[str, dict[str, dt.datetime]] = {}
        self.results: dict[str, dict] = {}
        self.metrics: dict[str, object] = {}
        self.dead: list[tuple[dt.datetime, dt.datetime, str]] = []  # windows where the edge was not running
        units = self.cond["UNITS"]
        self.env = {
            **{k: str(v) for k, v in spec["validated_config"].items()},
            "UNITS": str(units),
            "TRUTH_UNITS": self.cond["TRUTH_UNITS"],
            "FAULT_RATE": self.cond["FAULT_RATE"],
            "EDGE_IMAGE": self.edge_image,
            "GIT_COMMIT": self.commit + ("-dirty" if self.dirty else ""),
            "FAKETIME": "",
            "EDGE_PRELOAD": "",
        }

    # -- bookkeeping
    def log(self, msg: str) -> None:
        line = f"[{now().strftime('%H:%M:%S')}] {msg}"
        print(line, flush=True)
        with open(self.dir / "run.log", "a") as f:
            f.write(line + "\n")

    def mark(self, event: str) -> dt.datetime:
        t = now()
        self.timeline.append((iso(t), event))
        self.log(event)
        return t

    def evidence(self, name: str, content: str | bytes) -> str:
        p = self.dir / "evidence" / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(content if isinstance(content, bytes) else content.encode())
        return f"evidence/{name}"

    def evidence_csv(self, name: str, header: list[str], rows: list[list]) -> str:
        buf = io.StringIO()
        w = csv.writer(buf)
        w.writerow(header)
        w.writerows(rows)
        return self.evidence(name, buf.getvalue())

    def result(self, test: str, passed: bool, actual: str, evidence: list[str] | None = None) -> None:
        self.results[test] = {"passed": passed, "actual": actual, "evidence": evidence or []}
        self.log(f"{test} {'PASS' if passed else 'FAIL'}: {actual}")

    def compose(self, *args: str, env: dict | None = None, check: bool = True) -> str:
        return out(["docker", "compose", *args], env={**self.env, **(env or {})}, check=check)

    def save_logs(self, service: str, suffix: str = "") -> str:
        text = ANSI.sub("", run(["docker", "compose", "logs", service, "--no-log-prefix", "--no-color"], check=False).stdout)
        text = "\n".join(line for line in text.splitlines() if "lookup address" not in line)
        return self.evidence(f"logs/{service}{suffix}.log.gz", gzip.compress(text.encode()))

    # -- stack
    def start(self) -> None:
        self.log(f"run {self.id}: commit {self.commit}{' (dirty: NOT FOR RECORD)' if self.dirty else ''}, edge image {self.edge_image}")
        self.compose("down", "-v", check=False)
        if not self.args.no_build:
            services = ["historian", "bridge", "site-broker", "dmz-broker", "dcs-sim", "ems-sim"] + ([] if self.negative else ["edge"])
            self.log("building " + ", ".join(services))
            self.compose("build", *services)
        self.compose("up", "-d")
        self.mark("stack started")
        want = len(expected_tags(self.cond["UNITS"]))
        end = time.monotonic() + 240
        while time.monotonic() < end:
            n = psql1("select count(distinct tag) from samples") if self.db_ready() else None
            if n and int(n) >= want:
                break
            time.sleep(5)
        self.mark(f"all {want} tags seen" if n and int(n) >= want else f"only {n} of {want} tags after 240 s")
        time.sleep(30)

    def db_ready(self) -> bool:
        return run(["docker", "compose", "exec", "-T", "db", "pg_isready", "-U", "postgres", "-d", "historian"], check=False).returncode == 0

    def wait_recovery(self, since: dt.datetime) -> int | None:
        """Wait for the edge to report its backlog delivered; return its ms figure (None on timeout)."""
        timeout = self.cond["recover_timeout_s"]
        end = time.monotonic() + timeout
        quiet = 0
        t0 = time.monotonic()
        while time.monotonic() < end:
            logs = ANSI.sub("", run(["docker", "compose", "logs", "edge", "--since", iso(since), "--no-log-prefix", "--no-color"], check=False).stdout)
            for line in reversed(logs.splitlines()):
                if "backfill done" in line:
                    v = [w for w in line.split() if w.startswith("ms=")]
                    return int(v[0][3:]) if v else 0
                if "publishing undelivered=0" in line:
                    return 0
            if self.negative and time.monotonic() - t0 > 60:
                # The Part 1 edge has no backlog to report: wait until outage-era data stops arriving.
                n = psql1(f"select count(*) from samples where source_time < '{iso(since)}' and ingest_time > now() - interval '5 seconds'")
                quiet = quiet + 1 if n == "0" else 0
                if quiet >= 6:
                    return None
            time.sleep(5)
        self.log(f"backlog not reported delivered within {timeout} s")
        return None

    def settle(self) -> None:
        time.sleep(self.cond["settle_s"])

    # -- installation qualification
    def iq(self) -> None:
        label = lambda c: out(["docker", "inspect", "--format", '{{index .Config.Labels "org.opencontainers.image.revision"}}', c], check=False)
        image_id = lambda c: out(["docker", "inspect", "--format", "{{.Image}}", c], check=False)
        revs = {"edge": label(EDGE), "bridge": label(BRIDGE), "historian": label(HISTORIAN)}
        ev = self.evidence("iq-01-images.json", json.dumps({
            "commit": self.commit, "dirty": self.dirty,
            "status": out(["git", "status", "--porcelain"]),
            "labels": revs, "image_ids": {k: image_id(c) for k, c in (("edge", EDGE), ("bridge", BRIDGE), ("historian", HISTORIAN))},
        }, indent=2))
        ok = not self.dirty and all(v == self.commit for v in revs.values())
        self.result("IQ-01", ok, f"working tree {'dirty' if self.dirty else 'clean'}; labels: "
                    + ", ".join(f"{k} {v or '(none)'}" for k, v in revs.items()) + f"; commit {self.commit[:12]}", [ev])

        files = [("edge", "/config/uns.yaml", "config/uns.yaml"),
                 ("site-broker", "/opt/hivemq/conf/config.xml", "broker/config.xml"),
                 ("dmz-broker", "/opt/hivemq/conf/config.xml", "broker/config.xml"),
                 ("site-broker", "/opt/hivemq/extensions/hivemq-file-rbac-extension/conf/config.xml", "broker/rbac-config.xml"),
                 ("dmz-broker", "/opt/hivemq/extensions/hivemq-file-rbac-extension/conf/config.xml", "broker/rbac-config.xml"),
                 ("db", "/docker-entrypoint-initdb.d/10-init.sql", "db/init.sql"),
                 ("db", "/docker-entrypoint-initdb.d/20-password.sh", "db/20-password.sh")]
        rows, ok = [], True
        with tempfile.TemporaryDirectory() as tmp:
            for svc, inside, repo in files:
                dst = Path(tmp) / f"{svc}-{Path(inside).name}"
                run(["docker", "compose", "cp", f"{svc}:{inside}", str(dst)])
                got = sha256(dst.read_bytes())
                # A dirty tree (never a record) is compared with the working copy.
                want = sha256((ROOT / repo).read_bytes()) if self.dirty else sha256(run(["git", "show", f"HEAD:{repo}"]).stdout.encode())
                rows.append([svc, inside, repo, got, want, got == want])
                ok &= got == want
        envs = json.loads(out(["docker", "inspect", "--format", "{{json .Config.Env}}", EDGE]))
        envd = dict(e.split("=", 1) for e in envs)
        for k, v in self.spec["validated_config"].items():
            rows.append(["edge env", k, "validated_config", envd.get(k, ""), str(v), envd.get(k) == str(v)])
            ok &= envd.get(k) == str(v)
        ev = self.evidence_csv("iq-02-configuration.csv", ["where", "item", "reference", "actual", "expected", "match"], rows)
        bad = [f"{r[1]}" for r in rows if not r[5]]
        self.result("IQ-02", ok, "all match" if ok else "differs: " + ", ".join(bad), [ev])

        versions, ok = [], True
        for b in ("site-broker", "dmz-broker"):
            logs = ANSI.sub("", run(["docker", "compose", "logs", b, "--no-log-prefix", "--no-color"], check=False).stdout)
            hv = re.search(r"HiveMQ version: (\S+)", logs)
            rb = re.search(r'File Role Based Access Control Extension" version (\S+) started successfully', logs)
            versions.append(f"{b}: HiveMQ CE {hv.group(1) if hv else '?'}, file RBAC extension {rb.group(1) if rb else 'not started'}")
            ok &= bool(hv and hv.group(1) == "2025.5" and rb and rb.group(1) == "4.6.21")
        ts = psql1("select extversion from pg_extension where extname = 'timescaledb'")
        pg = psql1("show server_version")
        ev = self.evidence("iq-03-versions.txt", "\n".join(versions) + f"\ntimescaledb: {ts}\npostgresql: {pg}\n")
        ok &= ts == "2.24.0" and (pg or "").startswith("17")
        self.result("IQ-03", ok, "; ".join(versions) + f"; TimescaleDB {ts}, PostgreSQL {pg}", [ev])

        idx = [r[0] for r in psql("select indexdef from pg_indexes where tablename = 'samples'")]
        users = sorted({r[0] for r in psql("select usename from pg_stat_activity where datname = 'historian' and client_addr is not null")})
        ev = self.evidence("iq-04-schema.txt", "indexes on samples:\n" + "\n".join(idx) + "\n\nTCP sessions on historian by role: " + ", ".join(users) + "\n")
        uniq = any("UNIQUE" in i and "(tag, source_time DESC, value, value_text, quality) NULLS NOT DISTINCT" in i for i in idx)
        ok = uniq and users == ["historian_writer"]
        self.result("IQ-04", ok, f"unique (tag, source_time, value, value_text, quality) index {'present' if uniq else 'absent'}; historian sessions as {', '.join(users) or '(none)'}", [ev])
        self.iq05()

    def iq05(self) -> None:
        """Hardening and secrets: nothing secret in git, no allow-all broker extension, JMX off,
        no default database password, each container gets only its own secrets."""
        lines, ok = [], True
        tracked = out(["git", "ls-files", "pki", "secrets"])
        ignored = all(run(["git", "check-ignore", "-q", f"{d}/x"], check=False).returncode == 0 for d in ("pki", "secrets"))
        leaked = [f.name for f in (ROOT / "secrets").glob("*.pw")
                  if run(["git", "grep", "-q", "-F", f.read_text().strip(), "HEAD"], check=False).returncode == 0]
        lines.append(f"tracked files under pki/ or secrets/: {tracked or 'none'}; both ignored: {ignored}; secrets found in HEAD: {leaked or 'none'}")
        ok &= not tracked and ignored and not leaked
        for b in ("site-broker", "dmz-broker"):
            exts = out(["docker", "compose", "exec", "-T", b, "ls", "/opt/hivemq/extensions"]).split()
            env = dict(e.split("=", 1) for e in json.loads(out(["docker", "inspect", "--format", "{{json .Config.Env}}", f"pharma-uns-lab-{b}-1"])))
            lines.append(f"{b}: extensions {exts}; HIVEMQ_JMX_ENABLED={env.get('HIVEMQ_JMX_ENABLED')}")
            ok &= exts == ["hivemq-file-rbac-extension"] and env.get("HIVEMQ_JMX_ENABLED") == "false"
        default_pw = psql_as("postgres", "postgres", "select 1").returncode == 0
        lines.append(f"postgres superuser accepts the image default password: {default_pw}")
        ok &= not default_pw
        want = {"edge": {"opcua-edge", "mqtt-edge"}, "bridge": {"mqtt-bridge-site", "mqtt-bridge-dmz"},
                "historian": {"mqtt-historian", "pg-historian"}}
        for svc, names in want.items():
            mounts = json.loads(out(["docker", "inspect", "--format", "{{json .Mounts}}", f"pharma-uns-lab-{svc}-1"]))
            got = {Path(m["Destination"]).name for m in mounts if m["Destination"].startswith("/run/secrets/")}
            keys = sorted(Path(m["Source"]).name for m in mounts if m["Source"].endswith(".key") or "private" in m["Source"])
            lines.append(f"{svc}: secrets {sorted(got)}; key files {keys}")
            ok &= got == names
        ev = self.evidence("iq-05-hardening.txt", "\n".join(lines) + "\n")
        self.result("IQ-05", ok, "; ".join(lines), [ev])

    # -- OQ-08 (runs early, any time)
    def oq08(self) -> None:
        tag = "conjugation/cr-101/watchdog"
        pick = f"select source_time, value, fmt, count(*) over () from samples where tag = '{tag}' and source_time = (select min(source_time) from samples where tag = '{tag}')"
        before = psql(pick)
        steps = [
            ("update", f"update samples set value = -1 where tag = '{tag}'"),
            ("delete", f"delete from samples where tag = '{tag}'"),
            ("truncate", "truncate samples"),
            ("insert copy, on conflict do nothing", f"insert into samples (source_time, tag, value, value_text, quality, fmt, recv_time) "
             f"select source_time, tag, value, value_text, quality, 'oq08', now() from samples where tag = '{tag}' order by source_time limit 1 "
             f"on conflict (tag, source_time, value, value_text, quality) do nothing"),
            ("insert copy", f"insert into samples (source_time, tag, value, value_text, quality, fmt, recv_time) "
             f"select source_time, tag, value, value_text, quality, 'oq08', now() from samples where tag = '{tag}' order by source_time limit 1"),
        ]
        lines, refused = [], {}
        for name, sql in steps:
            p = psql_writer(sql)
            lines.append(f"$ ({name}) {sql}\nexit {p.returncode}\n{p.stdout.strip()}\n{p.stderr.strip()}\n")
            msg = (p.stdout + p.stderr).strip().splitlines()
            refused[name] = (p.returncode != 0, msg[0] if msg else "")
        after = psql(pick)
        lines.append(f"stored row before: {before}\nstored row after:  {after}\n")
        ev = self.evidence("oq-08-writer-role.txt", "\n".join(lines))
        denied = all(refused[k][0] and "permission denied" in refused[k][1] for k in ("update", "delete", "truncate"))
        nothing = refused["insert copy, on conflict do nothing"] == (False, "INSERT 0 0")
        dup = refused["insert copy"][0] and "duplicate key" in refused["insert copy"][1]
        ok = denied and nothing and dup and before == after and before
        self.result("OQ-08", bool(ok), "update/delete/truncate: " + "; ".join(refused[k][1] for k in ("update", "delete", "truncate"))
                    + f"; insert copy with on conflict: {refused['insert copy, on conflict do nothing'][1]}; plain insert copy: {refused['insert copy'][1]}; stored row unchanged: {before == after}", [ev])

    # -- phases
    def run_phase(self, name: str) -> None:
        c = self.cond
        p = self.phase.setdefault(name, {})
        p["start"] = self.mark(f"phase {name}: start")
        if name == "baseline":
            self.oq08()
            time.sleep(max(0, c["baseline_s"] - (now() - p["start"]).total_seconds()))
        elif name == "cut":
            run(["docker", "network", "disconnect", NET, EDGE])
            p["fault"] = self.mark("uplink cut")
            time.sleep(c["cut_s"])
            run(["docker", "network", "connect", NET, EDGE])
            p["restore"] = self.mark("uplink restored")
            self.metrics["cut_backfill_ms"] = self.wait_recovery(p["restore"])
            p["recovered"] = self.mark(f"edge backlog delivered: {self.metrics['cut_backfill_ms']} ms")
        elif name == "dmzcut":
            run(["docker", "network", "disconnect", NET_DMZ, BRIDGE])
            p["fault"] = self.mark("DMZ link cut (bridge to DMZ broker)")
            time.sleep(c["cut_s"])
            run(["docker", "network", "connect", NET_DMZ, BRIDGE])
            p["restore"] = self.mark("DMZ link restored")
            self.metrics["dmzcut_backfill_ms"] = self.wait_recovery(p["restore"])
            p["recovered"] = self.mark(f"edge backlog delivered: {self.metrics['dmzcut_backfill_ms']} ms")
            logs = ANSI.sub("", run(["docker", "compose", "logs", "edge", "--since", iso(p["fault"]), "--no-log-prefix", "--no-color"], check=False).stdout)
            m = next((line for line in logs.splitlines() if "publishing paused" in line), None)
            if m:
                t = dt.datetime.fromisoformat(m.split()[0].replace("Z", "+00:00")[:26] + "+00:00")
                self.metrics["dmzcut_pause_s"] = round((t - p["fault"]).total_seconds(), 1)
        elif name == "broker":
            for b in ("site-broker", "dmz-broker"):
                p[f"fault_{b}"] = self.mark(f"restarting the {b}")
                self.compose("restart", b)
                p[f"restore_{b}"] = self.mark(f"{b} restarted")
                self.metrics[f"{b}_backfill_ms"] = self.wait_recovery(p[f"restore_{b}"])
                p[f"recovered_{b}"] = self.mark(f"edge backlog delivered: {self.metrics[f'{b}_backfill_ms']} ms")
                self.settle()
        elif name == "bridgekill":
            p["fault"] = self.mark("killing the bridge")
            self.compose("kill", "bridge")
            time.sleep(c["edge_dead_s"])
            self.compose("start", "bridge")
            p["restore"] = self.mark("bridge started")
            self.metrics["bridgekill_backfill_ms"] = self.wait_recovery(p["restore"])
            p["recovered"] = self.mark(f"edge backlog delivered: {self.metrics['bridgekill_backfill_ms']} ms")
        elif name == "historian":
            self.save_logs("historian", "-before-outage")
            p["fault"] = self.mark("killing the historian")
            self.compose("kill", "historian")
            time.sleep(c["historian_outage_s"])
            self.compose("start", "historian")
            p["restore"] = self.mark("historian started")
            self.metrics["historian_backfill_ms"] = self.wait_recovery(p["restore"])
            p["recovered"] = self.mark(f"edge backlog delivered: {self.metrics['historian_backfill_ms']} ms")
        elif name == "edgekill":
            half = c["edgekill_cut_s"] // 2
            run(["docker", "network", "disconnect", NET, EDGE])
            p["fault"] = self.mark("uplink cut")
            time.sleep(half)
            self.compose("kill", "edge")
            p["kill"] = self.mark("edge killed")
            time.sleep(c["edge_dead_s"])
            self.compose("start", "edge")
            p["edge_start"] = self.mark("edge started (still cut off)")
            self.dead.append((p["kill"] - dt.timedelta(seconds=2), p["edge_start"] + dt.timedelta(seconds=30), "edge kill (OQ-09)"))
            time.sleep(max(0, c["edgekill_cut_s"] - half - c["edge_dead_s"]))
            run(["docker", "network", "connect", NET, EDGE])
            p["restore"] = self.mark("uplink restored")
            self.metrics["edgekill_backfill_ms"] = self.wait_recovery(p["restore"])
            p["recovered"] = self.mark(f"edge backlog delivered: {self.metrics['edgekill_backfill_ms']} ms")
        elif name == "clock":
            self.save_logs("edge", "-before-clock")
            p["stop"] = self.mark(f"recreating the edge with its clock {c['clock_offset']}")
            self.compose("up", "-d", "--no-deps", "edge",
                         env={"FAKETIME": c["clock_offset"], "EDGE_PRELOAD": "/usr/local/lib/libfaketime.so.1"})
            p["edge_start"] = self.mark("edge running with offset clock")
            self.dead.append((p["stop"] - dt.timedelta(seconds=2), p["edge_start"] + dt.timedelta(seconds=30), "edge restart for the clock test"))
            p["measure"] = p["edge_start"] + dt.timedelta(seconds=30)
            time.sleep(c["clock_s"])
        self.settle()
        p["end"] = self.mark(f"phase {name}: end")

    # -- after the run: load the journal and the reference log, then judge
    def collect(self) -> None:
        self.t_end = self.mark("run end; stopping the edge")
        self.save_logs("edge")
        self.save_logs("historian")
        for svc in ("bridge", "site-broker", "dmz-broker", "dcs-sim"):
            self.save_logs(svc)
        self.compose("stop", "-t", "5", "edge")
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            # Edge journal.
            self.have_journal = run(["docker", "cp", f"{EDGE}:/data/.", str(tmp / "data")], check=False).returncode == 0 \
                and (tmp / "data" / "journal.db").exists()
            psql("drop table if exists journal_export; create table journal_export (tag text, source_ms bigint, acked int, ts timestamptz)")
            if self.have_journal:
                rows = out(["sqlite3", "-csv", str(tmp / "data" / "journal.db"),
                            "select t.path, j.source_ms, j.acked from journal j join tags t on t.id = j.tag"])
                (tmp / "j.csv").write_text(rows + "\n")
                run(["docker", "compose", "cp", str(tmp / "j.csv"), "db:/tmp/j.csv"])
                psql("copy journal_export (tag, source_ms, acked) from '/tmp/j.csv' csv")
                psql("update journal_export set ts = 'epoch'::timestamptz + source_ms * interval '1 millisecond'; "
                     "create index on journal_export (tag, ts); analyze journal_export")
            # Reference log: keep value changes (what an OPC UA subscription reports by default).
            run(["docker", "compose", "cp", "dcs-sim:/tmp/truth.jsonl", str(tmp / "truth.jsonl")])
            raw = (tmp / "truth.jsonl").read_bytes()
            self.evidence("truth.jsonl.gz", gzip.compress(raw))
            units = [int(x) for x in self.cond["TRUTH_UNITS"].split(",")]
            n2t = node_to_tag(units)
            last: dict[str, tuple] = {}
            buf = io.StringIO()
            # COPY csv: an unquoted empty field is NULL, a quoted one an empty string.
            q_ = lambda x: '"' + x.replace('"', '""') + '"'
            for line in raw.decode().splitlines():
                r = json.loads(line)
                tag = n2t.get(r["node"])
                if tag is None:
                    continue
                v = r["v"]
                q = r["q"] >> 30
                qual = 192 if q == 0 else 64 if q == 1 else 0
                if qual == 0:
                    v = None  # OPC UA servers send a Bad value without one
                change = last.get(tag) != (v, qual)
                last[tag] = (v, qual)
                if v is None:
                    num, text = None, None
                elif isinstance(v, str):
                    num, text = None, v
                else:
                    num, text = float(v), None
                buf.write(",".join([q_(tag), str(r["ms"]), "" if num is None else repr(num), "" if text is None else q_(text),
                                    str(qual), "t" if change else "f"]) + "\n")
            (tmp / "truth.csv").write_text(buf.getvalue())
            run(["docker", "compose", "cp", str(tmp / "truth.csv"), "db:/tmp/truth.csv"])
            psql("drop table if exists truth; create table truth (tag text, ms bigint, value double precision, value_text text, "
                 "quality smallint, change boolean, ts timestamptz)")
            psql("copy truth (tag, ms, value, value_text, quality, change) from '/tmp/truth.csv' csv")
            psql("update truth set ts = 'epoch'::timestamptz + ms * interval '1 millisecond'; create index on truth (tag, ts); analyze truth")
        self.evidence("ingest_stats.csv", out(["docker", "compose", "exec", "-T", "db", "psql", "-X", "-q", "-U", "postgres",
                                                "-d", "historian", "--csv", "-c", "select * from ingest_stats order by time"]))

    # SQL helpers over the loaded tables
    def compare(self, lo: dt.datetime, hi: dt.datetime, name: str) -> dict:
        """Reference value changes with source time in [lo, hi): missing from or different in the historian.

        A reference value is matched when a stored row has the same tag, source time, value, text
        and quality. "Different" means rows exist at that tag and source time, but none equal."""
        excl = " ".join(f"and not (t.ts between '{iso(a)}' and '{iso(b)}')" for a, b, _ in self.dead)
        where = f"t.change and t.ts >= '{iso(lo)}' and t.ts < '{iso(hi)}'"
        psql(f"""drop table if exists cmp; create table cmp as
            select t.*, exists (select 1 from samples s where s.tag = t.tag and s.source_time = t.ts
                                  and s.value is not distinct from t.value and s.value_text is not distinct from t.value_text
                                  and s.quality = t.quality) matched,
                        exists (select 1 from samples s where s.tag = t.tag and s.source_time = t.ts) present
            from truth t where {where}""")
        r = psql(f"""
            select count(*), count(*) filter (where not present), count(*) filter (where present and not matched),
                   count(*) filter (where quality = 64), count(*) filter (where quality = 0),
                   count(*) filter (where not present {excl}),
                   count(*) filter (where present and not matched {excl})
            from cmp t""")[0]
        # Inside a dead window a value can be "different" rather than missing: the edge never saw it,
        # and a later value written with the same source time came as the first notification after
        # the restart (D-08). Both count as values lost while the edge was down.
        res = dict(zip(["changes", "missing", "different", "uncertain", "bad", "missing_outside_dead", "different_outside_dead"], map(int, r)))
        fmt = """to_char(t.ts at time zone 'utc', 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"')"""
        miss = psql(f"select t.tag, {fmt}, t.value, t.value_text, t.quality from cmp t where not present order by t.ts limit 5000")
        diff = psql(f"""select t.tag, {fmt}, t.value, t.value_text, t.quality,
                               (select string_agg(coalesce(s.value::text, s.value_text, 'null') || ' q' || s.quality, '; ' order by s.seq)
                                from samples s where s.tag = t.tag and s.source_time = t.ts)
                        from cmp t where present and not matched order by t.ts limit 5000""")
        res["missing_file"] = self.evidence_csv(f"{name}-missing.csv", ["tag", "source_time", "value", "value_text", "quality"], miss)
        res["different_file"] = self.evidence_csv(f"{name}-different.csv", ["tag", "source_time", "expected_value", "expected_text",
                                                                            "expected_quality", "stored"], diff)
        span = psql("""select to_char(min(ts) at time zone 'utc', 'YYYY-MM-DD"T"HH24:MI:SS.MS"+00:00"'),
                              to_char(max(ts) at time zone 'utc', 'YYYY-MM-DD"T"HH24:MI:SS.MS"+00:00"') from cmp where not present""")[0]
        res["missing_span"] = span
        return res

    def extras(self, lo: dt.datetime, hi: dt.datetime) -> int:
        units = [int(x) for x in self.cond["TRUTH_UNITS"].split(",")]
        tags = ",".join(f"'{t}'" for t in node_to_tag(units).values())
        return int(psql1(f"""select count(*) from samples s where s.tag in ({tags}) and s.source_time >= '{iso(lo)}' and s.source_time < '{iso(hi)}'
                             and not exists (select 1 from truth t where t.tag = s.tag and t.ts = s.source_time
                                             and t.value is not distinct from s.value and t.value_text is not distinct from s.value_text
                                             and t.quality = s.quality)"""))

    def journal_missing(self, lo: dt.datetime, hi: dt.datetime) -> int | None:
        if not self.have_journal:
            return None
        return int(psql1(f"""select count(*) from journal_export j where j.ts >= '{iso(lo)}' and j.ts < '{iso(hi)}'
                             and not exists (select 1 from samples s where s.tag = j.tag and s.source_time = j.ts)"""))

    def watchdog_gaps(self) -> list[dict]:
        rows = psql(f"""
            with w as (select tag, value::bigint v, source_time from samples
                       where tag like '%/watchdog' and source_time >= '{iso(self.t0)}' and source_time < '{iso(self.t_hi)}'),
                 g as (select tag, v, source_time, lead(v) over (partition by tag order by source_time) nv,
                              lead(source_time) over (partition by tag order by source_time) nt from w)
            select tag, to_char(source_time at time zone 'utc', 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"'),
                   to_char(nt at time zone 'utc', 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"'), v, nv, nv - v - 1
            from g where nv is not null and nv - v <> 1 order by source_time""")
        out_ = []
        for tag, t, nt, v, nv, missing in rows:
            # A gap belongs to the phase its middle falls in: its first stored neighbour is the last
            # value before the fault, often just before the phase began.
            a = dt.datetime.fromisoformat(t.replace("Z", "+00:00"))
            b = dt.datetime.fromisoformat(nt.replace("Z", "+00:00"))
            mid = a + (b - a) / 2
            phase = next((n for n, p in self.phase.items() if p["start"] <= mid < p["end"]), "between phases")
            out_.append({"tag": tag, "from": t, "to": nt, "v": int(v), "next": int(nv), "missing": int(missing), "phase": phase})
        return out_

    def latency(self, lo: dt.datetime, hi: dt.datetime, via: str = "live", tags: str = "dcs") -> list:
        cond = "tag not like 'utilities/%'" if tags == "dcs" else "tag like 'utilities/%'"
        return psql(f"""
            with l as (select extract(epoch from (recv_time - source_time)) * 1000 ms from samples
                       where via = '{via}' and {cond} and source_time >= '{iso(lo)}' and source_time < '{iso(hi)}')
            select count(*), round(percentile_cont(0.5) within group (order by ms)::numeric),
                   round(percentile_cont(0.99) within group (order by ms)::numeric), round(max(ms)::numeric) from l""")[0]

    def judge(self) -> None:
        c = self.cond
        self.t0 = self.phase["baseline"]["start"]
        self.t_hi = self.t_end - dt.timedelta(seconds=20)
        gaps = self.watchdog_gaps()
        gap_ev = self.evidence_csv("watchdog-gaps.csv", ["tag", "from", "to", "value", "next_value", "missing", "phase"],
                                   [[g[k] for k in ("tag", "from", "to", "v", "next", "missing", "phase")] for g in gaps])
        lost = lambda ph: sum(g["missing"] for g in gaps if g["phase"] == ph and g["missing"] > 0)
        oo = int(psql1("select coalesce(sum(out_of_order), 0) from ingest_stats") or 0)
        dups = psql("select coalesce(sum(dup_live),0), coalesce(sum(dup_backfill),0), coalesce(sum(dup_birth),0), coalesce(sum(unknown_alias),0) from ingest_stats")[0]
        self.metrics.update({"out_of_order": oo, "dup_live": int(dups[0]), "dup_backfill": int(dups[1]), "dup_birth": int(dups[2]),
                             "unknown_alias": int(dups[3])})
        ran = set(self.phase)

        b = self.phase["baseline"]
        # OQ-01
        want = expected_tags(c["UNITS"])
        got = {r[0] for r in psql("select distinct tag from samples")}
        ev = self.evidence_csv("oq-01-tags.csv", ["tag", "status"], [[t, "missing"] for t in sorted(want - got)] + [[t, "extra"] for t in sorted(got - want)])
        self.result("OQ-01", want == got, f"{len(got)} tags stored, {len(want)} expected; {len(want - got)} missing, {len(got - want)} extra", [ev])
        # OQ-02
        r = self.compare(b["start"], b["end"], "oq-02")
        x = self.extras(b["start"], b["end"])
        ok = r["missing"] == 0 and r["different"] == 0 and r["uncertain"] > 0 and r["bad"] > 0
        self.result("OQ-02", ok, f"{r['changes']} reference value changes ({r['uncertain']} Uncertain, {r['bad']} Bad): {r['missing']} missing, "
                    f"{r['different']} different; {x} stored values the simulator never wrote (judged in OQ-11)", [r["missing_file"], r["different_file"]])
        # OQ-03
        n, p50, p99, mx = self.latency(b["start"], b["end"])
        self.metrics["baseline_live"] = [n, p50, p99, mx]
        self.result("OQ-03", p99 != "" and float(p99) <= 2000, f"{n} live DCS values, p50 {p50} ms, p99 {p99} ms, max {mx} ms")

        if "cut" in ran:
            p = self.phase["cut"]
            jm = self.journal_missing(p["start"] - dt.timedelta(seconds=5), p["end"])
            lo, hi = p["fault"] + dt.timedelta(seconds=15), p["restore"] - dt.timedelta(seconds=2)
            vias = dict(psql(f"""select via, count(*) from samples where tag not like 'utilities/%'
                                 and source_time >= '{iso(lo)}' and source_time < '{iso(hi)}' group by via"""))
            nonbf = vias.get("live", "0")
            total = str(sum(int(v) for v in vias.values()))
            self.metrics["cut_held_via"] = vias
            # Up to 120 s after restore, but stopping 5 s before the phase ends: the next phase's fault
            # starts at once, and values published just before it are delayed by it (D-06).
            n, p50, p99, mx = self.latency(p["restore"], min(p["restore"] + dt.timedelta(seconds=120), p["end"] - dt.timedelta(seconds=5)))
            bf = self.metrics.get("cut_backfill_ms")
            self.metrics["cut_recovery_live"] = [n, p50, p99, mx]
            ok = lost("cut") == 0 and jm == 0 and nonbf == "0" and int(total) > 0 and bf is not None and bf <= 600_000 \
                and p99 != "" and float(p99) <= 2000
            self.result("OQ-04", ok, f"watchdog values missing {lost('cut')}; journal rows missing {jm if jm is not None else 'n/a (no journal)'}; "
                        f"{nonbf} of {total} DCS values held during the cut stored as live (backfill {vias.get('backfill', '0')}, birth {vias.get('birth', '0')}); backlog delivered in "
                        f"{bf if bf is not None else 'not reported'} ms; live after restore p50 {p50} / p99 {p99} / max {mx} ms", [gap_ev])
        if "broker" in ran:
            p = self.phase["broker"]
            jm = self.journal_missing(p["start"] - dt.timedelta(seconds=5), p["end"])
            self.result("OQ-05", lost("broker") == 0 and jm == 0, f"watchdog values missing {lost('broker')}; journal rows missing {jm}; "
                        f"backlog delivered in {self.metrics.get('site-broker_backfill_ms')} ms (site broker restart), "
                        f"{self.metrics.get('dmz-broker_backfill_ms')} ms (DMZ broker restart)", [gap_ev])
        if "dmzcut" in ran:
            p = self.phase["dmzcut"]
            jm = self.journal_missing(p["start"] - dt.timedelta(seconds=5), p["end"])
            lo, hi = p["fault"] + dt.timedelta(seconds=15), p["restore"] - dt.timedelta(seconds=2)
            vias = dict(psql(f"""select via, count(*) from samples where tag not like 'utilities/%'
                                 and source_time >= '{iso(lo)}' and source_time < '{iso(hi)}' group by via"""))
            nonbf, total = vias.get("live", "0"), str(sum(int(v) for v in vias.values()))
            self.metrics["dmzcut_held_via"] = vias
            bf = self.metrics.get("dmzcut_backfill_ms")
            ok = lost("dmzcut") == 0 and jm == 0 and nonbf == "0" and int(total) > 0 and bf is not None and bf <= 600_000
            self.result("OQ-12", ok, f"watchdog values missing {lost('dmzcut')}; journal rows missing {jm}; edge paused publishing "
                        f"{self.metrics.get('dmzcut_pause_s', '?')} s after the cut; {nonbf} of {total} DCS values held during the cut stored as live "
                        f"(backfill {vias.get('backfill', '0')}, birth {vias.get('birth', '0')}); backlog delivered in {bf if bf is not None else 'not reported'} ms", [gap_ev])
        if "bridgekill" in ran:
            p = self.phase["bridgekill"]
            jm = self.journal_missing(p["start"] - dt.timedelta(seconds=5), p["end"])
            self.result("OQ-13", lost("bridgekill") == 0 and jm == 0, f"watchdog values missing {lost('bridgekill')}; journal rows missing {jm}; "
                        f"backlog delivered in {self.metrics.get('bridgekill_backfill_ms')} ms", [gap_ev])
        if "historian" in ran:
            p = self.phase["historian"]
            jm = self.journal_missing(p["start"] - dt.timedelta(seconds=5), p["end"])
            ua = self.metrics["unknown_alias"]
            self.result("OQ-06", lost("historian") == 0 and jm == 0 and ua == 0, f"watchdog values missing {lost('historian')}; journal rows missing {jm}; "
                        f"unknown aliases {ua}; backlog delivered in {self.metrics.get('historian_backfill_ms')} ms", [gap_ev])
        # OQ-07
        dead_phases = {"edgekill", "clock"}
        bad_steps = [g for g in gaps if g["missing"] < 0]
        other_gaps = [g for g in gaps if g["missing"] > 0 and g["phase"] not in dead_phases]
        ok = not bad_steps and not other_gaps and oo == 0
        self.result("OQ-07", ok, f"{len(bad_steps)} repeated or backward steps; {len(other_gaps)} gaps outside edge restarts; out-of-order live values {oo}; "
                    f"copies dropped by the historian: live {dups[0]}, backfill {dups[1]}, birth {dups[2]}", [gap_ev])
        if "edgekill" in ran:
            p = self.phase["edgekill"]
            jm = self.journal_missing(p["start"] - dt.timedelta(seconds=5), p["end"])
            r = self.compare(p["start"], p["end"], "oq-09")
            lo, hi = p["kill"] - dt.timedelta(seconds=2), p["edge_start"] + dt.timedelta(seconds=30)
            span = r["missing_span"]
            inside = r["missing"] == 0 or (dt.datetime.fromisoformat(span[0]) >= lo and dt.datetime.fromisoformat(span[1]) <= hi)
            self.metrics["edgekill_watchdog_lost"] = lost("edgekill")
            self.result("OQ-09", jm == 0 and inside, f"journal rows missing {jm}; {r['missing']} reference values missing, source times {span[0] or '-'} to "
                        f"{span[1] or '-'} (allowed {iso(lo)} to {iso(hi)}); watchdog values missing {lost('edgekill')} (edge down "
                        f"{(p['edge_start'] - p['kill']).total_seconds():.0f} s, {c['UNITS']} units)", [r["missing_file"], gap_ev])
        if "clock" in ran:
            p = self.phase["clock"]
            r = self.compare(p["measure"], p["end"], "oq-10")
            lag = psql1(f"""select percentile_cont(0.5) within group (order by edge_lag_p50_ms) from ingest_stats
                            where edge_lag_p50_ms is not null and time >= '{iso(p['measure'])}' and time < '{iso(p['end'])}'""")
            n, mp50, mp99, mmx = self.latency(p["measure"], p["end"], tags="meters")
            self.metrics.update({"clock_edge_lag_ms": lag, "clock_meter_live": [n, mp50, mp99, mmx]})
            ok = r["missing"] == 0 and r["different"] == 0 and lag is not None and -6000 <= float(lag) <= -4000
            self.result("OQ-10", ok, f"{r['changes']} reference value changes: {r['missing']} missing, {r['different']} different; historian edge lag p50 "
                        f"{lag} ms; meter values (edge-stamped, R-12) receive minus source time p50 {mp50} ms", [r["missing_file"], r["different_file"]])
        # OQ-11
        r = self.compare(self.t0, self.t_hi, "oq-11")
        x = self.extras(self.t0, self.t_hi)
        dead = "; ".join(f"{why} {iso(a)} to {iso(b)}" for a, b, why in self.dead) or "none"
        self.result("OQ-11", r["missing_outside_dead"] == 0 and r["different_outside_dead"] == 0 and x == 0,
                    f"{r['changes']} reference value changes: {r['missing_outside_dead']} missing and {r['different_outside_dead']} different "
                    f"outside edge restarts ({r['missing']} missing and {r['different']} different in all, dead windows: {dead}); "
                    f"{x} stored values the simulator never wrote",
                    [r["missing_file"], r["different_file"]])

    # -- the record
    def write(self) -> int:
        spec = self.spec
        tests = {t["id"]: t for t in spec["tests"]}
        self.evidence_csv("timeline.csv", ["utc", "event"], self.timeline)
        env = {
            "run_id": self.id, "commit": self.commit, "dirty": self.dirty, "edge_image": self.edge_image,
            "negative_control": self.negative,
            "spec_sha256": sha256(SPEC_PATH.read_bytes()), "runner_sha256": sha256(Path(__file__).read_bytes()),
            "compose_env": {k: v for k, v in self.env.items()},
            "test_conditions": self.cond,
            "docker": out(["docker", "version", "--format", "{{.Server.Version}}"], check=False),
            "host": f"{platform.system()} {platform.release()} {platform.machine()}",
            "metrics": self.metrics,
        }
        self.evidence("environment.json", json.dumps(env, indent=2, default=str))
        (self.dir / "results.json").write_text(json.dumps(self.results, indent=2))
        passed = all(r["passed"] for r in self.results.values())
        status = "PASS" if passed else "FAIL"
        if self.not_for_record:
            status += " (not for record: " + ("dirty working tree" if self.dirty else "quick run with shortened phases" if self.args.quick
                                              else "partial run") + ")"
        if self.security_negative:
            status += f" (negative control: the security tests against the stack at {self.security_negative}, expected to fail)"
        L = [f"# Qualification run {self.id}", "",
             f"System: {spec['system']}. Commit `{self.commit}`{' (dirty)' if self.dirty else ''}. "
             + (f"Stack: `{self.security_negative}` (negative control for the security tests; the runner is from `{out(['git', 'rev-parse', 'HEAD'])[:12]}`)."
                if self.security_negative else f"Edge image `{self.edge_image}`"
                f"{' (negative control: the Part 1 edge, expected to fail)' if self.negative else ''}."), "",
             f"Started {iso(self.started)}, ended {iso(now())}. Result: **{status}**, "
             f"{sum(r['passed'] for r in self.results.values())} of {len(self.results)} tests passed.", "",
             "Executed by tools/oq.py (automated). Not reviewed or approved: a site would have the test reviewed and signed.", "",
             "| Test | Title | Result | Actual |", "|---|---|---|---|"]
        for tid, r in self.results.items():
            L.append(f"| {tid} | {tests[tid]['title']} | {'PASS' if r['passed'] else '**FAIL**'} | {r['actual']} |")
        L += ["", "## Tests", ""]
        for tid, r in self.results.items():
            t = tests[tid]
            L += [f"### {tid}: {t['title']}", "", f"Functions: {', '.join(t['fs'])}. Phase: {t['phase']}.", "",
                  f"Acceptance: {t['acceptance']}", "", f"Actual: {r['actual']}", "",
                  f"Result: **{'PASS' if r['passed'] else 'FAIL'}**", ""]
            if r["evidence"]:
                L += ["Evidence: " + ", ".join(f"[{e}]({e})" for e in sorted(set(r["evidence"]))), ""]
        if self.matrix_md:
            L += ["## Zone reachability (OQ-14)", "", "Open TCP ports from each container (rows) to each container (columns), on any of its addresses; · none.", "", self.matrix_md, ""]
        fails = [tid for tid, r in self.results.items() if not r["passed"]]
        L += ["## Deviations", ""]
        L += [f"- {tid}: {self.results[tid]['actual']}" for tid in fails] or ["None."]
        L += ["", "## Timeline", "", "| UTC | Event |", "|---|---|"] + [f"| {t} | {e} |" for t, e in self.timeline]
        (self.dir / "report.md").write_text("\n".join(L) + "\n")
        (self.dir / "trace.md").write_text(trace_md(spec, self.results, self.id))
        # Manifest last: every file in the run directory.
        files = sorted(p for p in self.dir.rglob("*") if p.is_file() and p.name != "manifest.sha256")
        (self.dir / "manifest.sha256").write_text("".join(f"{sha256(p.read_bytes())}  {p.relative_to(self.dir)}\n" for p in files))
        self.log(f"result {status}; report {self.dir.relative_to(ROOT)}/report.md")
        return 0 if passed else 1


# ---------------------------------------------------------------- documents

def risk_rows(spec: dict) -> list[tuple]:
    rows = []
    for r in spec["risks"]:
        cls = CLASS[(r["severity"], r["probability"])]
        rows.append((r, cls, PRIORITY[(cls, r["detectability"])]))
    return rows


def trace_md(spec: dict, results: dict | None = None, run_id: str | None = None) -> str:
    tests_by_fs: dict[str, list[str]] = {}
    for t in spec["tests"]:
        for f in t["fs"]:
            tests_by_fs.setdefault(f, []).append(t["id"])
    risks_by_fs: dict[str, list[str]] = {}
    for r in spec["risks"]:
        for f in r["fs"]:
            risks_by_fs.setdefault(f, []).append(r["id"])
    fs_by_urs: dict[str, list[str]] = {}
    for f in spec["fs"]:
        for u in f["urs"]:
            fs_by_urs.setdefault(u, []).append(f["id"])

    def res(tid: str) -> str:
        if not results or tid not in results:
            return tid
        return f"{tid} {'✓' if results[tid]['passed'] else '✗'}"

    L = ["# Traceability matrix", ""]
    L.append(f"Generated from validation/spec.yaml{f' with the results of run {run_id}' if run_id else ''}. "
             + ("✓ passed, ✗ failed." if results else ""))
    L += ["", "| Requirement | Function | Risks | Tests |", "|---|---|---|---|"]
    for u in spec["urs"]:
        for f in fs_by_urs.get(u["id"], []) or ["(none)"]:
            L.append(f"| {u['id']} | {f} | {', '.join(risks_by_fs.get(f, []))} | {', '.join(res(t) for t in tests_by_fs.get(f, []))} |")
    untested = [u["id"] for u in spec["urs"] if not any(tests_by_fs.get(f) for f in fs_by_urs.get(u["id"], []))]
    L += ["", f"Requirements without a test: {', '.join(untested) or 'none'}."]
    return "\n".join(L) + "\n"


def render(spec: dict) -> str:
    L = [f"# Validation spec: {spec['system']}", "",
         "Rendered from [validation/spec.yaml](../../validation/spec.yaml) by `uv run tools/oq.py --render`; edit the YAML, not this file.", "",
         "## Components and GAMP 5 categories", "", "| Component | Version | Category | Note |", "|---|---|---|---|"]
    for c in spec["components"]:
        L.append(f"| {c['name']} | {c['version']} | {c['category'] if c['category'] is not None else 'n/a'} | {c['note']} |")
    L += ["", "## Validated configuration", "", "| Setting | Value |", "|---|---|"]
    L += [f"| {k} | {v} |" for k, v in spec["validated_config"].items()]
    L += ["", "## User requirements", "", "| ID | Requirement | GxP |", "|---|---|---|"]
    L += [f"| {u['id']} | {u['text']} | {'yes' if u['gxp'] is True or u['gxp'] == 'yes' else 'no'} |" for u in spec["urs"]]
    L += ["", "## Functional specification", "", "| ID | Function | Meets |", "|---|---|---|"]
    L += [f"| {f['id']} | {f['text']} | {', '.join(f['urs'])} |" for f in spec["fs"]]
    L += ["", "## Risk assessment", "",
          "GAMP 5 method: risk class from severity and probability (1 highest), risk priority from class and detectability.", "",
          "| ID | Hazard | Functions | S | P | Class | D | Priority | Control |", "|---|---|---|---|---|---|---|---|---|"]
    for r, cls, pri in risk_rows(spec):
        L.append(f"| {r['id']} | {r['hazard']} | {', '.join(r['fs'])} | {r['severity']} | {r['probability']} | {cls} | {r['detectability']} | {pri} | {r['control']} |")
    L += ["", "## Test scripts", "", "| ID | Title | Functions | Phase | Acceptance criteria |", "|---|---|---|---|---|"]
    L += [f"| {t['id']} | {t['title']} | {', '.join(t['fs'])} | {t['phase']} | {t['acceptance']} |" for t in spec["tests"]]
    L += ["", "## Test conditions", "", "| Condition | Value |", "|---|---|"]
    L += [f"| {k} | {v} |" for k, v in spec["test_conditions"].items()]
    L += ["", trace_md(spec).replace("# Traceability matrix", "## Traceability matrix")]
    return "\n".join(L)


def security_negative(args, spec: dict) -> int:
    """Negative control for the security tests: the same probes against an earlier stack (e.g. the
    Part 3 tag), which has no zones beyond two networks, no TLS and no logins. They should fail."""
    ref = args.security_negative
    wt = Path(tempfile.mkdtemp(prefix="pharma-uns-lab-neg-"))
    run(["git", "worktree", "add", "--detach", str(wt), ref])
    compose = ["docker", "compose", "-f", str(wt / "docker-compose.yml"), "--project-directory", str(wt)]
    env = {"UNITS": "1", "FORMAT": "sparkplug", "GIT_COMMIT": out(["git", "rev-parse", ref])}
    r = Run(args, spec, security_negative=ref)
    try:
        run(["docker", "compose", "down", "-v"], check=False)
        r.log(f"negative control: starting the stack at {ref} ({env['GIT_COMMIT'][:12]}) from {wt}")
        run([*compose, "up", "-d", "--build"], env=env)
        r.mark(f"stack at {ref} started")
        end = time.monotonic() + 240
        while time.monotonic() < end:
            if r.db_ready() and int(psql1("select count(distinct tag) from samples") or 0) > 0:
                break
            time.sleep(5)
        time.sleep(20)
        Security(r, PART3).run_all()
    except Exception as e:
        r.log(f"run aborted: {e!r}")
        r.results.setdefault("RUN", {"passed": False, "actual": f"aborted: {e}", "evidence": []})
        spec["tests"].append({"id": "RUN", "title": "Run completed", "fs": [], "phase": "-", "acceptance": "The run completes."})
    finally:
        for svc in ("edge", "historian", "broker", "dcs-sim"):
            text = ANSI.sub("", run([*compose, "logs", svc, "--no-log-prefix", "--no-color"], check=False).stdout)
            r.evidence(f"logs/{svc}.log.gz", gzip.compress(text.encode()))
        code = r.write()
        if not args.keep:
            run([*compose, "down", "-v"], env=env, check=False)
        run(["git", "worktree", "remove", "--force", str(wt)], check=False)
    return 0 if code else 1  # the negative control passes when the tests fail


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--render", action="store_true", help="only render docs/validation/spec.md")
    ap.add_argument("--phases", default=",".join(ALL_PHASES), help="comma-separated subset of " + ",".join(ALL_PHASES))
    ap.add_argument("--no-build", action="store_true")
    ap.add_argument("--keep", action="store_true", help="leave the stack running afterwards")
    ap.add_argument("--quick", action="store_true", help="shortened phases, to try the runner out (not for record)")
    ap.add_argument("--skip-security", action="store_true", help="skip the security tests (not for record)")
    ap.add_argument("--security-only", action="store_true", help="IQ and the security tests only (not for record)")
    ap.add_argument("--security-negative", metavar="REF", help="run the security tests against the stack at REF (e.g. part3): negative control")
    args = ap.parse_args()
    spec = load_spec()
    (ROOT / "docs" / "validation").mkdir(parents=True, exist_ok=True)
    (ROOT / "docs" / "validation" / "spec.md").write_text(render(spec))
    if args.render:
        return 0
    if args.security_negative:
        return security_negative(args, spec)
    phases = [p for p in ALL_PHASES if p in args.phases.split(",")]
    if "baseline" not in phases:
        sys.exit("the baseline phase is required")
    if args.security_only:
        phases = []
    r = Run(args, spec)
    try:
        r.start()
        r.iq()
        if not args.skip_security:
            Security(r, PART4).run_all()
        for ph in phases:
            r.run_phase(ph)
        if phases:
            r.collect()
            r.judge()
    except Exception as e:  # keep what we have: a failed run is still a record
        r.log(f"run aborted: {e!r}")
        r.results.setdefault("RUN", {"passed": False, "actual": f"aborted: {e}", "evidence": []})
        spec["tests"].append({"id": "RUN", "title": "Run completed", "fs": [], "phase": "-", "acceptance": "The run completes."})
    finally:
        code = r.write()
        if not args.keep:
            run(["docker", "compose", "down", "-v"], check=False)
    return code


if __name__ == "__main__":
    sys.exit(main())
