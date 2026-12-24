# Qualification run 20261224T013631Z

System: pharma-uns-lab DCS-to-historian interface. Commit `666e4f4da09a334fa408574d5b2d7cafdab91ee7`. Edge image `pharma-uns-lab-edge`.

Started 2026-12-24T01:36:31.859Z, ended 2026-12-24T02:10:07.568Z. Result: **PASS**, 15 of 15 tests passed.

Executed by tools/oq.py (automated). Not reviewed or approved: a site would have the test reviewed and signed.

| Test | Title | Result | Actual |
|---|---|---|---|
| IQ-01 | Images are built from the commit under test | PASS | working tree clean; edge label 666e4f4da09a334fa408574d5b2d7cafdab91ee7, historian label 666e4f4da09a334fa408574d5b2d7cafdab91ee7; commit 666e4f4da09a |
| IQ-02 | Configuration matches the repository and the validated settings | PASS | all match |
| IQ-03 | Infrastructure versions are the specified ones | PASS | broker hivemq/hivemq-ce:2025.5, TimescaleDB 2.24.0, PostgreSQL 17.7 |
| IQ-04 | Schema and database role are as specified | PASS | unique (tag, source_time, value, value_text, quality) index present; historian sessions as historian_writer |
| OQ-08 | The interface's database role cannot change stored records | PASS | update/delete/truncate: ERROR:  permission denied for table samples; ERROR:  permission denied for table samples; ERROR:  permission denied for table samples; insert copy with on conflict: INSERT 0 0; plain insert copy: ERROR:  duplicate key value violates unique constraint "_hyper_1_1_chunk_samples_tag_source_time_value_value_text_quali"; stored row unchanged: True |
| OQ-01 | Every configured tag is recorded under its namespace path | PASS | 900 tags stored, 900 expected; 0 missing, 0 extra |
| OQ-02 | Values, source timestamps and qualities are recorded unchanged | PASS | 10363 reference value changes (139 Uncertain, 30 Bad): 0 missing, 0 different; 0 stored values the simulator never wrote (judged in OQ-11) |
| OQ-03 | Live values arrive on time in normal operation | PASS | 103680 live DCS values, p50 143 ms, p99 249 ms, max 264 ms |
| OQ-04 | Nothing is lost through a 10-minute link cut, and held data is flagged | PASS | watchdog values missing 0; journal rows missing 0; 0 of 185722 DCS values held during the cut stored as live (backfill 185372, birth 350); backlog delivered in 30260 ms; live after restore p50 143 / p99 258 / max 724 ms |
| OQ-05 | Nothing is lost through a broker restart | PASS | watchdog values missing 0; journal rows missing 0; backlog delivered in 2349 ms |
| OQ-06 | Nothing is lost through a 5-minute historian outage | PASS | watchdog values missing 0; journal rows missing 0; unknown aliases 0; backlog delivered in 16063 ms |
| OQ-07 | Each value is stored once and in sequence | PASS | 0 repeated or backward steps; 0 gaps outside edge restarts; out-of-order live values 0; copies dropped by the historian: live 0, backfill 5064, birth 962 |
| OQ-09 | An edge restart loses nothing it had journaled | PASS | journal rows missing 0; 905 reference values missing, source times 2026-12-24T02:02:54.399+00:00 to 2026-12-24T02:03:22.802+00:00 (allowed 2026-12-24T02:02:52.164Z to 2026-12-24T02:03:54.342Z); watchdog values missing 1470 (edge down 30 s, 50 units) |
| OQ-10 | A wrong edge clock does not change record timestamps | PASS | 5726 reference value changes: 0 missing, 0 different; historian edge lag p50 -4997 ms; meter values (edge-stamped, R-12) receive minus source time p50 -4994 ms |
| OQ-11 | Whole run, every reference value is accounted for | PASS | 61395 reference value changes: 0 missing outside edge restarts (905 in all, dead windows: edge kill (OQ-09) 2026-12-24T02:02:52.164Z to 2026-12-24T02:03:54.342Z; edge restart for the clock test 2026-12-24T02:06:13.089Z to 2026-12-24T02:06:55.192Z), 0 different; 0 stored values the simulator never wrote |

## Tests

### IQ-01: Images are built from the commit under test

Functions: FS-10. Phase: install.

Acceptance: The working tree is clean, and the edge and historian images carry the label org.opencontainers.image.revision equal to the commit under test.

Actual: working tree clean; edge label 666e4f4da09a334fa408574d5b2d7cafdab91ee7, historian label 666e4f4da09a334fa408574d5b2d7cafdab91ee7; commit 666e4f4da09a

Result: **PASS**

Evidence: [evidence/iq-01-images.json](evidence/iq-01-images.json)

### IQ-02: Configuration matches the repository and the validated settings

Functions: FS-10. Phase: install.

Acceptance: SHA-256 of uns.yaml, broker config.xml and init.sql inside the containers equals the files at the commit under test; the edge environment equals validated_config.

