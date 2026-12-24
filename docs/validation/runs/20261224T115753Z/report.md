# Qualification run 20261224T115753Z

System: pharma-uns-lab DCS-to-historian interface. Commit `f8224b526d07ac6323c69ec96055ac16fae719af`. Edge image `pharma-uns-lab-edge`.

Started 2026-12-24T11:57:53.995Z, ended 2026-12-24T12:46:45.230Z. Result: **PASS**, 23 of 23 tests passed.

Executed by tools/oq.py (automated). Not reviewed or approved: a site would have the test reviewed and signed.

| Test | Title | Result | Actual |
|---|---|---|---|
| IQ-01 | Images are built from the commit under test | PASS | working tree clean; labels: edge f8224b526d07ac6323c69ec96055ac16fae719af, bridge f8224b526d07ac6323c69ec96055ac16fae719af, historian f8224b526d07ac6323c69ec96055ac16fae719af; commit f8224b526d07 |
| IQ-02 | Configuration matches the repository and the validated settings | PASS | all match |
| IQ-03 | Infrastructure versions are the specified ones | PASS | site-broker: HiveMQ CE 2025.5, file RBAC extension 4.6.21; dmz-broker: HiveMQ CE 2025.5, file RBAC extension 4.6.21; TimescaleDB 2.24.0, PostgreSQL 17.7 |
| IQ-04 | Schema and database role are as specified | PASS | unique (tag, source_time, value, value_text, quality) index present; historian sessions as historian_writer |
| IQ-05 | Hardening and secrets are as specified | PASS | tracked files under pki/ or secrets/: none; both ignored: True; secrets found in HEAD: none; site-broker: extensions ['hivemq-file-rbac-extension']; HIVEMQ_JMX_ENABLED=false; dmz-broker: extensions ['hivemq-file-rbac-extension']; HIVEMQ_JMX_ENABLED=false; postgres superuser accepts the image default password: False; edge: secrets ['mqtt-edge', 'opcua-edge']; key files ['edge.key']; bridge: secrets ['mqtt-bridge-dmz', 'mqtt-bridge-site']; key files ['bridge.key']; historian: secrets ['mqtt-historian', 'pg-historian']; key files ['historian.key'] |
| OQ-14 | Zones are separated and only the specified conduits are open | PASS | 478 connection attempts from 8 containers: 0 open where the zone model says closed; 9 of 9 specified flows open; internet reachable from 0 containers |
| OQ-15 | Brokers accept only authenticated clients | PASS | site-broker: 6 of 6 as expected; dmz-broker: 6 of 6 as expected |
| OQ-16 | Each identity can publish and subscribe only its own topics; fabricated data is refused | PASS | 14 of 14 publish/subscribe attempts as expected; fabricated conjugation/cr-101/tic-101/pv = 999.25 stored 0 times |
| OQ-17 | The DCS accepts only the edge, encrypted, and nobody can write to it | PASS | 5 of 5 cases as expected; setpoint write refused (BadUserAccessDenied: User does not have permission to perform the requested operation.(BadUserAccessDenied)), value 25.0 -> 25.0 |
| OQ-18 | Only rebirth requests reach the plant from above | PASS | arrived at the edge's command topic: rebirth only (of: reboot command, rebirth plus a setpoint write, rebirth only); DCMD publish from above refused (Not authorized) |
| OQ-08 | The interface's database role cannot change stored records | PASS | update/delete/truncate: ERROR:  permission denied for table samples; ERROR:  permission denied for table samples; ERROR:  permission denied for table samples; insert copy with on conflict: INSERT 0 0; plain insert copy: ERROR:  duplicate key value violates unique constraint "_hyper_1_1_chunk_samples_tag_source_time_value_value_text_quali"; stored row unchanged: True |
| OQ-01 | Every configured tag is recorded under its namespace path | PASS | 900 tags stored, 900 expected; 0 missing, 0 extra |
| OQ-02 | Values, source timestamps and qualities are recorded unchanged | PASS | 10516 reference value changes (146 Uncertain, 31 Bad): 0 missing, 0 different; 0 stored values the simulator never wrote (judged in OQ-11) |
| OQ-03 | Live values arrive on time in normal operation | PASS | 105551 live DCS values, p50 112 ms, p99 224 ms, max 446 ms |
| OQ-04 | Nothing is lost through a 10-minute link cut, and held data is flagged | PASS | watchdog values missing 0; journal rows missing 0; 0 of 184316 DCS values held during the cut stored as live (backfill 183956, birth 360); backlog delivered in 30092 ms; live after restore p50 112 / p99 224 / max 256 ms |
| OQ-05 | Nothing is lost through a restart of either broker | PASS | watchdog values missing 0; journal rows missing 0; backlog delivered in 2474 ms (site broker restart), 2383 ms (DMZ broker restart) |
| OQ-12 | Nothing is lost through a 10-minute cut of the DMZ link, and held data is flagged | PASS | watchdog values missing 0; journal rows missing 0; edge paused publishing 5.5 s after the cut; 0 of 185266 DCS values held during the cut stored as live (backfill 184866, birth 400); backlog delivered in 29939 ms |
| OQ-13 | Nothing is lost when the bridge is killed | PASS | watchdog values missing 0; journal rows missing 0; backlog delivered in 3445 ms |
| OQ-06 | Nothing is lost through a 5-minute historian outage | PASS | watchdog values missing 0; journal rows missing 0; unknown aliases 0; backlog delivered in 16150 ms |
| OQ-07 | Each value is stored once and in sequence | PASS | 0 repeated or backward steps; 0 gaps outside edge restarts; out-of-order live values 0; copies dropped by the historian: live 0, backfill 7343, birth 2398 |
| OQ-09 | An edge restart loses nothing it had journaled | PASS | journal rows missing 0; 893 reference values missing, source times 2026-12-24T12:39:27.762+00:00 to 2026-12-24T12:39:56.166+00:00 (allowed 2026-12-24T12:39:25.316Z to 2026-12-24T12:40:27.554Z); watchdog values missing 1470 (edge down 30 s, 50 units) |
| OQ-10 | A wrong edge clock does not change record timestamps | PASS | 5576 reference value changes: 0 missing, 0 different; historian edge lag p50 -4992 ms; meter values (edge-stamped, R-12) receive minus source time p50 -4988 ms |
| OQ-11 | Whole run, every reference value is accounted for | PASS | 86617 reference value changes: 0 missing and 0 different outside edge restarts (893 missing and 5 different in all, dead windows: edge kill (OQ-09) 2026-12-24T12:39:25.316Z to 2026-12-24T12:40:27.554Z; edge restart for the clock test 2026-12-24T12:42:46.319Z to 2026-12-24T12:43:28.425Z); 0 stored values the simulator never wrote |

