# Validation spec: pharma-uns-lab DCS-to-historian interface

Rendered from [validation/spec.yaml](../../validation/spec.yaml) by `uv run tools/oq.py --render`; edit the YAML, not this file.

## Components and GAMP 5 categories

| Component | Version | Category | Note |
|---|---|---|---|
| edge gateway | this repo | 5 | custom Rust application; uns.yaml is its configuration |
| historian writer | this repo | 5 | custom Rust application |
| HiveMQ CE | 2025.5 | 1 | MQTT broker, infrastructure software; broker/config.xml |
| TimescaleDB on PostgreSQL | 2.24.0 / 17 | 1 | database engine, infrastructure software |
| SQLite (bundled in the edge) | via rusqlite 0.44 | 1 | embedded database engine |
| DCS and meter simulators | this repo | n/a | test tools standing in for the DCS and meters; not part of the system |

## Validated configuration

| Setting | Value |
|---|---|
| FORMAT | sparkplug |
| BACKFILL | live-first |
| BACKFILL_RATE | 10000 |
| BACKFILL_WINDOW | 200 |
| STORE_SYNC | FULL |
| PUBLISH_MS | 250 |

## User requirements

| ID | Requirement | GxP |
|---|---|---|
| URS-01 | Every configured DCS parameter and energy-meter register is recorded in the historian. | yes |
| URS-02 | A recorded value is identical to what the source produced, with its value, source timestamp and quality. | yes |
| URS-03 | Every record names its source through the site's ISA-95 namespace. | yes |
| URS-04 | No data is lost through a network outage of up to 10 minutes, a broker restart or a historian outage of up to 5 minutes. | yes |
| URS-05 | Data that was held during an outage and delivered later can be told apart from live data. | yes |
| URS-06 | A value is stored once, however many times it is delivered. | yes |
| URS-07 | The interface cannot change or delete a stored record. | yes |
| URS-08 | Record timestamps come from the source, not from the clock of the edge or the historian. | yes |
| URS-09 | The installed software and configuration are the ones that were tested. | yes |
| URS-10 | Live values reach the historian within 2 s (99th percentile), also while a backlog is being delivered. | no |

## Functional specification

| ID | Function | Meets |
|---|---|---|
| FS-01 | The edge maps each OPC UA node and Modbus register in config/uns.yaml to <enterprise>/<site>/<area>/<path>, for every unit. | URS-01, URS-03 |
| FS-02 | The edge subscribes to each OPC UA node with the default data change trigger (a value is reported when its value or status changes), carries the SourceTimestamp in milliseconds and folds the status code to 192 (Good), 64 (Uncertain) or 0 (Bad); a Bad value, which OPC UA servers send without a value, is kept as null with quality 0; the historian stores value, source time and quality unchanged. Modbus has no timestamps, so meter values are stamped by the edge clock at the poll. | URS-02, URS-08 |
| FS-03 | The edge writes every sample to its SQLite journal (synchronous FULL) before publishing it, and marks it delivered only when the broker's PUBACK for its message arrives. | URS-04 |
| FS-04 | After a reconnect the edge resends undelivered samples flagged as historical, live data first, at most 10,000 samples a second; the historian stores them with via = backfill. | URS-04, URS-05, URS-10 |
| FS-05 | The edge publishes only while the historian's Sparkplug STATE says it is online. | URS-04 |
| FS-06 | The historian holds a persistent MQTT session and acknowledges a message only after its rows are committed. | URS-04 |
| FS-07 | The historian stores a value once per (tag, source time, value, quality); a later identical copy is dropped and counted. Two different values with the same source time are both kept, in arrival order. | URS-06 |
| FS-08 | The historian writes as the database role historian_writer, which may insert and read samples but not update, delete or truncate them. | URS-07 |
| FS-09 | The historian saves Sparkplug alias state with the rows it came with, so after a restart it decodes data the broker queued for it. | URS-04 |
| FS-10 | Edge and historian images carry the commit they were built from; uns.yaml, the broker configuration and the schema are version-controlled files mounted read-only. | URS-09 |

## Risk assessment

