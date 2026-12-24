# Part 1: DCS to historian, JSON or Sparkplug B

What it takes to move a batch suite's data from the control system to a historian through an MQTT
unified namespace, with every value keeping its source timestamp and quality, and what each part of
the path costs. Same pipeline, two payload formats, four plant sizes.

## Setup

- Apple M6 (Mac mini), Docker through Kiri: a Linux VM with 8 CPUs and 10 GB. An idle Kubernetes
  cluster and another lab's containers were running in the same VM, so compare rows with each other,
  not with other machines.
- HiveMQ CE 2025.5, TimescaleDB 2.24 on PostgreSQL 17, the Rust edge and historian built in release
  mode, the simulators on Python 3.12.
- One unit = a conjugation reactor and a UF/DF skid: 14 DCS parameters. Every analog value gets a new
  value each second; batch id, phase, recipe, setpoints and alarms change when the batch does. The
  first 50 units also have an energy meter on Modbus (3 registers polled each second). Units are
  scanned in ten slots across each second.
- Edge: one OPC UA subscription, publishing interval 250 ms, at most 500 data changes per publish.
  MQTT QoS 1.
- `tools/bench.sh`: fresh tables, the pipeline restarted with that format and size, 20 s to settle,
  60 s measured. Delay = when the historian got the message minus the value's source timestamp,
  for values created inside the window.

## Results

| Units | Tags | Format | Samples/s | Changing PVs per tag/s | Messages/s | Bytes per sample | DCS delay p50 / p95 / p99 | Meter delay p50 / p99 | Seq gaps / rebirths |
|---:|---:|---|---:|---:|---:|---:|---|---|---|
| 50 | 850 | JSON | 418 | 1.003 | 407 | 93.0 | 135 / 237 / 240 ms | 3 / 13 ms | – |
| 50 | 850 | Sparkplug B | 417 | 1.000 | 146 | 40.3 | 145 / 247 / 252 ms | 1 / 11 ms | 0 / 0 |
| 500 | 7,150 | JSON | 2,819 | 1.002 | 2,739 | 94.1 | 148 / 250 / 264 ms | 1 / 41 ms | – |
| 500 | 7,150 | Sparkplug B | 2,815 | 1.000 | 1,015 | 41.2 | 165 / 271 / 291 ms | 1 / 23 ms | 0 / 0 |
| 1,000 | 14,150 | JSON | 4,918 | **0.901** | 4,630 | 94.5 | 207 / **6,425 / 7,872** ms | 3 / **7,789** ms | – |
| 1,000 | 14,150 | Sparkplug B | 5,430 | 0.993 | 1,955 | 41.3 | 154 / 257 / 340 ms | 1 / 34 ms | 0 / 0 |

Bytes per sample include the topic. CPU, as a share of one core, averaged over the window:

| Units | Format | Edge | Broker | Historian | DCS simulator |
|---:|---|---:|---:|---:|---:|
| 500 | JSON | 3.2 % | 20.6 % | 1.1 % | 6.7 % |
| 500 | Sparkplug B | 2.0 % | 14.5 % | 0.9 % | 7.1 % |
| 1,000 | JSON | 8.8 % | 58.3 % | 2.1 % | 32.9 % |
| 1,000 | Sparkplug B | 3.2 % | 23.6 % | 1.6 % | 15.9 % |

Raw numbers, including the 1-unit runs: [results/part1.csv](results/part1.csv).

### What the numbers say

- **The delay is the OPC UA publishing interval.** Source to historian is 135 to 165 ms at the
  median and about 250 to 290 ms at p99, for either format, up to 500 units. The meters, whose
  timestamp is the poll itself, show what the rest of the path costs: 1 to 3 ms at the median.
  A value waits up to one publishing interval (250 ms) in the DCS's subscription before it leaves.
  With one unit the delay is whatever phase the subscription happens to land on relative to the
  unit's scan (183 ms in the JSON run, 223 ms in the Sparkplug run), so the 1-unit rows say nothing
  about the formats.
- **Sparkplug B is less than half the bytes.** About 41 bytes per sample against 93 to 95 for JSON,
  topic included. JSON repeats the full topic (`labpharma/sg01/adc-suite-1/conjugation/cr-101/tic-101/pv`)
  and a readable payload with every value. Sparkplug sends a metric's name once in the device's birth,
  then a numeric alias, and groups a device's changes into one message: 2.8 samples per message at
  500 units.
