# Pharma UNS lab

A unified namespace (UNS) for a simulated pharma production suite, built the way a GMP site would
want its connectivity built: every value keeps its source timestamp and its quality from the
control system to the historian, and every step is measured.

Part 1 is the data path (`git tag part1`); part 2 adds store-and-forward and measures what
reaches the historian through an outage; part 3 is a validation package with an automated IQ/OQ
run (`git tag part3`); part 4 puts it in zones and conduits (IEC 62443), with TLS, logins and topic
permissions, a bridge through a DMZ broker, and security tests in the validation run.

```
 control zone         site operations zone                       DMZ               enterprise zone
 DCS simulator ─OPC UA─┐
 (DeltaV-style batch)  ├─> Rust edge ─MQTT/TLS─> HiveMQ CE <── Rust bridge ──> HiveMQ CE <── Rust historian ──> TimescaleDB
 Energy meters ─Modbus─┘   Sparkplug B           (site)                        (DMZ)
```

Parts 1 to 3 ran on two flat networks with plain MQTT and also a JSON format; see the part3 tag for
that stack.

- **DCS simulator** (`sim/`, Python, asyncua): an antibody-drug conjugate (ADC) suite. Each unit is a
  conjugation reactor and a UF/DF skid. The address space borrows the shape of a batch DCS:
  control modules with PV/SP/OUT parameters (`CR-101/TIC-101/PV`), an ISA-88 unit running the
  phases of a recipe (`CHARGE_MAB`, `REDUCE`, `CONJUGATE`, `QUENCH`, `TRANSFER`) with a batch id and
  phase state, and a high-temperature alarm. Sensors sometimes go Bad or Uncertain for a few
  seconds. It is **not DeltaV** and not based on Emerson's software; it only mimics how such data is
  shaped. Units are scanned at staggered moments across each second, as a DCS scans its modules.
- **Energy meters** (`sim/`, pymodbus): one per unit, float32 registers.
- **Edge gateway** (`edge/`, Rust, async-opcua, tokio-modbus, rumqttc): one OPC UA subscription on
  the DCS, Modbus polling of the meters, and the tag map from [`config/uns.yaml`](config/uns.yaml)
  (ISA-95 levels: enterprise/site/area/line/cell). Two output formats:
  - `FORMAT=json`: one message per sample on its full topic,
    `labpharma/sg01/adc-suite-1/conjugation/cr-101/tic-101/pv` → `{"v":37.12,"q":"good","t":1798000000000}`.
  - `FORMAT=sparkplug`: Sparkplug B. NBIRTH with `bdSeq` and NDEATH as the MQTT will, a DBIRTH per
    device with every metric's name, alias, datatype, value and quality, then one DDATA per device
    per OPC UA publish with metrics by alias. Quality travels as the `Quality` property
    (192/64/0) and is only repeated when it changes. Answers `Node Control/Rebirth`.
- **HiveMQ CE** as the broker.
- **Historian** (`historian/`, Rust, tokio-postgres): subscribes to both, learns Sparkplug aliases
  from births, checks the `seq` of every Sparkplug message, asks for a rebirth on data for an
  unknown alias, and writes every sample to a TimescaleDB hypertable with binary COPY: source time,
  tag, value, quality, format and the time it arrived.

Both formats give the historian the same tag names, so the same queries work on either.

Part 2 added:

- **A journal at the edge** (`edge/src/store.rs`, SQLite in WAL mode): every sample is written
  before it is published and marked delivered on the broker's PUBACK. After a link cut, a broker
  restart or an edge restart, the rest goes out again flagged as stored (`is_historical` in
  Sparkplug, `"h":true` in JSON), live data first (`BACKFILL=live-first`) or after the backlog
  (`in-order`), at most `BACKFILL_RATE` samples a second (default 10,000). A Sparkplug edge publishes
  only while the historian's `STATE` is online.
- **A historian that acknowledges only what it has committed**: a persistent session, PUBACK after the
  transaction, rows keyed on (tag, source time) so a repeat is stored once and counted (part 3 adds
  value and quality to the key), Sparkplug
  alias state kept in the database, and the Sparkplug primary host `STATE`.
- **A watchdog counter** in every simulated reactor (+1 a second), so loss is counted exactly.
- Two Docker networks, `plant` and `uns`, so the edge's uplink can be cut on its own.

Part 3 added:

- **A validation package** ([docs/validation/](docs/validation/)): a [plan](docs/validation/plan.md)
  with the GAMP 5 category of each component, and one spec file,
  [validation/spec.yaml](validation/spec.yaml), holding the user requirements, functional spec,
  risk assessment (GAMP 5 method) and test scripts with acceptance criteria, rendered to
  [spec.md](docs/validation/spec.md) with a generated traceability matrix.