## Tests

### IQ-01: Images are built from the commit under test

Functions: FS-10. Phase: install.

Acceptance: The working tree is clean, and the edge, bridge and historian images carry the label org.opencontainers.image.revision equal to the commit under test.

Actual: working tree clean; labels: edge f8224b526d07ac6323c69ec96055ac16fae719af, bridge f8224b526d07ac6323c69ec96055ac16fae719af, historian f8224b526d07ac6323c69ec96055ac16fae719af; commit f8224b526d07

Result: **PASS**

Evidence: [evidence/iq-01-images.json](evidence/iq-01-images.json)

### IQ-02: Configuration matches the repository and the validated settings

Functions: FS-10. Phase: install.

Acceptance: SHA-256 of uns.yaml, both brokers' config.xml and RBAC extension config, init.sql and 20-password.sh inside the containers equals the files at the commit under test; the edge environment equals validated_config.

Actual: all match

Result: **PASS**

Evidence: [evidence/iq-02-configuration.csv](evidence/iq-02-configuration.csv)

### IQ-03: Infrastructure versions are the specified ones

Functions: FS-10. Phase: install.

Acceptance: Both brokers run HiveMQ CE 2025.5 with the file RBAC extension 4.6.21 started; TimescaleDB extension 2.24.0, PostgreSQL 17.

