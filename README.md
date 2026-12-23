# Pharma UNS lab

A unified namespace (UNS) for a simulated pharma production suite, built the way a GMP site would
want its connectivity built: every value keeps its source timestamp and its quality from the
control system to the historian, and every step is measured.

Part 1 is the data path (`git tag part1`); part 2 adds store-and-forward and measures what
reaches the historian through an outage.

```
DCS simulator ──OPC UA──┐
(DeltaV-style batch)    ├─> Rust edge gateway ──MQTT──> HiveMQ CE ──> Rust historian ──> TimescaleDB
Energy meters ─Modbus───┘    JSON UNS or Sparkplug B
```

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
  transaction, rows keyed on (tag, source time) so a repeat is stored once and counted, Sparkplug
  alias state kept in the database, and the Sparkplug primary host `STATE`.
- **A watchdog counter** in every simulated reactor (+1 a second), so loss is counted exactly.
- Two Docker networks, `plant` and `uns`, so the edge's uplink can be cut on its own.

## Run it

Needs Docker with Compose.

```sh
docker compose up -d --build                       # JSON, 1 unit
FORMAT=sparkplug UNITS=50 docker compose up -d     # Sparkplug B, 50 units
docker compose exec db psql -U postgres -d historian \
  -c "select tag, value, value_text, quality, source_time from samples order by source_time desc limit 20"
tools/bench.sh                                     # the part 1 measurements
SCENARIO=cut OUTAGE_S=600 FORMAT=sparkplug UNITS=200 tools/faults.sh   # one part 2 fault run
tools/part2-matrix.sh a                            # the part 2 runs (steady, a, b, c)
```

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

## What it does not do yet

- No recovery of what the edge never saw: an edge that is down misses DCS values, which only the
  DCS's own history (OPC UA HistoryRead) could fill in.
- No validation package. Part 3: GAMP 5 category assessment, URS/FS, test scripts with acceptance
  criteria, an automated OQ run that produces evidence and a traceability matrix.
- No security. OPC UA runs with security mode None, MQTT has no TLS or logins, everything is on two flat
  Docker networks. Part 4: zones and conduits (IEC 62443), a DMZ broker bridge, and tests of what
  each zone cannot reach.
- One laptop. Numbers show trade-offs, not product figures.

## Licence

MIT, except `uns/proto/sparkplug_b.proto`, which is Eclipse Tahu's Sparkplug B schema under the
Eclipse Public License 2.0.