- **An automated qualification run** (`tools/oq.py`): builds from a clean commit, checks the
  installation (image revision labels, configuration hashes, versions, schema and role), then runs
  a baseline, a 10-minute link cut, a broker restart, a 5-minute historian outage, an edge kill and
  an edge clock 5 s ahead, judges 11 operational tests, and writes a report, evidence and a SHA-256
  manifest to `docs/validation/runs/<run id>/`.
- **A reference log** in the DCS simulator (`TRUTH_UNITS`): every value it writes for five units,
  which the accuracy tests compare with the historian field by field.
- **Two fixes the first runs found**: the edge dropped Bad values (OPC UA sends them without a
  value), and the historian dropped the second of two values with the same source time. Rows are now
  keyed on (tag, source time, value, quality), and Bad values are stored as null with quality 0.
- **The historian writes as `historian_writer`**, a role that can insert and read samples but not
  update, delete or truncate them.

Part 4 added ([docs/validation/security.md](docs/validation/security.md)):

- **Four zones** (control, site operations, DMZ, enterprise), each an internal Docker network with
  no route out. The containers on two networks are the conduits (edge, bridge, historian), every
  connection across a boundary is opened towards the DMZ, and no port is published on the host.
- **A bridge** (`bridge/`, Rust) from the site broker to a second HiveMQ CE in the DMZ. It
  acknowledges a site message only after the DMZ broker has, resends what the DMZ broker hadn't
  acknowledged after a reconnect, republishes the historian's Sparkplug STATE on the site (online
  only while its DMZ link is up, so the edge journals through a DMZ outage), and lets only rebirth
  requests down.
