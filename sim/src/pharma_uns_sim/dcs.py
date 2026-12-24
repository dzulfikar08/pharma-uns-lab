"""A DeltaV-style batch area served over OPC UA.

Not DeltaV and not based on Emerson's software: the address space only borrows the shape of
a batch DCS (control modules with PV/SP/OUT parameters, an ISA-88 unit running phases of a
recipe, alarms as module parameters) so the edge gateway has realistic data to map.

Each unit is a pair: a conjugation reactor CR-<n> and a UF/DF skid UF-<n>. Every simulated
second each analog parameter gets a new value with the simulator's own source timestamp.
Sensors sometimes go Uncertain or Bad, the way a fouled pH probe or a broken transmitter does.
"""

from __future__ import annotations

import argparse
import asyncio
import json
import logging
import math
import os
import random
import time
from dataclasses import dataclass, field
from datetime import datetime, timezone

from asyncua import Server, ua
from asyncua.common.utils import ServiceError
from asyncua.crypto.permission_rules import USER_TYPES, User, UserRole

log = logging.getLogger("dcs-sim")

NS_URI = "urn:pharma-uns-lab:dcs-sim"

# ISA-88 recipe for the conjugation reactor: (phase, seconds, temperature setpoint degC, pH setpoint)
RECIPE = "ADC-CONJ-v3"
PHASES = [
    ("CHARGE_MAB", 40, 22.0, 7.2),
    ("REDUCE", 60, 37.0, 7.0),
    ("CONJUGATE", 90, 25.0, 6.8),
    ("QUENCH", 30, 22.0, 7.0),
    ("TRANSFER", 30, 22.0, 7.0),
]
PHASE_STATES = ["IDLE", "RUNNING", "HOLDING", "HELD", "RESTARTING", "COMPLETE", "ABORTED"]

# Quality codes used by the simulator (standard OPC UA status codes).
GOOD = ua.StatusCode(ua.StatusCodes.Good)
UNCERTAIN = ua.StatusCode(ua.StatusCodes.UncertainSensorNotAccurate)
BAD = ua.StatusCode(ua.StatusCodes.BadSensorFailure)


@dataclass
class Param:
    node: object
    nodeid: ua.NodeId
    vtype: ua.VariantType
    value: object
    status: ua.StatusCode = field(default_factory=lambda: GOOD)


