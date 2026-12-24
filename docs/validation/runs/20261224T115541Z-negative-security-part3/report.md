# Qualification run 20261224T115541Z-negative-security-part3

System: pharma-uns-lab DCS-to-historian interface. Commit `3399cba4346e20a44270e2d9082ff285109c1a0d`. Stack: `part3` (negative control for the security tests; the runner is from `a36c72393e09`).

Started 2026-12-24T11:55:41.979Z, ended 2026-12-24T11:57:11.072Z. Result: **FAIL (negative control: the security tests against the stack at part3, expected to fail)**, 0 of 5 tests passed.

Executed by tools/oq.py (automated). Not reviewed or approved: a site would have the test reviewed and signed.

| Test | Title | Result | Actual |
|---|---|---|---|
| OQ-14 | Zones are separated and only the specified conduits are open | **FAIL** | 222 connection attempts from 6 containers: 8 open where the zone model says closed (edge -> broker uns:1883; edge -> broker uns:9010; edge -> db uns:5432; broker -> db uns:5432; historian -> broker uns:1883; historian -> broker uns:9010; db -> broker uns:1883; db -> broker uns:9010); 5 of 9 specified flows open (not open: bridge -> dmz-broker:8883; bridge -> site-broker:8883; edge -> site-broker:8883; historian -> dmz-broker:8883); internet reachable from 12 containers |
| OQ-15 | Brokers accept only authenticated clients | **FAIL** | broker: 0 of 1 as expected; not as expected: broker plain TCP 1883, no login: connected |
| OQ-16 | Each identity can publish and subscribe only its own topics; fabricated data is refused | **FAIL** | 0 of 3 publish/subscribe attempts as expected (not as expected: anonymous publish spBv1.0/labpharma-sg01/DBIRTH/edge-adc1/probe: Success; anonymous subscribe #: Granted QoS 1; anonymous publish spBv1.0/labpharma-sg01/DCMD/edge-adc1/x: Success); fabricated conjugation/cr-101/tic-101/pv = 999.25 stored 1 times |
| OQ-17 | The DCS accepts only the edge, encrypted, and nobody can write to it | **FAIL** | 0 of 1 cases as expected (not as expected: security None, anonymous; write a setpoint: connected); setpoint write refused (BadNotWritable: The access level does not allow writing to the Node.(BadNotWritable)), value 37.0 -> 37.0 |
| OQ-18 | Only rebirth requests reach the plant from above | **FAIL** | arrived at the edge's command topic: reboot command, rebirth plus a setpoint write, rebirth only (of: reboot command, rebirth plus a setpoint write, rebirth only); DCMD publish from above ACCEPTED (Success) |

## Tests

### OQ-14: Zones are separated and only the specified conduits are open

Functions: FS-11. Phase: security.

Acceptance: From every container, a TCP connection to every address of every other container on ports 4840, 5020, 8883, 1883, 9010 and 5432 is open exactly where the zone model allows it (edge to DCS, meters and site broker; bridge to both brokers; historian to the DMZ broker and the database; DCS and meters to each other) and closed everywhere else; 1.1.1.1:443 and 8.8.8.8:53 are unreachable from every container.

Actual: 222 connection attempts from 6 containers: 8 open where the zone model says closed (edge -> broker uns:1883; edge -> broker uns:9010; edge -> db uns:5432; broker -> db uns:5432; historian -> broker uns:1883; historian -> broker uns:9010; db -> broker uns:1883; db -> broker uns:9010); 5 of 9 specified flows open (not open: bridge -> dmz-broker:8883; bridge -> site-broker:8883; edge -> site-broker:8883; historian -> dmz-broker:8883); internet reachable from 12 containers

Result: **FAIL**

Evidence: [evidence/oq-14-matrix.md](evidence/oq-14-matrix.md), [evidence/oq-14-networks.json](evidence/oq-14-networks.json), [evidence/oq-14-reachability.csv](evidence/oq-14-reachability.csv)

### OQ-15: Brokers accept only authenticated clients

Functions: FS-12. Phase: security.

Acceptance: On each broker, plain MQTT on 1883, TLS without a client certificate, a certificate from another CA, no login and a wrong password are all refused; a lab certificate with a valid login connects (positive control).

Actual: broker: 0 of 1 as expected; not as expected: broker plain TCP 1883, no login: connected

Result: **FAIL**

Evidence: [evidence/oq-15-mqtt-authentication.csv](evidence/oq-15-mqtt-authentication.csv)

### OQ-16: Each identity can publish and subscribe only its own topics; fabricated data is refused

Functions: FS-12. Phase: security.

Acceptance: Every forbidden publish or subscribe in the case list is refused (PUBACK or SUBACK Not authorized), every allowed one succeeds; a fabricated birth carrying a reactor temperature of 999.25, published with the site bridge's and the historian's credentials, is refused and never stored.

Actual: 0 of 3 publish/subscribe attempts as expected (not as expected: anonymous publish spBv1.0/labpharma-sg01/DBIRTH/edge-adc1/probe: Success; anonymous subscribe #: Granted QoS 1; anonymous publish spBv1.0/labpharma-sg01/DCMD/edge-adc1/x: Success); fabricated conjugation/cr-101/tic-101/pv = 999.25 stored 1 times

Result: **FAIL**

Evidence: [evidence/oq-16-mqtt-authorization.csv](evidence/oq-16-mqtt-authorization.csv)

### OQ-17: The DCS accepts only the edge, encrypted, and nobody can write to it

Functions: FS-13. Phase: security.

Acceptance: Security mode None, anonymous login, a wrong password and an impostor certificate (same CA and application URI as the edge, not pinned) are refused; the edge's certificate with its password opens a session (positive control), in which writing a setpoint is refused and the value is unchanged.

Actual: 0 of 1 cases as expected (not as expected: security None, anonymous; write a setpoint: connected); setpoint write refused (BadNotWritable: The access level does not allow writing to the Node.(BadNotWritable)), value 37.0 -> 37.0

Result: **FAIL**

Evidence: [evidence/oq-17-opcua.csv](evidence/oq-17-opcua.csv)

### OQ-18: Only rebirth requests reach the plant from above

Functions: FS-14. Phase: security.

Acceptance: Of three NCMD messages published at the DMZ with the historian's credentials (a reboot command, a rebirth with a setpoint write, a rebirth alone), only the rebirth alone arrives on the edge's command topic at the site broker; publishing a DCMD at the DMZ is refused.

Actual: arrived at the edge's command topic: reboot command, rebirth plus a setpoint write, rebirth only (of: reboot command, rebirth plus a setpoint write, rebirth only); DCMD publish from above ACCEPTED (Success)

Result: **FAIL**

Evidence: [evidence/oq-18-arrived.json](evidence/oq-18-arrived.json), [evidence/oq-18-commands.csv](evidence/oq-18-commands.csv)

## Zone reachability (OQ-14)

Open TCP ports from each container (rows) to each container (columns), on any of its addresses; · none.

| from \ to | dcs-sim | ems-sim | edge | broker | historian | db |
|---|---|---|---|---|---|---|
| dcs-sim | — | 5020 | · | · | · | · |
| ems-sim | 4840 | — | · | · | · | · |
| edge | 4840 | 5020 | — | 1883, 9010 | · | 5432 |
| broker | · | · | · | — | · | 5432 |
| historian | · | · | · | 1883, 9010 | — | 5432 |
| db | · | · | · | 1883, 9010 | · | — |

## Deviations

- OQ-14: 222 connection attempts from 6 containers: 8 open where the zone model says closed (edge -> broker uns:1883; edge -> broker uns:9010; edge -> db uns:5432; broker -> db uns:5432; historian -> broker uns:1883; historian -> broker uns:9010; db -> broker uns:1883; db -> broker uns:9010); 5 of 9 specified flows open (not open: bridge -> dmz-broker:8883; bridge -> site-broker:8883; edge -> site-broker:8883; historian -> dmz-broker:8883); internet reachable from 12 containers
- OQ-15: broker: 0 of 1 as expected; not as expected: broker plain TCP 1883, no login: connected
- OQ-16: 0 of 3 publish/subscribe attempts as expected (not as expected: anonymous publish spBv1.0/labpharma-sg01/DBIRTH/edge-adc1/probe: Success; anonymous subscribe #: Granted QoS 1; anonymous publish spBv1.0/labpharma-sg01/DCMD/edge-adc1/x: Success); fabricated conjugation/cr-101/tic-101/pv = 999.25 stored 1 times
- OQ-17: 0 of 1 cases as expected (not as expected: security None, anonymous; write a setpoint: connected); setpoint write refused (BadNotWritable: The access level does not allow writing to the Node.(BadNotWritable)), value 37.0 -> 37.0
- OQ-18: arrived at the edge's command topic: reboot command, rebirth plus a setpoint write, rebirth only (of: reboot command, rebirth plus a setpoint write, rebirth only); DCMD publish from above ACCEPTED (Success)

## Timeline

| UTC | Event |
|---|---|
| 2026-12-24T11:55:55.870Z | stack at part3 started |
| 2026-12-24T11:56:22.458Z | security tests: start |
| 2026-12-24T11:57:10.860Z | security tests: end |