GAMP 5 method: risk class from severity and probability (1 highest), risk priority from class and detectability.

| ID | Hazard | Functions | S | P | Class | D | Priority | Control |
|---|---|---|---|---|---|---|---|---|
| R-01 | Values produced during a network outage never reach the historian. | FS-03, FS-04 | H | H | 1 | L | H | Journal at the edge, resend after reconnect. |
| R-02 | The broker acknowledges data it later drops (a PUBACK only means the broker has it). | FS-03, FS-06 | H | M | 1 | L | H | Historian acks after commit; backlog rate limit; journal reconciliation in test. |
| R-03 | Data is lost while the historian is down or after it restarts. | FS-05, FS-06, FS-09 | H | M | 1 | L | H | STATE gating, persistent session, persisted aliases. |
| R-04 | Value, timestamp or quality is altered in transit (conversion, rounding, time zone, mapping of status codes). | FS-02 | H | L | 2 | L | H | Compare every value of reference units with what the simulator produced. |
| R-05 | A tag is missing or mapped to the wrong path. | FS-01 | H | L | 2 | M | M | Namespace completeness check against uns.yaml. |
| R-06 | A value delivered twice is stored twice, so totals and counts are wrong. | FS-07 | M | H | 1 | M | H | Unique (tag, source_time) in the database. |
| R-07 | Held data is shown as live, or the backlog delays live values. | FS-04 | M | M | 2 | L | H | Historical flag; live-first resend with a rate limit. |
| R-08 | A wrong edge clock shifts record timestamps. | FS-02 | H | M | 1 | L | H | Timestamps from the DCS; the edge clock is never used for DCS data. |
| R-12 | Energy-meter values carry the edge's poll time, so a wrong edge clock shifts them. | FS-02 | M | M | 2 | M | M | Procedural (time synchronisation of the edge, not tested here). The historian measures the edge's clock offset from Sparkplug payload times, which makes a drift visible (OQ-10). |
| R-09 | A stored record is changed or deleted by the interface. | FS-08 | H | L | 2 | L | H | Least-privilege database role. |
| R-10 | The edge crashes or restarts and loses data. | FS-03 | H | M | 1 | M | H | Journal survives the restart. Residual risk accepted for now: values the DCS produced while the edge was down are not recovered (needs OPC UA HistoryRead). |
| R-11 | The installed software or configuration differs from what was tested. | FS-10 | H | L | 2 | M | M | Image revision label and configuration hashes checked at installation. |

## Test scripts