class Unit:
    """One conjugation reactor and its UF/DF skid."""

    def __init__(self, n: int, rng: random.Random):
        self.n = n
        self.rng = rng
        self.cr = f"CR-{100 + n}"
        self.uf = f"UF-{200 + n}"
        self.params: dict[str, Param] = {}
        self.batch_seq = 0
        self.phase_idx = -1
        self.phase_left = 0.0
        self.temp = 22.0 + rng.uniform(-0.3, 0.3)
        self.ph = 7.2
        self.bad_until: dict[str, float] = {}
        self.t0 = rng.uniform(0, 100)
        # Watchdog counter: +1 every scan, so a consumer can count exactly what it missed.
        self.watchdog = 0

    async def build(self, server: Server, idx: int, area) -> None:
        async def obj(parent, name):
            return await parent.add_object_with_id(ua.NodeId(f"{name}", idx), ua.QualifiedName(name, idx))

        async def var(parent, path, initial, vtype):
            nid = ua.NodeId(path, idx)
            node = await parent.add_variable_with_id(nid, ua.QualifiedName(path.rsplit("/", 1)[-1], idx), ua.Variant(initial, vtype))
            self.params[path] = Param(node, nid, vtype, initial)
            if path.endswith("/SP"):
                # Setpoints are writable, as an operator's are on a DCS; who may write is the
                # server's permission check (part 4: nobody, through this interface).
                await node.set_writable()

        cr = await obj(area, self.cr)
        uf = await obj(area, self.uf)
        tic = await obj(cr, f"{self.cr}/TIC-{100 + self.n}")
        aic = await obj(cr, f"{self.cr}/AIC-{100 + self.n}")
        sic = await obj(cr, f"{self.cr}/SIC-{100 + self.n}")
        fic = await obj(uf, f"{self.uf}/FIC-{200 + self.n}")
        pit = await obj(uf, f"{self.uf}/PIT-{200 + self.n}")
        D, S, B, I = ua.VariantType.Double, ua.VariantType.String, ua.VariantType.Boolean, ua.VariantType.Int32
        t, a, s, f, p = (f"{self.cr}/TIC-{100 + self.n}", f"{self.cr}/AIC-{100 + self.n}", f"{self.cr}/SIC-{100 + self.n}",
                         f"{self.uf}/FIC-{200 + self.n}", f"{self.uf}/PIT-{200 + self.n}")
        for parent, path, init, vt in [
            (tic, f"{t}/PV", 22.0, D), (tic, f"{t}/SP", 22.0, D), (tic, f"{t}/OUT", 0.0, D), (tic, f"{t}/HI_ALM", False, B),
            (aic, f"{a}/PV", 7.2, D), (aic, f"{a}/SP", 7.2, D),
            (sic, f"{s}/PV", 0.0, D),
            (fic, f"{f}/PV", 0.0, D),
            (pit, f"{p}/PV", 0.0, D),
            (cr, f"{self.cr}/BATCH_ID", "", S), (cr, f"{self.cr}/RECIPE", RECIPE, S),
            (cr, f"{self.cr}/PHASE", "", S), (cr, f"{self.cr}/PHASE_STATE", "IDLE", S), (cr, f"{self.cr}/STEP", 0, I),
            (cr, f"{self.cr}/WATCHDOG", 0, I),
        ]:
            await var(parent, path, init, vt)
        self.tags = dict(t=t, a=a, s=s, f=f, p=p)

    def _quality(self, path: str, now: float) -> ua.StatusCode:
        until = self.bad_until.get(path)
        if until and now < until:
            return BAD if path.endswith("/PV") and "AIC" not in path else UNCERTAIN
        if until:
            del self.bad_until[path]
        return GOOD

    def step(self, dt: float, now: float, fault_rate: float) -> list[tuple[str, object, ua.StatusCode]]:
        """Advance the unit by dt seconds; return the parameters that changed."""
        out: list[tuple[str, object, ua.StatusCode]] = []
        rng = self.rng
        t = self.tags

        # Batch sequencing (ISA-88 phases of one recipe, then a new batch).
        self.phase_left -= dt
        if self.phase_left <= 0:
            self.phase_idx += 1
            if self.phase_idx >= len(PHASES) or self.phase_idx == 0:
                if self.phase_idx >= len(PHASES):
                    out.append((f"{self.cr}/PHASE_STATE", "COMPLETE", GOOD))
                self.phase_idx = 0
                self.batch_seq += 1
                out.append((f"{self.cr}/BATCH_ID", f"B26-{self.n:03d}-{self.batch_seq:04d}", GOOD))
            name, secs, tsp, phsp = PHASES[self.phase_idx]
            self.phase_left = secs
            out += [
                (f"{self.cr}/PHASE", name, GOOD),
                (f"{self.cr}/PHASE_STATE", "RUNNING", GOOD),
                (f"{self.cr}/STEP", self.phase_idx + 1, GOOD),
                (f"{t['t']}/SP", tsp, GOOD),
                (f"{t['a']}/SP", phsp, GOOD),
            ]
        name, _, tsp, phsp = PHASES[self.phase_idx]

        # Process values: first-order response to setpoint plus noise.
        self.temp += (tsp - self.temp) * min(1.0, dt / 20.0) + rng.gauss(0, 0.05)
        self.ph += (phsp - self.ph) * min(1.0, dt / 15.0) + rng.gauss(0, 0.01)
        out_pct = max(0.0, min(100.0, 50 + (tsp - self.temp) * 8))
        agit = 120.0 + 10 * math.sin((now + self.t0) / 30) + rng.gauss(0, 0.5) if name != "TRANSFER" else 40.0
        uf_active = name in ("QUENCH", "TRANSFER")
        flow = (35.0 + rng.gauss(0, 0.4)) if uf_active else max(0.0, rng.gauss(0.0, 0.02))
        tmp = (0.8 + rng.gauss(0, 0.02)) if uf_active else max(0.0, rng.gauss(0.0, 0.005))

        # Occasional sensor faults: a few seconds of Bad or Uncertain quality.
        for path in (f"{t['t']}/PV", f"{t['a']}/PV", f"{t['f']}/PV"):
            if path not in self.bad_until and rng.random() < fault_rate * dt:
                self.bad_until[path] = now + rng.uniform(3, 10)

        out += [
            (f"{t['t']}/PV", round(self.temp, 3), self._quality(f"{t['t']}/PV", now)),
            (f"{t['t']}/OUT", round(out_pct, 2), GOOD),
            (f"{t['a']}/PV", round(self.ph, 3), self._quality(f"{t['a']}/PV", now)),
            (f"{t['s']}/PV", round(agit, 2), GOOD),
            (f"{t['f']}/PV", round(flow, 3), self._quality(f"{t['f']}/PV", now)),
            (f"{t['p']}/PV", round(tmp, 4), GOOD),
        ]
        self.watchdog += 1
        out.append((f"{self.cr}/WATCHDOG", self.watchdog, GOOD))
        hi = self.temp > tsp + 1.5
        if hi != self.params[f"{t['t']}/HI_ALM"].value:
            out.append((f"{t['t']}/HI_ALM", hi, GOOD))
        return out