Actual: site-broker: HiveMQ CE 2025.5, file RBAC extension 4.6.21; dmz-broker: HiveMQ CE 2025.5, file RBAC extension 4.6.21; TimescaleDB 2.24.0, PostgreSQL 17.7

Result: **PASS**

Evidence: [evidence/iq-03-versions.txt](evidence/iq-03-versions.txt)

### IQ-04: Schema and database role are as specified

Functions: FS-07, FS-08. Phase: install.

Acceptance: Unique index on samples (tag, source_time, value, value_text, quality) exists; the historian's session is connected as historian_writer.

Actual: unique (tag, source_time, value, value_text, quality) index present; historian sessions as historian_writer

Result: **PASS**

Evidence: [evidence/iq-04-schema.txt](evidence/iq-04-schema.txt)

### IQ-05: Hardening and secrets are as specified

Functions: FS-11, FS-15. Phase: install.

Acceptance: No file under pki/ or secrets/ is tracked and both are ignored, and no generated password occurs in the committed tree; each broker has only the RBAC extension and HIVEMQ_JMX_ENABLED=false; the database superuser refuses the image default password; the edge, bridge and historian each have exactly their own secrets mounted.

Actual: tracked files under pki/ or secrets/: none; both ignored: True; secrets found in HEAD: none; site-broker: extensions ['hivemq-file-rbac-extension']; HIVEMQ_JMX_ENABLED=false; dmz-broker: extensions ['hivemq-file-rbac-extension']; HIVEMQ_JMX_ENABLED=false; postgres superuser accepts the image default password: False; edge: secrets ['mqtt-edge', 'opcua-edge']; key files ['edge.key']; bridge: secrets ['mqtt-bridge-dmz', 'mqtt-bridge-site']; key files ['bridge.key']; historian: secrets ['mqtt-historian', 'pg-historian']; key files ['historian.key']

Result: **PASS**

Evidence: [evidence/iq-05-hardening.txt](evidence/iq-05-hardening.txt)

### OQ-14: Zones are separated and only the specified conduits are open

Functions: FS-11. Phase: security.

Acceptance: From every container, a TCP connection to every address of every other container on ports 4840, 5020, 8883, 1883, 9010 and 5432 is open exactly where the zone model allows it (edge to DCS, meters and site broker; bridge to both brokers; historian to the DMZ broker and the database; DCS and meters to each other) and closed everywhere else; 1.1.1.1:443 and 8.8.8.8:53 are unreachable from every container.

Actual: 478 connection attempts from 8 containers: 0 open where the zone model says closed; 9 of 9 specified flows open; internet reachable from 0 containers

Result: **PASS**

Evidence: [evidence/oq-14-matrix.md](evidence/oq-14-matrix.md), [evidence/oq-14-networks.json](evidence/oq-14-networks.json), [evidence/oq-14-reachability.csv](evidence/oq-14-reachability.csv)

### OQ-15: Brokers accept only authenticated clients

Functions: FS-12. Phase: security.

Acceptance: On each broker, plain MQTT on 1883, TLS without a client certificate, a certificate from another CA, no login and a wrong password are all refused; a lab certificate with a valid login connects (positive control).

Actual: site-broker: 6 of 6 as expected; dmz-broker: 6 of 6 as expected

Result: **PASS**

Evidence: [evidence/oq-15-mqtt-authentication.csv](evidence/oq-15-mqtt-authentication.csv)

### OQ-16: Each identity can publish and subscribe only its own topics; fabricated data is refused

Functions: FS-12. Phase: security.

Acceptance: Every forbidden publish or subscribe in the case list is refused (PUBACK or SUBACK Not authorized), every allowed one succeeds; a fabricated birth carrying a reactor temperature of 999.25, published with the site bridge's and the historian's credentials, is refused and never stored.

Actual: 14 of 14 publish/subscribe attempts as expected; fabricated conjugation/cr-101/tic-101/pv = 999.25 stored 0 times

Result: **PASS**