- **At 1,000 units JSON fell behind, Sparkplug B did not.** JSON needed 4,630 messages per second,
  the broker went to 58 % of a core, and values arrived up to 7.9 s late; one in ten changes of the
  always-changing PVs had not arrived inside the window. The meter values, which skip OPC UA, were
  7.8 s late too, so the backlog was in the MQTT path, not in the DCS. Sparkplug B carried more
  samples in 1,955 messages per second and kept its p99 at 340 ms. I did not dig further into which
  part of the MQTT path saturated first.
- **Quality travels, mostly.** The DCS simulator puts sensors into Bad or Uncertain for a few seconds
  now and then; from 54 samples per run at 50 units to 836 at 1,000 reached the historian with quality
  below Good, in both formats. *Correction, found in Part 3:* all of those were Uncertain. OPC UA
  servers send a Bad value without a value, and this edge dropped any sample without one, quality
  and all, so a failed sensor looked like one stuck at its last good value. The edge now keeps them
  as null with quality Bad ([validation summary](validation/summary.md)).

## Four things that broke on the way

The first runs looked fine at 50 units and fell apart at 500. Each of these is a default somewhere
in the stack, and each one would turn up on a real site.

### 1. Nagle's algorithm capped MQTT at about 1,060 messages a second

At 500 units, JSON and Sparkplug B both stopped at the same message rate, about 1,060 per second,
whatever the payload size. rumqttc writes and flushes each packet on its own and leaves Nagle's
algorithm on (`tcp_nodelay: false`), so each small publish waited for the previous one's ACK.
Turning it off (`set_tcp_nodelay(true)` on the event loop's network options), JSON at 500 units:

| | Nagle on (rumqttc default) | Nagle off |
|---|---:|---:|
| Samples/s | 1,087 | 2,632 |
| Changing PVs per tag/s | 0.45 | 0.97 |
| DCS delay p50 / p99 | 986 / 1,142 ms | 177 / 289 ms |
| Meter delay p50 / p99 | 763 / 867 ms | 2 / 17 ms |

(40 s windows, before the other fixes below.)

### 2. One big OPC UA publish dropped the session

At 1,000 units the edge kept disconnecting from the DCS: `BadDecodingError: Array length 1624
exceeds decoding limit 1000`. async-opcua refuses any array longer than 1,000 entries by default,
and one publish response carried 1,073 to 1,624 data changes. The fix is on the subscription, not
the decoder: `MaxNotificationsPerPublish` = 500, and the server sends the rest straight away with
`MoreNotifications` set. Raising the decoding limit would also work, until the next burst.

### 3. A birth without every metric meant a rebirth every 5 seconds

The edge sends its Sparkplug births once it has a value for every tag, or after 10 s. At 500 units
3 of 7,150 tags had no value by then, so they were missing from their device's DBIRTH. When one of
them changed, the historian got data for an alias it had never seen, and did what Sparkplug says:
asked for a rebirth. Every rebirth is 1,051 messages. Now every metric goes into the birth; one
without a value goes as `is_null` with its datatype from the tag model (`type:` in
[`config/uns.yaml`](../config/uns.yaml)), which is one more reason for a UNS to declare its types.

### 4. HiveMQ's per-client queue dropped the end of the birth burst

Even with complete births, the historian still asked for one rebirth at every start: data came for
the last ~50 UF/DF skids before their DBIRTHs. Their births were stamped before the rebirth was
requested and never arrived, so they were lost, not reordered. HiveMQ CE keeps a queue per client
for messages it can't deliver yet, 1,000 by default, and with the default strategy `discard` it
drops new messages once it is full. A birth burst at 500 units is 1,051 messages.

| HiveMQ `max-queue-size` | Starts with data for unknown aliases | Rebirths per start |
|---|---:|---:|
| image default (1,000) | 4 of 4 | 1 |
| 1,000, set in config.xml | 3 of 3 | 3 |
| 20,000, set in config.xml | 0 of 3 | 0 |

The lab now sets 20,000 ([`broker/config.xml`](../broker/config.xml)). The broker logged nothing
when it dropped them. A bigger queue only moves the limit: a subscriber that falls far enough
behind will still lose messages, which is part of what part 2 measures.

## Limits

- One machine, shared with other containers; numbers show the trade-offs, not product figures.
- The DCS is a Python simulator, not DeltaV; at 1,000 units it used up to a third of a core and
  kept to its schedule (0 late scan slots).
- QoS 1 everywhere, no persistence on the broker, no store-and-forward on the edge: part 2.
- No security: part 4.
- Earlier passes, kept for the record: [results/part1-first-pass.csv](results/part1-first-pass.csv)
  (Nagle on) and [results/part1-before-fixes.csv](results/part1-before-fixes.csv) (Nagle off, before
  fixes 2 to 4).
