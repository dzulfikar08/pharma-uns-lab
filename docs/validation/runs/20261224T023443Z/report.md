# Qualification run 20261224T023443Z

System: pharma-uns-lab DCS-to-historian interface. Commit `81f7a8a3cddcdf19c172fb63808b5b7de1fb703d`. Edge image `pharma-uns-lab-edge`.

Started 2026-12-24T02:34:43.462Z, ended 2026-12-24T03:08:17.904Z. Result: **PASS**, 15 of 15 tests passed.

Executed by tools/oq.py (automated). Not reviewed or approved: a site would have the test reviewed and signed.

| Test | Title | Result | Actual |
|---|---|---|---|
| IQ-01 | Images are built from the commit under test | PASS | working tree clean; edge label 81f7a8a3cddcdf19c172fb63808b5b7de1fb703d, historian label 81f7a8a3cddcdf19c172fb63808b5b7de1fb703d; commit 81f7a8a3cddc |
| IQ-02 | Configuration matches the repository and the validated settings | PASS | all match |
| IQ-03 | Infrastructure versions are the specified ones | PASS | broker hivemq/hivemq-ce:2025.5, TimescaleDB 2.24.0, PostgreSQL 17.7 |
| IQ-04 | Schema and database role are as specified | PASS | unique (tag, source_time, value, value_text, quality) index present; historian sessions as historian_writer |
| OQ-08 | The interface's database role cannot change stored records | PASS | update/delete/truncate: ERROR:  permission denied for table samples; ERROR:  permission denied for table samples; ERROR:  permission denied for table samples; insert copy with on conflict: INSERT 0 0; plain insert copy: ERROR:  duplicate key value violates unique constraint "_hyper_1_1_chunk_samples_tag_source_time_value_value_text_quali"; stored row unchanged: True |
| OQ-01 | Every configured tag is recorded under its namespace path | PASS | 900 tags stored, 900 expected; 0 missing, 0 extra |
| OQ-02 | Values, source timestamps and qualities are recorded unchanged | PASS | 10345 reference value changes (138 Uncertain, 32 Bad): 0 missing, 0 different; 0 stored values the simulator never wrote (judged in OQ-11) |
| OQ-03 | Live values arrive on time in normal operation | PASS | 103601 live DCS values, p50 136 ms, p99 243 ms, max 257 ms |
| OQ-04 | Nothing is lost through a 10-minute link cut, and held data is flagged | PASS | watchdog values missing 0; journal rows missing 0; 0 of 185862 DCS values held during the cut stored as live (backfill 185512, birth 350); backlog delivered in 30274 ms; live after restore p50 137 / p99 247 / max 294 ms |
| OQ-05 | Nothing is lost through a broker restart | PASS | watchdog values missing 0; journal rows missing 0; backlog delivered in 2471 ms |
| OQ-06 | Nothing is lost through a 5-minute historian outage | PASS | watchdog values missing 0; journal rows missing 0; unknown aliases 0; backlog delivered in 16004 ms |
| OQ-07 | Each value is stored once and in sequence | PASS | 0 repeated or backward steps; 0 gaps outside edge restarts; out-of-order live values 0; copies dropped by the historian: live 0, backfill 4935, birth 1124 |
| OQ-09 | An edge restart loses nothing it had journaled | PASS | journal rows missing 0; 914 reference values missing, source times 2026-12-24T03:01:05.173+00:00 to 2026-12-24T03:01:34.174+00:00 (allowed 2026-12-24T03:01:03.459Z to 2026-12-24T03:02:05.665Z); watchdog values missing 1470 (edge down 30 s, 50 units) |
| OQ-10 | A wrong edge clock does not change record timestamps | PASS | 5720 reference value changes: 0 missing, 0 different; historian edge lag p50 -4997 ms; meter values (edge-stamped, R-12) receive minus source time p50 -4993 ms |
| OQ-11 | Whole run, every reference value is accounted for | PASS | 61335 reference value changes: 0 missing outside edge restarts (914 in all, dead windows: edge kill (OQ-09) 2026-12-24T03:01:03.459Z to 2026-12-24T03:02:05.665Z; edge restart for the clock test 2026-12-24T03:04:24.306Z to 2026-12-24T03:05:06.402Z), 0 different; 0 stored values the simulator never wrote |