Evidence: [evidence/oq-16-mqtt-authorization.csv](evidence/oq-16-mqtt-authorization.csv)

### OQ-17: The DCS accepts only the edge, encrypted, and nobody can write to it

Functions: FS-13. Phase: security.

Acceptance: Security mode None, anonymous login, a wrong password and an impostor certificate (same CA and application URI as the edge, not pinned) are refused; the edge's certificate with its password opens a session (positive control), in which writing a setpoint (writable by its access level, as on a DCS) is refused for lack of permission (BadUserAccessDenied) and the value is unchanged.

Actual: 5 of 5 cases as expected; setpoint write refused (BadUserAccessDenied: User does not have permission to perform the requested operation.(BadUserAccessDenied)), value 25.0 -> 25.0

Result: **PASS**

Evidence: [evidence/oq-17-opcua.csv](evidence/oq-17-opcua.csv)

### OQ-18: Only rebirth requests reach the plant from above

Functions: FS-14. Phase: security.

Acceptance: Of three NCMD messages published at the DMZ with the historian's credentials (a reboot command, a rebirth with a setpoint write, a rebirth alone), only the rebirth alone arrives on the edge's command topic at the site broker; publishing a DCMD at the DMZ is refused.

Actual: arrived at the edge's command topic: rebirth only (of: reboot command, rebirth plus a setpoint write, rebirth only); DCMD publish from above refused (Not authorized)

Result: **PASS**

Evidence: [evidence/oq-18-arrived.json](evidence/oq-18-arrived.json), [evidence/oq-18-commands.csv](evidence/oq-18-commands.csv)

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

Actual: 10516 reference value changes (146 Uncertain, 31 Bad): 0 missing, 0 different; 0 stored values the simulator never wrote (judged in OQ-11)

Result: **PASS**

Evidence: [evidence/oq-02-different.csv](evidence/oq-02-different.csv), [evidence/oq-02-missing.csv](evidence/oq-02-missing.csv)

### OQ-03: Live values arrive on time in normal operation

Functions: FS-04. Phase: baseline.

Acceptance: Source to historian receive time for live DCS values in the baseline, p99 <= 2000 ms.

Actual: 105551 live DCS values, p50 112 ms, p99 224 ms, max 446 ms

Result: **PASS**

### OQ-04: Nothing is lost through a 10-minute link cut, and held data is flagged

Functions: FS-03, FS-04, FS-07. Phase: cut.

Acceptance: 0 watchdog values missing; 0 journal rows missing from the historian; no DCS value with source time from cut + 15 s to restore - 2 s is stored as live (it comes as backfill, or as the last value in a Sparkplug birth); the edge reports its backlog delivered within 600 s of restore; live values from restore to 120 s after it (or to 5 s before the phase ends, if sooner) p99 <= 2000 ms.

Actual: watchdog values missing 0; journal rows missing 0; 0 of 184316 DCS values held during the cut stored as live (backfill 183956, birth 360); backlog delivered in 30092 ms; live after restore p50 112 / p99 224 / max 256 ms

Result: **PASS**

