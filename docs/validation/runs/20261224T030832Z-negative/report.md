# Qualification run 20261224T030832Z-negative

System: pharma-uns-lab DCS-to-historian interface. Commit `ff0183eb5e6bb0012a1f51db631ac27842a830f8`. Edge image `pharma-uns-lab-edge:part1` (negative control: the Part 1 edge, expected to fail).

Started 2026-12-24T03:08:32.836Z, ended 2026-12-24T03:26:55.373Z. Result: **FAIL**, 6 of 11 tests passed.

Executed by tools/oq.py (automated). Not reviewed or approved: a site would have the test reviewed and signed.

| Test | Title | Result | Actual |
|---|---|---|---|
| IQ-01 | Images are built from the commit under test | **FAIL** | working tree clean; edge label (none), historian label ff0183eb5e6bb0012a1f51db631ac27842a830f8; commit ff0183eb5e6b |
| IQ-02 | Configuration matches the repository and the validated settings | PASS | all match |
| IQ-03 | Infrastructure versions are the specified ones | PASS | broker hivemq/hivemq-ce:2025.5, TimescaleDB 2.24.0, PostgreSQL 17.7 |
| IQ-04 | Schema and database role are as specified | PASS | unique (tag, source_time, value, value_text, quality) index present; historian sessions as historian_writer |
| OQ-08 | The interface's database role cannot change stored records | PASS | update/delete/truncate: ERROR:  permission denied for table samples; ERROR:  permission denied for table samples; ERROR:  permission denied for table samples; insert copy with on conflict: INSERT 0 0; plain insert copy: ERROR:  duplicate key value violates unique constraint "_hyper_1_1_chunk_samples_tag_source_time_value_value_text_quali"; stored row unchanged: True |
| OQ-01 | Every configured tag is recorded under its namespace path | PASS | 900 tags stored, 900 expected; 0 missing, 0 extra |
| OQ-02 | Values, source timestamps and qualities are recorded unchanged | **FAIL** | 10335 reference value changes (144 Uncertain, 33 Bad): 33 missing, 0 different; 0 stored values the simulator never wrote (judged in OQ-11) |
| OQ-03 | Live values arrive on time in normal operation | PASS | 103223 live DCS values, p50 137 ms, p99 243 ms, max 262 ms |
| OQ-04 | Nothing is lost through a 10-minute link cut, and held data is flagged | **FAIL** | watchdog values missing 450; journal rows missing n/a (no journal); 185376 of 185376 DCS values held during the cut stored as live (backfill 0, birth 0); backlog delivered in not reported ms; live after restore p50 137 / p99 1876 / max 3011 ms |
| OQ-07 | Each value is stored once and in sequence | **FAIL** | 0 repeated or backward steps; 50 gaps outside edge restarts; out-of-order live values 0; copies dropped by the historian: live 0, backfill 0, birth 0 |
| OQ-11 | Whole run, every reference value is accounted for | **FAIL** | 32475 reference value changes: 379 missing outside edge restarts (379 in all, dead windows: none), 20 different; 20 stored values the simulator never wrote |

## Tests

### IQ-01: Images are built from the commit under test

Functions: FS-10. Phase: install.

Acceptance: The working tree is clean, and the edge and historian images carry the label org.opencontainers.image.revision equal to the commit under test.

Actual: working tree clean; edge label (none), historian label ff0183eb5e6bb0012a1f51db631ac27842a830f8; commit ff0183eb5e6b

Result: **FAIL**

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

Actual: 10335 reference value changes (144 Uncertain, 33 Bad): 33 missing, 0 different; 0 stored values the simulator never wrote (judged in OQ-11)

Result: **FAIL**

Evidence: [evidence/oq-02-different.csv](evidence/oq-02-different.csv), [evidence/oq-02-missing.csv](evidence/oq-02-missing.csv)

### OQ-03: Live values arrive on time in normal operation

Functions: FS-04. Phase: baseline.

Acceptance: Source to historian receive time for live DCS values in the baseline, p99 <= 2000 ms.

Actual: 103223 live DCS values, p50 137 ms, p99 243 ms, max 262 ms

Result: **PASS**

### OQ-04: Nothing is lost through a 10-minute link cut, and held data is flagged

Functions: FS-03, FS-04, FS-07. Phase: cut.

Acceptance: 0 watchdog values missing; 0 journal rows missing from the historian; no DCS value with source time from cut + 15 s to restore - 2 s is stored as live (it comes as backfill, or as the last value in a Sparkplug birth); the edge reports its backlog delivered within 600 s of restore; live values in the 120 s after restore p99 <= 2000 ms.

Actual: watchdog values missing 450; journal rows missing n/a (no journal); 185376 of 185376 DCS values held during the cut stored as live (backfill 0, birth 0); backlog delivered in not reported ms; live after restore p50 137 / p99 1876 / max 3011 ms

Result: **FAIL**

Evidence: [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-07: Each value is stored once and in sequence

Functions: FS-07. Phase: end.

Acceptance: For every watchdog tag over the whole run, consecutive stored rows (by source time) differ by exactly +1 except across gaps reported by the outage tests; 0 live values out of order.

Actual: 0 repeated or backward steps; 50 gaps outside edge restarts; out-of-order live values 0; copies dropped by the historian: live 0, backfill 0, birth 0

Result: **FAIL**

Evidence: [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-11: Whole run, every reference value is accounted for

Functions: FS-02, FS-03, FS-04, FS-07. Phase: end.

Acceptance: Over the whole run, outside the OQ-09 dead window, every reference value change is stored unchanged (0 missing, 0 different) and the historian holds no reference-unit value the simulator never wrote.

Actual: 32475 reference value changes: 379 missing outside edge restarts (379 in all, dead windows: none), 20 different; 20 stored values the simulator never wrote

Result: **FAIL**

Evidence: [evidence/oq-11-different.csv](evidence/oq-11-different.csv), [evidence/oq-11-missing.csv](evidence/oq-11-missing.csv)

## Deviations

- IQ-01: working tree clean; edge label (none), historian label ff0183eb5e6bb0012a1f51db631ac27842a830f8; commit ff0183eb5e6b
- OQ-02: 10335 reference value changes (144 Uncertain, 33 Bad): 33 missing, 0 different; 0 stored values the simulator never wrote (judged in OQ-11)
- OQ-04: watchdog values missing 450; journal rows missing n/a (no journal); 185376 of 185376 DCS values held during the cut stored as live (backfill 0, birth 0); backlog delivered in not reported ms; live after restore p50 137 / p99 1876 / max 3011 ms
- OQ-07: 0 repeated or backward steps; 50 gaps outside edge restarts; out-of-order live values 0; copies dropped by the historian: live 0, backfill 0, birth 0
- OQ-11: 32475 reference value changes: 379 missing outside edge restarts (379 in all, dead windows: none), 20 different; 20 stored values the simulator never wrote

## Timeline

| UTC | Event |
|---|---|
| 2026-12-24T03:08:39.972Z | stack started |
| 2026-12-24T03:08:50.361Z | all 900 tags seen |
| 2026-12-24T03:09:20.824Z | phase baseline: start |
| 2026-12-24T03:14:50.837Z | phase baseline: end |
| 2026-12-24T03:14:50.842Z | phase cut: start |
| 2026-12-24T03:14:50.900Z | uplink cut |
| 2026-12-24T03:24:50.994Z | uplink restored |
| 2026-12-24T03:26:18.095Z | edge backlog delivered: None ms |
| 2026-12-24T03:26:48.108Z | phase cut: end |
| 2026-12-24T03:26:48.110Z | run end; stopping the edge |