class Users:
    """Username/password from a file of `user:password` lines (generated by tools/pki.sh)."""

    def __init__(self, path: str) -> None:
        self.users = dict(line.strip().split(":", 1) for line in open(path) if ":" in line)

    def get_user(self, iserver, username=None, password=None, certificate=None):
        if username is not None and password is not None and self.users.get(username) == password:
            return User(role=UserRole.User, name=username)
        log.warning("session refused for user %r", username)
        return None


class ReadOnly:
    """Users may read, browse and subscribe; nobody may write values or call methods."""

    DENIED = {ua.NodeId(ua.ObjectIds.WriteRequest_Encoding_DefaultBinary),
              ua.NodeId(ua.ObjectIds.CallRequest_Encoding_DefaultBinary),
              ua.NodeId(ua.ObjectIds.HistoryUpdateRequest_Encoding_DefaultBinary)}
    ALLOWED = {ua.NodeId(t) for t in USER_TYPES} - DENIED

    def check_validity(self, user: User, action_type_id: ua.NodeId, body, /) -> bool:
        ok = user.role == UserRole.User and action_type_id in self.ALLOWED
        if not ok and action_type_id in self.DENIED:
            log.warning("request %s denied for user %r", action_type_id, user.name)
        return ok


def pinned(trusted_dir: str):
    """Certificate validator: only client certificates whose DER is in trusted_dir, inside their validity."""
    from cryptography.hazmat.primitives.serialization import Encoding

    trusted = {open(os.path.join(trusted_dir, f), "rb").read() for f in os.listdir(trusted_dir)}

    async def validate(cert, app_description) -> None:
        if cert.public_bytes(Encoding.DER) not in trusted:
            log.warning("client certificate refused: %s", cert.subject.rfc4514_string())
            raise ServiceError(ua.StatusCodes.BadCertificateUntrusted)
        now = datetime.now(timezone.utc)
        if not (cert.not_valid_before_utc <= now <= cert.not_valid_after_utc):
            raise ServiceError(ua.StatusCodes.BadCertificateTimeInvalid)

    return validate