## Tests

### IQ-01: Images are built from the commit under test

Functions: FS-10. Phase: install.

Acceptance: The working tree is clean, and the edge and historian images carry the label org.opencontainers.image.revision equal to the commit under test.

Actual: working tree clean; edge label 81f7a8a3cddcdf19c172fb63808b5b7de1fb703d, historian label 81f7a8a3cddcdf19c172fb63808b5b7de1fb703d; commit 81f7a8a3cddc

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

Actual: 10345 reference value changes (138 Uncertain, 32 Bad): 0 missing, 0 different; 0 stored values the simulator never wrote (judged in OQ-11)

Result: **PASS**

Evidence: [evidence/oq-02-different.csv](evidence/oq-02-different.csv), [evidence/oq-02-missing.csv](evidence/oq-02-missing.csv)

### OQ-03: Live values arrive on time in normal operation

Functions: FS-04. Phase: baseline.

Acceptance: Source to historian receive time for live DCS values in the baseline, p99 <= 2000 ms.

Actual: 103601 live DCS values, p50 136 ms, p99 243 ms, max 257 ms

Result: **PASS**

### OQ-04: Nothing is lost through a 10-minute link cut, and held data is flagged

Functions: FS-03, FS-04, FS-07. Phase: cut.

Acceptance: 0 watchdog values missing; 0 journal rows missing from the historian; no DCS value with source time from cut + 15 s to restore - 2 s is stored as live (it comes as backfill, or as the last value in a Sparkplug birth); the edge reports its backlog delivered within 600 s of restore; live values in the 120 s after restore p99 <= 2000 ms.

Actual: watchdog values missing 0; journal rows missing 0; 0 of 185862 DCS values held during the cut stored as live (backfill 185512, birth 350); backlog delivered in 30274 ms; live after restore p50 137 / p99 247 / max 294 ms

Result: **PASS**