- **TLS and logins.** MQTT on 8883 only, a client certificate from the lab CA, a login per identity
  (salted PBKDF2 hashes, HiveMQ's file RBAC extension) and topic permissions per identity. OPC UA
  Basic256Sha256 SignAndEncrypt with both certificates pinned, a username, and a read-only user.
  `tools/pki.sh` generates every certificate, key and password per installation into `pki/` and
  `secrets/` (gitignored). The broker image's unauthenticated remote JMX is switched off.
- **Security tests in the validation run** (OQ-14 to OQ-18, IQ-05): a reachability matrix from
  every container to every address and port, broker authentication and topic permissions with
  positive controls, OPC UA, and the command path; the same probes against the Part 3 stack as a
  negative control.

## Run it

Needs Docker with Compose.

```sh
tools/pki.sh                                       # once: certificates, keys, passwords into pki/ and secrets/ (gitignored)
UNITS=50 docker compose up -d --build              # the zoned stack, 50 units
docker compose exec db psql -U postgres -d historian \
  -c "select tag, value, value_text, quality, source_time from samples order by source_time desc limit 20"
uv run tools/oq.py                                 # the qualification run, IQ + security + OQ (about an hour)
uv run tools/oq.py --quick                         # the same with short phases, not for record
uv run tools/oq.py --security-only                 # IQ and the security tests only, not for record
uv run tools/oq.py --security-negative part3       # the security tests against the part 3 stack (negative control)
```

The part 1 to 3 tools (`tools/bench.sh`, `tools/faults.sh`, `tools/part2-matrix.sh`) are written
for the earlier stack: run them from the part3 tag.

The part 2 runs compare against the part 1 edge, built from its tag:

```sh
git worktree add /tmp/pharma-uns-lab-part1 part1
docker build --target edge -t pharma-uns-lab-edge:part1 /tmp/pharma-uns-lab-part1
```

Since part 2, each unit has a 15th DCS parameter (the watchdog), so `tools/bench.sh` now counts
900 tags at 50 units where part 1 counted 850.

## Measurements

[docs/part1.md](docs/part1.md), raw numbers in [docs/results/part1.csv](docs/results/part1.csv). Write-up: [A pharma UNS, from DCS to historian](https://dzulfikar.com/articles/pharma-uns-lab/). In short:

- Source to historian took 135 to 165 ms at the median and 240 to 291 ms at p99 up to 500 units,
  for either format: almost all of it is the 250 ms OPC UA publishing interval. Edge to broker to
  historian took 1 to 3 ms at the median.
- Sparkplug B used about 41 bytes per sample against 93 to 95 for JSON, topic included.
- At 1,000 units (14,150 tags) JSON needed 4,630 messages per second and fell up to 7.9 s behind;
  Sparkplug B carried the same data in 1,955 messages per second with a p99 of 340 ms.
- Four defaults broke it on the way, each fixed and measured: Nagle's algorithm left on in the MQTT
  client, the OPC UA client's 1,000-entry array limit, Sparkplug births missing tags without a
  value yet, and HiveMQ CE's per-client queue of 1,000 dropping the end of a birth burst.

Part 2: [docs/part2.md](docs/part2.md), raw numbers in [docs/results/part2.csv](docs/results/part2.csv). Write-up: [What a PUBACK promises](https://dzulfikar.com/articles/pharma-uns-lab-store-and-forward/).
At 200 units (3,150 tags):

- With Sparkplug B nothing was lost through a 10-minute link cut, a broker restart or a 5-minute
  historian outage; the 860,000-value backlog of the cut went out in 88 s beside live data, whose
  p99 stayed at 234 ms.
- A PUBACK only means the broker has the message. Sent at 10,000 values a second, a JSON backlog
  overflowed the broker's queue for the historian and 280,000 values were lost after the edge had
  been told they were delivered; at 5,000 a second nothing was lost.
- Only Sparkplug knows the historian is gone (its `STATE`). With the historian down for 5 minutes the
  Sparkplug edge lost nothing and the JSON edge lost 57,264 of 255,140 watchdog values.
- Killing the edge loses what the DCS produced while it was dead, and nothing it had journaled.
- Sending the backlog before live data made fresh values 17 to 18 s late; live first kept them on
  time.
- The journal added 17 to 32 ms at p99 at 500 units.

Part 3: [validation plan](docs/validation/plan.md), [spec](docs/validation/spec.md),
[summary](docs/validation/summary.md), record run
[20261224T023443Z](docs/validation/runs/20261224T023443Z/report.md). Write-up: [What the validation run found](https://dzulfikar.com/articles/pharma-uns-lab-validation/). At 50 units (900 tags):

- The record run passed 15 of 15 tests. Against the simulator's own log of 61,335 value changes for
  five reference units, every one was in the historian with the same value, source time and
  quality, except inside the two windows where the edge was restarted.
- The first runs found two silent defects that Parts 1 and 2 had not: the edge dropped every Bad
  value, so a failed sensor looked like one stuck at its last good reading, and the historian
  dropped the second of two values with the same source time, so a reactor showed its batch
  complete for the whole next batch.
- The same run with the Part 1 edge fails 5 of 11 tests (450 watchdog values lost in the cut, Bad
  values missing, held data stored as live). It also exposed a bug in the runner, fixed before the
  record run was repeated.
- Killing the edge for 30 s lost 1,470 watchdog values (30 per unit), the stated residual risk.

Part 4: [security.md](docs/validation/security.md), [summary](docs/validation/summary.md), record run
[20261224T115753Z](docs/validation/runs/20261224T115753Z/report.md). Write-up: [Four zones and a bridge](https://dzulfikar.com/articles/pharma-uns-lab-zones/). At 50 units (900 tags):

- The record run passed 23 of 23 tests, the five security tests and the eleven from Part 3
  among them. 478 connection attempts between containers were open exactly where the zone model
  allows; both brokers refused every unauthenticated client; 14 of 14 publish and subscribe attempts
  went as the permissions say; the DCS refused every client but the edge, and refused the edge's
  setpoint write; only a rebirth request came down through the bridge.
- A 10-minute cut of the DMZ link lost nothing: the edge paused 5.5 s after the cut, kept its data
  in the journal, and the backlog arrived 29.9 s after the link came back. Killing the bridge for
  30 s lost nothing either.
- The extra hop and TLS cost nothing visible in latency: live DCS values p50 112 ms, p99 224 ms
  (Part 3: 136 / 243 ms; the 250 ms OPC UA publishing interval dominates).
- Against the Part 3 stack, the same probes failed all five security tests: an anonymous client got
  a fabricated reactor temperature into the historian, and the broker image's unauthenticated JMX
  was reachable from three containers.

## What it does not do yet

- No recovery of what the edge never saw: an edge that is down misses DCS values, which only the
  DCS's own history (OPC UA HistoryRead) could fill in.
- No procedures, performance qualification or approvals: the validation package shows the shape,
  and nobody has signed it ([plan](docs/validation/plan.md)).
- Security covers the interface, not the people and processes around it: no human users or remote
  access, nothing collects the refusal logs, nothing rotates or revokes a credential, images are
  pinned by tag and not scanned, and Docker networks stand in for firewalls
  ([security.md](docs/validation/security.md)).
- One laptop. Numbers show trade-offs, not product figures.

## Licence

MIT, except `uns/proto/sparkplug_b.proto`, which is Eclipse Tahu's Sparkplug B schema under the
Eclipse Public License 2.0.