async def run(args: argparse.Namespace) -> None:
    # OPCUA_CERT set: Basic256Sha256 SignAndEncrypt only, pinned client certificates, username login,
    # read-only users. Otherwise security mode None and anonymous (parts 1 to 3).
    cert = os.environ.get("OPCUA_CERT")
    server = Server(user_manager=Users(os.environ["OPCUA_USERS"]) if cert else None)
    await server.init()
    server.set_endpoint(f"opc.tcp://0.0.0.0:{args.port}/dcs")
    server.set_server_name("pharma-uns-lab DCS simulator (DeltaV-style, not DeltaV)")
    if cert:
        await server.set_application_uri("urn:pharma-uns-lab:dcs-sim")
        await server.load_certificate(cert)
        await server.load_private_key(os.environ["OPCUA_KEY"])
        server.set_security_policy([ua.SecurityPolicyType.Basic256Sha256_SignAndEncrypt], permission_ruleset=ReadOnly())
        server.set_identity_tokens([ua.UserNameIdentityToken])
        server.set_certificate_validator(pinned(os.environ["OPCUA_TRUSTED_CLIENTS"]))
        log.info("security: Basic256Sha256 SignAndEncrypt, username, pinned client certificates, read-only")
    else:
        server.set_security_policy([ua.SecurityPolicyType.NoSecurity])
    idx = await server.register_namespace(NS_URI)
    area = await server.nodes.objects.add_object_with_id(ua.NodeId("ADC-SUITE-1", idx), ua.QualifiedName("ADC-SUITE-1", idx))
    rng = random.Random(args.seed)
    units = [Unit(n + 1, rng) for n in range(args.units)]
    for u in units:
        await u.build(server, idx, area)
    nparams = sum(len(u.params) for u in units)
    log.info("serving %d units, %d parameters, namespace %s (ns=%d)", len(units), nparams, NS_URI, idx)

    # Reference log for the qualification run (tools/oq.py): every value written for the units in
    # --truth-units, with its status code and source timestamp in ms (as the edge reads it).
    truth_units = {int(x) for x in args.truth_units.split(",") if x.strip()}
    truth = open(args.truth_file, "a", buffering=1 << 16) if truth_units else None
    if truth:
        log.info("reference log for units %s in %s", sorted(truth_units), args.truth_file)

    stats = {"writes": 0, "late": 0}
    # Units are stepped in SLOTS slots spread over each period, the way a DCS scans its modules at
    # different moments: unit n updates in slot n % SLOTS. Every parameter still updates at --rate.
    slots = 10
    async with server:
        period = 1.0 / args.rate
        slot_dt = period / slots
        next_t = time.monotonic()
        last_report = time.monotonic()
        tick = 0
        while True:
            now = time.time()
            ts = datetime.now(timezone.utc)
            slot = tick % slots
            for u in units:
                if u.n % slots != slot:
                    continue
                for path, value, status in u.step(period, now, args.fault_rate):
                    p = u.params[path]
                    p.value, p.status = value, status
                    dv = ua.DataValue(ua.Variant(value, p.vtype), StatusCode=status, SourceTimestamp=ts, ServerTimestamp=ts)
                    await server.write_attribute_value(p.nodeid, dv)
                    stats["writes"] += 1
                    if truth and u.n in truth_units:
                        ms = int(ts.timestamp()) * 1000 + ts.microsecond // 1000
                        truth.write(json.dumps({"node": path, "v": value, "q": status.value, "ms": ms}) + "\n")
            tick += 1
            next_t += slot_dt
            delay = next_t - time.monotonic()
            if delay > 0:
                await asyncio.sleep(delay)
            else:
                stats["late"] += 1
                next_t = time.monotonic()
            if time.monotonic() - last_report >= 10:
                if truth:
                    truth.flush()
                log.info("writes/s %.0f, late slots %d", stats["writes"] / (time.monotonic() - last_report), stats["late"])
                stats = {"writes": 0, "late": 0}
                last_report = time.monotonic()


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--units", type=int, default=int(os.environ.get("UNITS", "1")))
    ap.add_argument("--rate", type=float, default=float(os.environ.get("RATE_HZ", "1")), help="updates per second per parameter")
    ap.add_argument("--port", type=int, default=4840)
    ap.add_argument("--seed", type=int, default=7)
    ap.add_argument("--fault-rate", type=float, default=float(os.environ.get("FAULT_RATE", "0.002")),
                    help="chance per second that a sensor goes Bad/Uncertain for 3-10 s")
    ap.add_argument("--truth-units", default=os.environ.get("TRUTH_UNITS", ""),
                    help="comma-separated unit numbers whose every write is logged to --truth-file")
    ap.add_argument("--truth-file", default=os.environ.get("TRUTH_FILE", "/tmp/truth.jsonl"))
    args = ap.parse_args()
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(name)s %(message)s")
    logging.getLogger("asyncua").setLevel(logging.WARNING)
    asyncio.run(run(args))


if __name__ == "__main__":
    main()