Actual: all match

Result: **PASS**

Evidence: [evidence/iq-02-configuration.csv](evidence/iq-02-configuration.csv)

### IQ-03: Infrastructure versions are the specified ones

Functions: FS-10. Phase: install.

Acceptance: Broker image hivemq/hivemq-ce:2025.5, TimescaleDB extension 2.24.0, PostgreSQL 17.

Actual: broker hivemq/hivemq-ce:2025.5, TimescaleDB 2.24.0, PostgreSQL 17.7

Result: **PASS**

Evidence: [evidence/iq-03-versions.txt](evidence/iq-03-versions.txt)

### IQ-04: Schema and database role are as specified

Functions: FS-07, FS-08. Phase: install.

Acceptance: Unique index on samples (tag, source_time, value, value_text, quality) exists; the historian's session is connected as historian_writer.

Actual: unique (tag, source_time, value, value_text, quality) index present; historian sessions as historian_writer

Result: **PASS**

Evidence: [evidence/iq-04-schema.txt](evidence/iq-04-schema.txt)

### OQ-08: The interface's database role cannot change stored records

Functions: FS-08. Phase: baseline.

Acceptance: As historian_writer, UPDATE, DELETE and TRUNCATE on samples are refused (permission denied); inserting an exact copy of a stored row is dropped (with ON CONFLICT DO NOTHING) or refused (without); the stored row is unchanged.

Actual: update/delete/truncate: ERROR:  permission denied for table samples; ERROR:  permission denied for table samples; ERROR:  permission denied for table samples; insert copy with on conflict: INSERT 0 0; plain insert copy: ERROR:  duplicate key value violates unique constraint "_hyper_1_1_chunk_samples_tag_source_time_value_value_text_quali"; stored row unchanged: True

Result: **PASS**

Evidence: [evidence/oq-08-writer-role.txt](evidence/oq-08-writer-role.txt)

### OQ-01: Every configured tag is recorded under its namespace path

Functions: FS-01. Phase: baseline.

Acceptance: The set of tags in the historian equals the set expanded from uns.yaml for the configured units and meters (no missing, no extra).

Actual: 900 tags stored, 900 expected; 0 missing, 0 extra

Result: **PASS**

Evidence: [evidence/oq-01-tags.csv](evidence/oq-01-tags.csv)

### OQ-02: Values, source timestamps and qualities are recorded unchanged

Functions: FS-02. Phase: baseline.

Acceptance: For the reference units, every value change the simulator wrote during the baseline is in the historian with the same value, source time (ms) and quality; 0 missing, 0 different; Bad and Uncertain values each occur at least once.

Actual: 10363 reference value changes (139 Uncertain, 30 Bad): 0 missing, 0 different; 0 stored values the simulator never wrote (judged in OQ-11)

Result: **PASS**

Evidence: [evidence/oq-02-different.csv](evidence/oq-02-different.csv), [evidence/oq-02-missing.csv](evidence/oq-02-missing.csv)

### OQ-03: Live values arrive on time in normal operation

Functions: FS-04. Phase: baseline.

Acceptance: Source to historian receive time for live DCS values in the baseline, p99 <= 2000 ms.

Actual: 103680 live DCS values, p50 143 ms, p99 249 ms, max 264 ms

Result: **PASS**

### OQ-04: Nothing is lost through a 10-minute link cut, and held data is flagged

Functions: FS-03, FS-04, FS-07. Phase: cut.

Acceptance: 0 watchdog values missing; 0 journal rows missing from the historian; no DCS value with source time from cut + 15 s to restore - 2 s is stored as live (it comes as backfill, or as the last value in a Sparkplug birth); the edge reports its backlog delivered within 600 s of restore; live values in the 120 s after restore p99 <= 2000 ms.

Actual: watchdog values missing 0; journal rows missing 0; 0 of 185722 DCS values held during the cut stored as live (backfill 185372, birth 350); backlog delivered in 30260 ms; live after restore p50 143 / p99 258 / max 724 ms

Result: **PASS**

