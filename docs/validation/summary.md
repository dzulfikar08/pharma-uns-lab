# Validation summary: DCS-to-historian interface

This summarises the execution of the [validation plan](plan.md) against the
[spec](spec.md). It is a lab exercise and nothing in it has been approved (see the plan). Write-up:
[What the validation run found](https://dzulfikar.com/articles/pharma-uns-lab-validation/).

## Runs

| Run | Commit | What | Result |
|---|---|---|---|
| [20261224T023443Z](runs/20261224T023443Z/report.md) | `81f7a8a` | Record run: all phases, configuration as specified | **PASS**, 15 of 15 |
| [20261224T030832Z-negative](runs/20261224T030832Z-negative/report.md) | `ff0183e` | Negative control: the Part 1 edge (no journal), baseline and link cut only | **FAIL** as intended, 5 of 11 tests failed |

The negative control's commit is the record run's commit plus the record itself: the code under
test is the same. Dry runs with shortened phases (`--quick`) are not kept. They found the
deviations below. An earlier record run (20261224T013631Z, commit `666e4f4`) also passed 15 of 15,
but was superseded: the negative control after it exposed D-05 in the runner, and a change to the
test tool means repeating the run. It is in the git history.

## Negative control

The same run with the Part 1 edge must fail the tests that the journal and the Part 3 fixes are
for. It failed:

| Test | Actual |
|---|---|
| IQ-01 | The Part 1 edge image carries no revision label |
| OQ-02 | 33 of 10,335 baseline value changes missing, all 33 of them Bad values (D-01) |
| OQ-04 | 450 watchdog values lost in the cut; no journal; all 185,376 held DCS values stored as live, so they can't be told from live data; live p99 1,876 ms after restore |
| OQ-07 | 50 gaps outside edge restarts, one per unit |
| OQ-11 | 379 reference value changes missing (290 Good, 86 Bad, 3 Uncertain); 20 stored with the wrong quality |

The 20 wrong qualities are pH values of one unit, stored as Uncertain for about 20 s after the cut
while the DCS had them as Good. Sparkplug sends quality only when it changes, so the likely cause
is that the message with the change back to Good was among those lost at the cut. The Part 2 edge
journals that message and resends it, and puts quality on every birth metric; the record run's
OQ-11 found no wrong quality.


## Record run results

| Test | Result | Actual |
|---|---|---|
| IQ-01 | pass | Clean tree; edge and historian images labelled with commit 81f7a8a |
| IQ-02 | pass | uns.yaml, broker config.xml and init.sql match git; edge settings match the validated configuration |
| IQ-03 | pass | HiveMQ CE 2025.5, TimescaleDB 2.24.0, PostgreSQL 17.7 |
| IQ-04 | pass | Unique index on (tag, source_time, value, value_text, quality); historian connected as historian_writer |
| OQ-01 | pass | 900 of 900 tags, none extra |
| OQ-02 | pass | 10,345 reference value changes (138 Uncertain, 32 Bad): 0 missing, 0 different |
| OQ-03 | pass | Live DCS values p50 136 ms, p99 243 ms |
| OQ-04 | pass | 10-min cut: 0 watchdog values lost, 0 journal rows missing; of 185,862 held DCS values, 185,512 came as backfill, 350 in births, none as live; backlog delivered in 30.3 s; live p99 247 ms after restore |
| OQ-05 | pass | Broker restart: 0 lost, 0 journal rows missing |
| OQ-06 | pass | 5-min historian outage: 0 lost, 0 journal rows missing, 0 unknown aliases |
| OQ-07 | pass | No repeated or backward watchdog steps; no gaps outside edge restarts; 0 live values out of order; 6,059 redelivered copies dropped (4,935 backfill, 1,124 birth) |
| OQ-08 | pass | UPDATE, DELETE, TRUNCATE as historian_writer: permission denied; an exact copy is dropped or refused; stored row unchanged |
| OQ-09 | pass | Edge killed for 30 s during a cut: 0 journal rows missing; the 914 missing reference values all fall inside the dead window; 1,470 watchdog values lost (50 units × about 30 s) |
| OQ-10 | pass | Edge clock +5 s: 5,720 reference value changes, 0 missing, 0 different; edge lag seen by the historian −4,997 ms |
| OQ-11 | pass | Whole run: 61,335 reference value changes, 0 missing outside the two edge restarts, 0 different, 0 values the simulator never wrote |

## Deviations found in the dry runs

A site would raise each of these, assess it, and fix it under change control before the record run.
Here the fixes are in commit `666e4f4`.

**D-01: Bad values were dropped at the edge (system defect, R-04).** The historian held no value
with quality Bad, though the reference log had them. OPC UA servers send a Bad value with a null
value, and the edge discarded any sample whose value it could not convert, quality included.
Impact: while a sensor was failed, the historian showed its last good value as current. This
contradicts the Part 1 write-up, which said Bad values arrived; its count of values below Good
was all Uncertain, and it has been corrected. Fix: a `Null` value kept through the journal, JSON
(`"v": null`) and Sparkplug (`is_null`), stored as null with quality 0. The historian ignores nulls
in Sparkplug births, which are placeholders for tags with no value yet.

**D-02: The second of two values with the same source time was dropped (system defect, R-06).**
At the end of a batch the simulator writes the phase state COMPLETE and then RUNNING in one scan,
with one timestamp. The historian's key, (tag, source_time), treated RUNNING as a redelivery of
COMPLETE. OPC UA reports changes only, and every later phase of the batch wrote RUNNING again, so
the historian showed the unit as complete for the whole next batch. Fix: the key is
(tag, source_time, value, value_text, quality), with NULLS NOT DISTINCT. An identical copy still
counts once, a different value at the same time is kept, and a `seq` column records arrival order.

**D-03: Acceptance criterion of OQ-04 was wrong (test defect).** It required every value held
during the cut to be stored as backfill. After a reconnect, the Sparkplug births carry each
tag's last value and arrive before the backlog, so some held values are stored as birth. They
are still not live, which is what URS-05 asks. The criterion was changed to "none stored as live"
before the record run.

**D-04: Runner defects (test tool).** The runner parsed the edge's backlog time from colour-coded
log lines and read 0 ms. It also wrote the reference log with quoted empty fields, which
PostgreSQL loaded as empty strings rather than nulls. Both were fixed before the record run.

**D-05: Gaps were assigned to the wrong phase (test tool, found by the negative control).** The
runner put each watchdog gap in the phase its last stored value fell in. For a link cut that is
the last value before the cut, just before the phase starts, so the Part 1 edge's cut loss was
counted under the baseline, and OQ-04 reported 0 lost. OQ-07 still failed, because it checks every
gap. Gaps are now placed by their midpoint. In the superseded record run every gap was in the
edge-kill phase, so its verdicts would not have changed. It was repeated anyway.

## Residual risks

| Risk | What remains | Why it is acceptable here, or what would close it |
|---|---|---|
| R-10 | Values the DCS produces while the edge is down are lost: 1,470 watchdog values for a 30 s kill. | Shown and bounded by OQ-09. Closing it needs the DCS's own history (OPC UA HistoryRead) to backfill the gap. |
| R-12 | Meter values carry the edge's clock: −4,993 ms with the clock 5 s ahead. | Time synchronisation of the edge, by procedure. The historian's edge-lag figure makes drift visible. |
| R-09 | The historian's role cannot change or delete rows, but can insert them, and so can any client that can publish to the broker. | Part 4: authentication on MQTT, and zones. |
| R-02 | A PUBACK means the broker has a message, not the historian (Part 2). | Commit-then-ack, STATE and the backlog rate limit hold it in this configuration. JSON without STATE is not in the validated configuration. |
| R-06 | Two different values with the same source time are ordered by arrival (`seq`). | Correct for values from one message. Values that come by different routes (live and backfill) could arrive out of production order. |

## Observations

- **SIGTERM is ignored.** The edge runs as PID 1 and does not handle SIGTERM, so `docker stop`
  waits its timeout and then kills it. The journal makes that safe (OQ-09), but an orderly
  shutdown would flush and close it.
- **The edge restart for the clock test lost nothing.** Because the old edge ignored SIGTERM, it
  kept running until Docker killed it, and the new one started straight after. OPC UA's first
  notification is each parameter's current value, and the simulator updates once a second, so a
  gap shorter than a second leaves no hole. The test still treats that window as a dead window,
  and a longer gap would leave a hole.

## Conclusion

The record run met every acceptance criterion in the configuration under test, and the negative
control shows the tests detect a missing journal, dropped Bad values and held data stored as live. Two silent data-integrity defects that
Parts 1 and 2 did not catch were found and fixed on the way, both by comparing the historian
against an independent reference rather than counting what arrived. Not covered: the procedures,
performance qualification, approvals, and security. See the plan's scope.