Evidence: [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-05: Nothing is lost through a broker restart

Functions: FS-03, FS-06. Phase: broker.

Acceptance: 0 watchdog values missing; 0 journal rows missing from the historian.

Actual: watchdog values missing 0; journal rows missing 0; backlog delivered in 2471 ms

Result: **PASS**

Evidence: [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-06: Nothing is lost through a 5-minute historian outage

Functions: FS-05, FS-06, FS-09. Phase: historian.

Acceptance: 0 watchdog values missing; 0 journal rows missing; 0 messages with unknown Sparkplug aliases.

Actual: watchdog values missing 0; journal rows missing 0; unknown aliases 0; backlog delivered in 16004 ms

Result: **PASS**

Evidence: [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-07: Each value is stored once and in sequence

Functions: FS-07. Phase: end.

Acceptance: For every watchdog tag over the whole run, consecutive stored rows (by source time) differ by exactly +1 except across gaps reported by the outage tests; 0 live values out of order.

Actual: 0 repeated or backward steps; 0 gaps outside edge restarts; out-of-order live values 0; copies dropped by the historian: live 0, backfill 4935, birth 1124

Result: **PASS**

Evidence: [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-09: An edge restart loses nothing it had journaled

Functions: FS-03. Phase: edgekill.

Acceptance: 0 journal rows missing; every missing reference value has a source time between kill - 2 s and restart + 30 s (residual risk R-10).

Actual: journal rows missing 0; 914 reference values missing, source times 2026-12-24T03:01:05.173+00:00 to 2026-12-24T03:01:34.174+00:00 (allowed 2026-12-24T03:01:03.459Z to 2026-12-24T03:02:05.665Z); watchdog values missing 1470 (edge down 30 s, 50 units)

Result: **PASS**

Evidence: [evidence/oq-09-missing.csv](evidence/oq-09-missing.csv), [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-10: A wrong edge clock does not change record timestamps

Functions: FS-02. Phase: clock.

Acceptance: With the edge clock 5 s ahead, reference values in the phase are stored with the simulator's source time (0 missing, 0 different), and the historian's edge lag (Sparkplug payload time) is between -6000 and -4000 ms, which shows the offset was applied and is visible. Meter values are reported, not judged (R-12).

Actual: 5720 reference value changes: 0 missing, 0 different; historian edge lag p50 -4997 ms; meter values (edge-stamped, R-12) receive minus source time p50 -4993 ms

Result: **PASS**

Evidence: [evidence/oq-10-different.csv](evidence/oq-10-different.csv), [evidence/oq-10-missing.csv](evidence/oq-10-missing.csv)

### OQ-11: Whole run, every reference value is accounted for

Functions: FS-02, FS-03, FS-04, FS-07. Phase: end.

Acceptance: Over the whole run, outside the OQ-09 dead window, every reference value change is stored unchanged (0 missing, 0 different) and the historian holds no reference-unit value the simulator never wrote.

Actual: 61335 reference value changes: 0 missing outside edge restarts (914 in all, dead windows: edge kill (OQ-09) 2026-12-24T03:01:03.459Z to 2026-12-24T03:02:05.665Z; edge restart for the clock test 2026-12-24T03:04:24.306Z to 2026-12-24T03:05:06.402Z), 0 different; 0 stored values the simulator never wrote

Result: **PASS**

Evidence: [evidence/oq-11-different.csv](evidence/oq-11-different.csv), [evidence/oq-11-missing.csv](evidence/oq-11-missing.csv)

## Deviations

None.

## Timeline

| UTC | Event |
|---|---|
| 2026-12-24T02:34:52.744Z | stack started |
| 2026-12-24T02:34:57.996Z | all 900 tags seen |
| 2026-12-24T02:35:28.480Z | phase baseline: start |
| 2026-12-24T02:40:58.502Z | phase baseline: end |
| 2026-12-24T02:40:58.507Z | phase cut: start |
| 2026-12-24T02:40:58.561Z | uplink cut |
| 2026-12-24T02:50:58.690Z | uplink restored |
| 2026-12-24T02:51:34.373Z | edge backlog delivered: 30274 ms |
| 2026-12-24T02:52:04.385Z | phase cut: end |
| 2026-12-24T02:52:04.387Z | phase broker: start |
| 2026-12-24T02:52:04.387Z | restarting the broker |
| 2026-12-24T02:52:09.208Z | broker restarted |
| 2026-12-24T02:52:14.359Z | edge backlog delivered: 2471 ms |
| 2026-12-24T02:52:44.370Z | phase broker: end |
| 2026-12-24T02:52:44.372Z | phase historian: start |
| 2026-12-24T02:52:44.461Z | killing the historian |
| 2026-12-24T02:57:44.747Z | historian started |
| 2026-12-24T02:58:05.108Z | edge backlog delivered: 16004 ms |
| 2026-12-24T02:58:35.119Z | phase historian: end |
| 2026-12-24T02:58:35.121Z | phase edgekill: start |
| 2026-12-24T02:58:35.220Z | uplink cut |
| 2026-12-24T03:01:05.459Z | edge killed |
| 2026-12-24T03:01:35.665Z | edge started (still cut off) |
| 2026-12-24T03:03:35.750Z | uplink restored |
| 2026-12-24T03:03:56.152Z | edge backlog delivered: 15000 ms |
| 2026-12-24T03:04:26.155Z | phase edgekill: end |
| 2026-12-24T03:04:26.157Z | phase clock: start |
| 2026-12-24T03:04:26.306Z | recreating the edge with its clock +5s |
| 2026-12-24T03:04:36.402Z | edge running with offset clock |
| 2026-12-24T03:08:06.419Z | phase clock: end |
| 2026-12-24T03:08:06.422Z | run end; stopping the edge |