Evidence: [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-05: Nothing is lost through a restart of either broker

Functions: FS-03, FS-06, FS-14. Phase: broker.

Acceptance: Through a restart of the site broker and then of the DMZ broker, 0 watchdog values missing; 0 journal rows missing from the historian.

Actual: watchdog values missing 0; journal rows missing 0; backlog delivered in 2474 ms (site broker restart), 2383 ms (DMZ broker restart)

Result: **PASS**

Evidence: [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-12: Nothing is lost through a 10-minute cut of the DMZ link, and held data is flagged

Functions: FS-03, FS-04, FS-05, FS-14. Phase: dmzcut.

Acceptance: With the bridge cut off from the DMZ for 10 minutes, 0 watchdog values missing; 0 journal rows missing; no DCS value with source time from cut + 15 s to restore - 2 s is stored as live; the edge reports its backlog delivered within 600 s of restore.

Actual: watchdog values missing 0; journal rows missing 0; edge paused publishing 5.5 s after the cut; 0 of 185266 DCS values held during the cut stored as live (backfill 184866, birth 400); backlog delivered in 29939 ms

Result: **PASS**

Evidence: [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-13: Nothing is lost when the bridge is killed

Functions: FS-14. Phase: bridgekill.

Acceptance: With the bridge killed for 30 s and started again, 0 watchdog values missing; 0 journal rows missing.

Actual: watchdog values missing 0; journal rows missing 0; backlog delivered in 3445 ms

Result: **PASS**

Evidence: [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-06: Nothing is lost through a 5-minute historian outage

Functions: FS-05, FS-06, FS-09. Phase: historian.

Acceptance: 0 watchdog values missing; 0 journal rows missing; 0 messages with unknown Sparkplug aliases.

Actual: watchdog values missing 0; journal rows missing 0; unknown aliases 0; backlog delivered in 16150 ms

Result: **PASS**

Evidence: [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-07: Each value is stored once and in sequence

Functions: FS-07. Phase: end.

Acceptance: For every watchdog tag over the whole run, consecutive stored rows (by source time) differ by exactly +1 except across gaps reported by the outage tests; 0 live values out of order.

Actual: 0 repeated or backward steps; 0 gaps outside edge restarts; out-of-order live values 0; copies dropped by the historian: live 0, backfill 7343, birth 2398

Result: **PASS**

Evidence: [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-09: An edge restart loses nothing it had journaled

Functions: FS-03. Phase: edgekill.

Acceptance: 0 journal rows missing; every missing reference value has a source time between kill - 2 s and restart + 30 s (residual risk R-10).

Actual: journal rows missing 0; 893 reference values missing, source times 2026-12-24T12:39:27.762+00:00 to 2026-12-24T12:39:56.166+00:00 (allowed 2026-12-24T12:39:25.316Z to 2026-12-24T12:40:27.554Z); watchdog values missing 1470 (edge down 30 s, 50 units)

Result: **PASS**

Evidence: [evidence/oq-09-missing.csv](evidence/oq-09-missing.csv), [evidence/watchdog-gaps.csv](evidence/watchdog-gaps.csv)

### OQ-10: A wrong edge clock does not change record timestamps

Functions: FS-02. Phase: clock.

Acceptance: With the edge clock 5 s ahead, reference values in the phase are stored with the simulator's source time (0 missing, 0 different), and the historian's edge lag (Sparkplug payload time) is between -6000 and -4000 ms, which shows the offset was applied and is visible. Meter values are reported, not judged (R-12).

Actual: 5576 reference value changes: 0 missing, 0 different; historian edge lag p50 -4992 ms; meter values (edge-stamped, R-12) receive minus source time p50 -4988 ms

Result: **PASS**

Evidence: [evidence/oq-10-different.csv](evidence/oq-10-different.csv), [evidence/oq-10-missing.csv](evidence/oq-10-missing.csv)

### OQ-11: Whole run, every reference value is accounted for

Functions: FS-02, FS-03, FS-04, FS-07. Phase: end.

Acceptance: Over the whole run, outside the dead windows of the edge restarts (OQ-09 and the clock test), every reference value change is stored unchanged (0 missing, 0 different) and the historian holds no reference-unit value the simulator never wrote.

Actual: 86617 reference value changes: 0 missing and 0 different outside edge restarts (893 missing and 5 different in all, dead windows: edge kill (OQ-09) 2026-12-24T12:39:25.316Z to 2026-12-24T12:40:27.554Z; edge restart for the clock test 2026-12-24T12:42:46.319Z to 2026-12-24T12:43:28.425Z); 0 stored values the simulator never wrote

Result: **PASS**

Evidence: [evidence/oq-11-different.csv](evidence/oq-11-different.csv), [evidence/oq-11-missing.csv](evidence/oq-11-missing.csv)

## Zone reachability (OQ-14)

Open TCP ports from each container (rows) to each container (columns), on any of its addresses; · none.

| from \ to | dcs-sim | ems-sim | edge | site-broker | bridge | dmz-broker | historian | db |
|---|---|---|---|---|---|---|---|---|
| dcs-sim | — | 5020 | · | · | · | · | · | · |
| ems-sim | 4840 | — | · | · | · | · | · | · |
| edge | 4840 | 5020 | — | 8883 | · | · | · | · |
| site-broker | · | · | · | — | · | · | · | · |
| bridge | · | · | · | 8883 | — | 8883 | · | · |
| dmz-broker | · | · | · | · | · | — | · | · |
| historian | · | · | · | · | · | 8883 | — | 5432 |
| db | · | · | · | · | · | · | · | — |

## Deviations

None.

## Timeline

| UTC | Event |
|---|---|
| 2026-12-24T11:58:11.357Z | stack started |
| 2026-12-24T11:58:16.736Z | all 900 tags seen |
| 2026-12-24T11:58:49.721Z | security tests: start |
| 2026-12-24T12:00:34.458Z | security tests: end |
| 2026-12-24T12:00:34.458Z | phase baseline: start |
| 2026-12-24T12:06:04.477Z | phase baseline: end |
| 2026-12-24T12:06:04.480Z | phase cut: start |
| 2026-12-24T12:06:04.580Z | uplink cut |
| 2026-12-24T12:16:04.667Z | uplink restored |
| 2026-12-24T12:16:35.645Z | edge backlog delivered: 30092 ms |
| 2026-12-24T12:17:05.646Z | phase cut: end |
| 2026-12-24T12:17:05.647Z | phase dmzcut: start |
| 2026-12-24T12:17:05.689Z | DMZ link cut (bridge to DMZ broker) |
| 2026-12-24T12:27:05.793Z | DMZ link restored |
| 2026-12-24T12:27:41.481Z | edge backlog delivered: 29939 ms |
| 2026-12-24T12:28:11.535Z | phase dmzcut: end |
| 2026-12-24T12:28:11.536Z | phase broker: start |
| 2026-12-24T12:28:11.536Z | restarting the site-broker |
| 2026-12-24T12:28:16.053Z | site-broker restarted |
| 2026-12-24T12:28:21.187Z | edge backlog delivered: 2474 ms |
| 2026-12-24T12:28:51.190Z | restarting the dmz-broker |
| 2026-12-24T12:28:55.660Z | dmz-broker restarted |
| 2026-12-24T12:29:00.805Z | edge backlog delivered: 2383 ms |
| 2026-12-24T12:30:00.815Z | phase broker: end |
| 2026-12-24T12:30:00.818Z | phase historian: start |
| 2026-12-24T12:30:00.886Z | killing the historian |
| 2026-12-24T12:35:01.167Z | historian started |
| 2026-12-24T12:35:21.551Z | edge backlog delivered: 16150 ms |
| 2026-12-24T12:35:51.557Z | phase historian: end |
| 2026-12-24T12:35:51.559Z | phase bridgekill: start |
| 2026-12-24T12:35:51.559Z | killing the bridge |
| 2026-12-24T12:36:21.934Z | bridge started |
| 2026-12-24T12:36:27.057Z | edge backlog delivered: 3445 ms |
| 2026-12-24T12:36:57.061Z | phase bridgekill: end |
| 2026-12-24T12:36:57.063Z | phase edgekill: start |
| 2026-12-24T12:36:57.121Z | uplink cut |
| 2026-12-24T12:39:27.316Z | edge killed |
| 2026-12-24T12:39:57.554Z | edge started (still cut off) |
| 2026-12-24T12:41:57.672Z | uplink restored |
| 2026-12-24T12:42:18.091Z | edge backlog delivered: 14949 ms |
| 2026-12-24T12:42:48.097Z | phase edgekill: end |
| 2026-12-24T12:42:48.101Z | phase clock: start |
| 2026-12-24T12:42:48.319Z | recreating the edge with its clock +5s |
| 2026-12-24T12:42:58.425Z | edge running with offset clock |
| 2026-12-24T12:46:28.443Z | phase clock: end |
| 2026-12-24T12:46:28.452Z | run end; stopping the edge |
