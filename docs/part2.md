# Part 2: store-and-forward, and what reaches the historian through an outage

Part 1 published straight to the broker: whatever the edge sent while the link, the broker or the
historian was down was gone. A GMP interface test asks four questions of a data path: is anything
lost, is anything stored twice, does order survive, and how long does it take to catch up. This part
adds store-and-forward and answers them for six faults.

## What changed

**Edge: a journal in front of MQTT.** Every sample is appended to a SQLite journal (WAL) before it is
published. The PUBACK of the message that carried it marks it delivered. Anything not marked after a
link cut, a broker restart or an edge restart is sent again when the link is back, flagged as
stored data: Sparkplug's `is_historical` on each metric, `"h":true` in JSON. A subscriber that shows
current values can then ignore it instead of showing a ten-minute-old temperature as now.

- After an outage, live data goes out at once and the backlog beside it (`BACKFILL=live-first`), or
  live data waits until the backlog is out (`in-order`).
- The backlog is sent at most `BACKFILL_RATE` samples a second (default 10,000; why below).
- Every failure rebuilds the MQTT connection from scratch; whatever the client library still held is
  dropped, because the journal has it. A link cut without a FIN or RST looks alive to TCP, so the edge
  also gives up on a connection after 10 s without a PUBACK while messages wait.
- Sparkplug: a new `bdSeq` per connection, births after every reconnect, and the edge publishes only
  while the primary host application's `STATE` is online (Sparkplug 3.0). If the historian goes
  away, the broker sets its STATE offline and the edge keeps everything in the journal.
- Delivered rows stay in the journal for two hours, so a test can reconcile it against the historian.

**Historian: acknowledge only what is committed.**

- A persistent MQTT session: while the historian is away, the broker queues its QoS 1 messages.
- A message is acknowledged after its rows are committed, not when it arrives. A crash between the
  two means the broker sends it again.
- Rows are keyed on (tag, source time). A value delivered twice is stored once and the second copy
  is counted as a duplicate, by how it came: live, backfill or birth.
- It is the Sparkplug primary host: `spBv1.0/STATE/historian` online while connected, offline as its
  MQTT will.
- Sparkplug alias state (names, types, the last quality of each tag) is stored with the rows of the
  message it came from, and loaded at startup.
- It counts live values that arrive older than one already received for the tag (out of order).

**Ground truth.** Each simulated reactor has a watchdog counter that goes up by one every second,
like the heartbeat a DCS integration usually has. A missing number is a value lost end to end,
including anything the edge never saw. The edge's journal is reconciled row by row against the
historian after each run.

## Setup

Same machine and stack as part 1 (Apple M6 Mac mini, Docker in a Linux VM with 8 CPUs and 10 GB,
HiveMQ CE 2025.5, TimescaleDB 2.24). An idle Kubernetes cluster in the same VM holds about 7 GB of
it, so the broker's heap is capped at 768 MB and the database is tuned for 1 GB. The first attempt
at the 10-minute cuts ran at 500 units without those caps and pushed the VM into swap; the fault runs
are at **200 units (3,150 tags, 15 per unit plus 50 meters)**, the steady-state runs at 500.

Two Docker networks: `plant` (DCS, meters, edge) and `uns` (edge, broker, historian, database). A link
cut is `docker network disconnect` of the edge from `uns`: no FIN, no RST, the packets just stop.

`tools/faults.sh` runs one scenario from scratch: fresh broker, database and journal, 60 s to settle,
the fault, then it waits until the edge reports its backlog delivered, plus 30 s. The part 1 edge
(`git tag part1`, built as `pharma-uns-lab-edge:part1`) runs the same faults against the new
historian, for comparison. `tools/part2-matrix.sh` is the list of runs.

## Results