| ID | Title | Functions | Phase | Acceptance criteria |
|---|---|---|---|---|
| IQ-01 | Images are built from the commit under test | FS-10 | install | The working tree is clean, and the edge and historian images carry the label org.opencontainers.image.revision equal to the commit under test. |
| IQ-02 | Configuration matches the repository and the validated settings | FS-10 | install | SHA-256 of uns.yaml, broker config.xml and init.sql inside the containers equals the files at the commit under test; the edge environment equals validated_config. |
| IQ-03 | Infrastructure versions are the specified ones | FS-10 | install | Broker image hivemq/hivemq-ce:2025.5, TimescaleDB extension 2.24.0, PostgreSQL 17. |
| IQ-04 | Schema and database role are as specified | FS-07, FS-08 | install | Unique index on samples (tag, source_time, value, value_text, quality) exists; the historian's session is connected as historian_writer. |
| OQ-01 | Every configured tag is recorded under its namespace path | FS-01 | baseline | The set of tags in the historian equals the set expanded from uns.yaml for the configured units and meters (no missing, no extra). |
| OQ-02 | Values, source timestamps and qualities are recorded unchanged | FS-02 | baseline | For the reference units, every value change the simulator wrote during the baseline is in the historian with the same value, source time (ms) and quality; 0 missing, 0 different; Bad and Uncertain values each occur at least once. |
| OQ-03 | Live values arrive on time in normal operation | FS-04 | baseline | Source to historian receive time for live DCS values in the baseline, p99 <= 2000 ms. |
| OQ-04 | Nothing is lost through a 10-minute link cut, and held data is flagged | FS-03, FS-04, FS-07 | cut | 0 watchdog values missing; 0 journal rows missing from the historian; no DCS value with source time from cut + 15 s to restore - 2 s is stored as live (it comes as backfill, or as the last value in a Sparkplug birth); the edge reports its backlog delivered within 600 s of restore; live values in the 120 s after restore p99 <= 2000 ms. |
| OQ-05 | Nothing is lost through a broker restart | FS-03, FS-06 | broker | 0 watchdog values missing; 0 journal rows missing from the historian. |
| OQ-06 | Nothing is lost through a 5-minute historian outage | FS-05, FS-06, FS-09 | historian | 0 watchdog values missing; 0 journal rows missing; 0 messages with unknown Sparkplug aliases. |
| OQ-07 | Each value is stored once and in sequence | FS-07 | end | For every watchdog tag over the whole run, consecutive stored rows (by source time) differ by exactly +1 except across gaps reported by the outage tests; 0 live values out of order. |
| OQ-08 | The interface's database role cannot change stored records | FS-08 | baseline | As historian_writer, UPDATE, DELETE and TRUNCATE on samples are refused (permission denied); inserting an exact copy of a stored row is dropped (with ON CONFLICT DO NOTHING) or refused (without); the stored row is unchanged. |
| OQ-09 | An edge restart loses nothing it had journaled | FS-03 | edgekill | 0 journal rows missing; every missing reference value has a source time between kill - 2 s and restart + 30 s (residual risk R-10). |
| OQ-10 | A wrong edge clock does not change record timestamps | FS-02 | clock | With the edge clock 5 s ahead, reference values in the phase are stored with the simulator's source time (0 missing, 0 different), and the historian's edge lag (Sparkplug payload time) is between -6000 and -4000 ms, which shows the offset was applied and is visible. Meter values are reported, not judged (R-12). |
| OQ-11 | Whole run, every reference value is accounted for | FS-02, FS-03, FS-04, FS-07 | end | Over the whole run, outside the OQ-09 dead window, every reference value change is stored unchanged (0 missing, 0 different) and the historian holds no reference-unit value the simulator never wrote. |

## Test conditions

| Condition | Value |
|---|---|
| UNITS | 50 |
| TRUTH_UNITS | 1,2,3,4,5 |
| FAULT_RATE | 0.01 |
| baseline_s | 300 |
| cut_s | 600 |
| historian_outage_s | 300 |
| edgekill_cut_s | 300 |
| edge_dead_s | 30 |
| clock_s | 180 |
| clock_offset | +5s |
| settle_s | 30 |
| recover_timeout_s | 900 |

## Traceability matrix

Generated from validation/spec.yaml. 

| Requirement | Function | Risks | Tests |
|---|---|---|---|
| URS-01 | FS-01 | R-05 | OQ-01 |
| URS-02 | FS-02 | R-04, R-08, R-12 | OQ-02, OQ-10, OQ-11 |
| URS-03 | FS-01 | R-05 | OQ-01 |
| URS-04 | FS-03 | R-01, R-02, R-10 | OQ-04, OQ-05, OQ-09, OQ-11 |
| URS-04 | FS-04 | R-01, R-07 | OQ-03, OQ-04, OQ-11 |
| URS-04 | FS-05 | R-03 | OQ-06 |
| URS-04 | FS-06 | R-02, R-03 | OQ-05, OQ-06 |
| URS-04 | FS-09 | R-03 | OQ-06 |
| URS-05 | FS-04 | R-01, R-07 | OQ-03, OQ-04, OQ-11 |
| URS-06 | FS-07 | R-06 | IQ-04, OQ-04, OQ-07, OQ-11 |
| URS-07 | FS-08 | R-09 | IQ-04, OQ-08 |
| URS-08 | FS-02 | R-04, R-08, R-12 | OQ-02, OQ-10, OQ-11 |
| URS-09 | FS-10 | R-11 | IQ-01, IQ-02, IQ-03 |
| URS-10 | FS-04 | R-01, R-07 | OQ-03, OQ-04, OQ-11 |

Requirements without a test: none.