Evidence: [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-05: Nothing is lost through a broker restart

Functions: FS-03, FS-06. Phase: broker.

Acceptance: 0 watchdog values missing; 0 journal rows missing from the historian.

Actual: watchdog values missing 0; journal rows missing 0; backlog delivered in 2349 ms

Result: **PASS**

Evidence: [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-06: Nothing is lost through a 5-minute historian outage

Functions: FS-05, FS-06, FS-09. Phase: historian.

Acceptance: 0 watchdog values missing; 0 journal rows missing; 0 messages with unknown Sparkplug aliases.

Actual: watchdog values missing 0; journal rows missing 0; unknown aliases 0; backlog delivered in 16063 ms

Result: **PASS**

Evidence: [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-07: Each value is stored once and in sequence

Functions: FS-07. Phase: end.

Acceptance: For every watchdog tag over the whole run, consecutive stored rows (by source time) differ by exactly +1 except across gaps reported by the outage tests; 0 live values out of order.

Actual: 0 repeated or backward steps; 0 gaps outside edge restarts; out-of-order live values 0; copies dropped by the historian: live 0, backfill 5064, birth 962

Result: **PASS**

Evidence: [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-09: An edge restart loses nothing it had journaled

Functions: FS-03. Phase: edgekill.

Acceptance: 0 journal rows missing; every missing reference value has a source time between kill - 2 s and restart + 30 s (residual risk R-10).

Actual: journal rows missing 0; 905 reference values missing, source times 2026-12-24T02:02:54.399+00:00 to 2026-12-24T02:03:22.802+00:00 (allowed 2026-12-24T02:02:52.164Z to 2026-12-24T02:03:54.342Z); watchdog values missing 1470 (edge down 30 s, 50 units)

Result: **PASS**

Evidence: [evidence/oq-09-missing.csv](evidence/oq-09-missing.csv), [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-10: A wrong edge clock does not change record timestamps

Functions: FS-02. Phase: clock.

Acceptance: With the edge clock 5 s ahead, reference values in the phase are stored with the simulator's source time (0 missing, 0 different), and the historian's edge lag (Sparkplug payload time) is between -6000 and -4000 ms, which shows the offset was applied and is visible. Meter values are reported, not judged (R-12).

Actual: 5726 reference value changes: 0 missing, 0 different; historian edge lag p50 -4997 ms; meter values (edge-stamped, R-12) receive minus source time p50 -4994 ms

Result: **PASS**

Evidence: [evidence/oq-10-different.csv](evidence/oq-10-different.csv), [evidence/oq-10-missing.csv](evidence/oq-10-missing.csv)

### OQ-11: Whole run, every reference value is accounted for

Functions: FS-02, FS-03, FS-04, FS-07. Phase: end.

Acceptance: Over the whole run, outside the OQ-09 dead window, every reference value change is stored unchanged (0 missing, 0 different) and the historian holds no reference-unit value the simulator never wrote.

Actual: 61395 reference value changes: 0 missing outside edge restarts (905 in all, dead windows: edge kill (OQ-09) 2026-12-24T02:02:52.164Z to 2026-12-24T02:03:54.342Z; edge restart for the clock test 2026-12-24T02:06:13.089Z to 2026-12-24T02:06:55.192Z), 0 different; 0 stored values the simulator never wrote

Result: **PASS**

Evidence: [evidence/oq-11-different.csv](evidence/oq-11-different.csv), [evidence/oq-11-missing.csv](evidence/oq-11-missing.csv)

## Deviations

None.

## Timeline

| UTC | Event |
|---|---|
| 2026-12-24T01:36:41.264Z | stack started |
| 2026-12-24T01:36:46.502Z | all 900 tags seen |
| 2026-12-24T01:37:17.070Z | phase baseline: start |
| 2026-12-24T01:42:47.083Z | phase baseline: end |
| 2026-12-24T01:42:47.084Z | phase cut: start |
| 2026-12-24T01:42:47.131Z | uplink cut |
| 2026-12-24T01:52:47.212Z | uplink restored |
| 2026-12-24T01:53:22.835Z | edge backlog delivered: 30260 ms |
| 2026-12-24T01:53:52.847Z | phase cut: end |
| 2026-12-24T01:53:52.849Z | phase broker: start |
| 2026-12-24T01:53:52.849Z | restarting the broker |
| 2026-12-24T01:53:57.773Z | broker restarted |
| 2026-12-24T01:54:02.899Z | edge backlog delivered: 2349 ms |
| 2026-12-24T01:54:32.908Z | phase broker: end |
| 2026-12-24T01:54:32.910Z | phase historian: start |
| 2026-12-24T01:54:32.978Z | killing the historian |
| 2026-12-24T01:59:33.345Z | historian started |
| 2026-12-24T01:59:53.776Z | edge backlog delivered: 16063 ms |
| 2026-12-24T02:00:23.787Z | phase historian: end |
| 2026-12-24T02:00:23.789Z | phase edgekill: start |
| 2026-12-24T02:00:23.915Z | uplink cut |
| 2026-12-24T02:02:54.164Z | edge killed |
| 2026-12-24T02:03:24.342Z | edge started (still cut off) |
| 2026-12-24T02:05:24.464Z | uplink restored |
| 2026-12-24T02:05:44.859Z | edge backlog delivered: 14989 ms |
| 2026-12-24T02:06:14.865Z | phase edgekill: end |
| 2026-12-24T02:06:14.871Z | phase clock: start |
| 2026-12-24T02:06:15.089Z | recreating the edge with its clock +5s |
| 2026-12-24T02:06:25.192Z | edge running with offset clock |
| 2026-12-24T02:09:55.202Z | phase clock: end |
| 2026-12-24T02:09:55.207Z | run end; stopping the edge |