Raw numbers: [results/part2.csv](results/part2.csv); the short runs used to calibrate the backlog rate
and to find the faults below: [results/part2-calibration.csv](results/part2-calibration.csv) (its first
row's "before the fault" delays still included the startup, a bug in the script fixed after it).

**Watchdog lost** counts counter values that never reached the historian, of those the DCS produced
during the run. **Journal missing** counts rows the edge had journaled (and, for those, been told
were delivered) that are not in the historian. Delays are receive time minus source time for DCS
values, p50 / p99 / max; "during recovery" is data the DCS produced in the 120 s after the fault
ended.

### 10-minute link cut, 200 units

| Edge | Format | Backlog rate | Watchdog lost | Journal missing | Backlog delivered in | Delay during recovery |
|---|---|---:|---:|---:|---:|---|
| part 1 (no journal) | JSON | – | **112,944 of 143,420** | – | – | 155 / 928 / 8,569 ms |
| part 1 (no journal) | Sparkplug B | – | **5,000 of 141,714** | – | – | 133 / 5,154 / 6,357 ms |
| this | JSON | 10,000/s | **39,348 of 152,500** | **279,836 of 1,093,446** | 86 s | 1,652 / 4,706 / 5,695 ms |
| this | JSON | 5,000/s | 0 of 169,820 | 0 of 1,214,996 | 172 s | 149 / 272 / 344 ms |
| this | JSON | 2,500/s | 0 of 203,374 | 0 of 1,456,804 | 343 s | 171 / 288 / 300 ms |
| this | Sparkplug B | 10,000/s | 0 of 152,560 | 0 of 1,093,684 | 88 s | 117 / 234 / 302 ms |

The backlog was about 860,000 values. One more JSON run at 5,000/s stalled: the edge had not
reported its backlog delivered after 15 minutes and the script stopped without a result. The run
was repeated and is the one in the table; the first one's cause is not known, because the edge's log
went with its containers. `tools/faults.sh` now saves the edge's log when that happens.

### The other faults, 200 units

| Fault | Edge | Format | Watchdog lost | Journal missing | Backlog delivered in | Delay during recovery |
|---|---|---|---:|---:|---:|---|
| broker restart | part 1 | JSON | 0 of 23,320 | – | – | 144 / 1,600 / 2,158 ms |
| broker restart | part 1 | Sparkplug B | 0 of 21,574 | – | – | 164 / 1,367 / 1,945 ms |
| broker restart | this | JSON | 0 of 16,200 | 0 | 0.9 s | 164 / 408 / 437 ms |
| broker restart | this | Sparkplug B | 0 of 16,200 | 0 | 3.1 s | 146 / 271 / 340 ms |
| historian down 5 min | part 1 | Sparkplug B | **50,840 of 80,714** | – | – | 132 / 1,217 / 1,898 ms |
| historian down 5 min | this | JSON | **57,264 of 255,140** | **408,640** | – | 160 / 1,064 / 2,149 ms |
| historian down 5 min | this | Sparkplug B | 0 of 83,440 | 0 | 45 s | 141 / 264 / 361 ms |
| edge killed for 30 s during a 5-min cut | this | JSON | **11,508 of 82,446** | **38,595** | 39 s | 274 / 8,350 / 8,847 ms |
| edge killed for 30 s during a 5-min cut | this | Sparkplug B | 5,891 of 83,540 | 0 | 41 s | 156 / 284 / 394 ms |
| edge clock 5 s ahead | this | JSON | 0 of 38,240 | 0 | – | meters stamped −4,993 ms |
| edge clock 5 s ahead | this | Sparkplug B | 0 of 38,255 | 0 | – | meters −4,995 ms, edge clock measured at −4,992 ms |

No run, in either format, had a live value arrive older than one already stored for its tag (out of
order): every stored value came flagged as such. Sparkplug sequence checks found no gaps.

### In order or live first, 2-minute cut, 200 units

| Format | Backlog | Backlog delivered in | Data produced after the link came back: p50 / p99 / max |
|---|---|---:|---|
| JSON | live first | 17.1 s | 152 / 259 / 292 ms |
| JSON | in order | 20.5 s | 255 / **17,641 / 18,115** ms |
| Sparkplug B | live first | 19.4 s | 130 / 382 / 426 ms |
| Sparkplug B | in order | 22.9 s | 245 / **17,751 / 18,357** ms |

### What the journal costs, 500 units, no faults

| Format | Edge | Delay p50 / p99 / max | Edge CPU |
|---|---|---|---:|
| JSON | part 1 | 150 / 261 / 272 ms | 3.6 % |
| JSON | journal, `synchronous=NORMAL` | 179 / 292 / 318 ms | 4.5 % |
| JSON | journal, `synchronous=FULL` | 172 / 278 / 294 ms | 4.4 % |
| Sparkplug B | part 1 | 130 / 246 / 272 ms | 2.1 % |
| Sparkplug B | journal, `NORMAL` | 162 / 278 / 295 ms | 3.0 % |
| Sparkplug B | journal, `FULL` | 151 / 267 / 307 ms | 2.8 % |

Each run: 60 s to settle, then the 30 s after that; these ran before the memory caps above. The
edge logs its journal append time: about 0.1 ms at the median and 1 to 1.6 ms at p99, at 50 units.

## What the numbers say

- **With Sparkplug B, nothing was lost in any fault the edge or the broker could see.** A 10-minute
  cut, a broker restart, a 5-minute historian outage: every watchdog value and every journaled row
  reached the historian, and live data kept its normal delay while the backlog went out beside it.
  A stored message carries many values of one device (197,071 values in 10,500 messages in a
  500-unit calibration run), so the backlog is a small number of messages.
- **A PUBACK only means the broker has the message.** The broker keeps a queue per subscriber
  (20,000 messages here) and drops what doesn't fit, without telling the publisher. In JSON every
  value is a message, so a backlog sent faster than the historian takes it fills that queue: 280,000
  values gone in the 10-minute cut at 10,000 a second, after the edge had been told every one was
  delivered. At 5,000 a second nothing was lost. The safe rate depends on the historian and the
  broker, so it has to be measured, and the journal reconciliation is how you notice when it's
  wrong.
- **Only Sparkplug knows when the historian is gone.** With the historian's STATE offline, the
  Sparkplug edge kept everything in its journal and sent it 45 s after the historian came back. The
  JSON edge kept publishing to a broker that queued 20,000 messages for the historian and dropped
  the rest: 57,264 watchdog values lost. Plain MQTT has no way to say "the consumer that matters is
  away".
- **What the edge never saw can't be forwarded.** Killing the edge for 30 s lost exactly what the
  DCS produced in that time (200 units × 29.5 s ≈ 5,891), and nothing the edge had journaled. Getting
  that gap back needs the DCS's own history (OPC UA HistoryRead against its historian), not a
  bigger buffer at the edge.
- **In-order delays live data by the length of the backlog.** Holding live values until the backlog
  is out keeps each tag in order on the wire, and makes values produced right after the reconnect 17
  to 18 seconds late. Live first keeps them on time; the stored values carry the historical flag, so
  nothing downstream mistakes them for current values. The few seconds between the link coming
  back and the edge reconnecting still go to the end of the backlog (the 172 s max in the 5,000/s
  run).
- **Duplicates happen, and the key takes care of them.** Messages sent into a cut link before the
  edge noticed (up to 10 s) reached the broker or didn't; the edge can't tell, so it sends them
  again. Birth messages repeat current values. Up to 7,100 duplicates a run, all dropped by the
  (tag, source time) key.
- **The clock offset only moved what the edge stamps.** DCS values keep the DCS's timestamp, so a
  5 s edge clock error left them alone and shifted the meter values, which the edge stamps, by
  exactly 5 s. The historian saw it from the Sparkplug payload timestamps (−4,992 ms) without any
  reference clock of its own; in JSON there is no edge timestamp to compare, only the meters' odd
  negative delay.
- **The journal costs little.** 17 to 32 ms more at p99 and under one more percent of a core at 500
  units, and `synchronous=FULL` (an fsync per commit) measured no worse than `NORMAL` on this disk.
- **The part 1 edge didn't lose everything, and what it kept was worse in other ways.** Its MQTT
  client and an in-memory channel held what the DCS produced during the cut and sent it all on
  reconnect, oldest first and unflagged, as if it were live. Data produced after the reconnect
  waited behind it (up to 8.6 s), and the median meter value over the whole run arrived 228 s late. In JSON the broker's queue dropped 79 % of it; in Sparkplug, with far
  fewer messages, 3.5 %. None of it would have survived an edge restart.

## Four things that broke on the way

1. **"Acknowledge after commit" capped the historian at 250 messages a second.** It took exactly
   2,500 messages every 10 seconds: HiveMQ CE sends a subscriber 50 unacknowledged messages at most,
   and the historian committed every 200 ms. JSON at 50 units fell further behind every second. It
   now writes as soon as anything is waiting, one transaction per batch, and the batch grows with the
   load: 1 ms per commit at the median, 5 ms at p99, at 500 units.
2. **The backlog went into the broker's queue and out of the other end.** The first JSON test (500
   units, 60 s cut) had every one of 195,699 backlog messages acknowledged in 2.1 s and lost 158,311 of
   them. Hence the backlog rate.
3. **A restarted historian couldn't read what the broker had kept for it.** The broker held the
   historian's messages while it was down, but after a restart the historian no longer knew the
   Sparkplug aliases: 92 values in a 60 s outage were undecodable until the next birth. Alias state now
   goes into the database in the same transaction as the rows, and the historian loads it at startup.
   The same applies to quality, which live Sparkplug data only sends when it changes.
4. **The PV-gap count wasn't ground truth.** The first loss check counted gaps in the 1 Hz process
   values, and found 1.7 % of intervals missing in a healthy run: a pH rounded to three decimals
   sometimes doesn't change, and OPC UA doesn't send a value that didn't change. Hence the watchdog
   counter.

## Limits

- One machine, shared with other containers; 200 units for the faults, because the VM ran out of
  memory at 500. The numbers compare configurations; they are not product figures.
- The broker is a single HiveMQ CE node with its defaults apart from the queue size. A cluster, a
  bridge, or a broker with flow control towards slow subscribers would change the JSON results.
- Each configuration ran once (twice for one, above).
- No security yet: plain MQTT and OPC UA without encryption. That and the network zones are later
  parts.
