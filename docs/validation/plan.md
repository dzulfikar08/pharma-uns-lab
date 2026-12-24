# Validation plan: DCS-to-historian interface

Part 3 of pharma-uns-lab, extended in Part 4 with zones, logins and encryption (see
[security.md](security.md)). This is a lab exercise in the shape of a validation package for the
interface built in Parts 1 and 2. Nobody reviewed or approved it. One person wrote the plan, the
spec and the tests, and ran them. A site would have the system owner, the process owner and QA
review and sign each document before the tests are executed, and a second person would review the
executed record.

## What is being validated

The path from the control system to the historian's database:

```
DCS (OPC UA) ─┐
              ├─ edge gateway ── site broker ── bridge ── DMZ broker ── historian writer ── TimescaleDB
meters (Modbus)┘   + SQLite journal  (HiveMQ CE)            (HiveMQ CE)
```

Since Part 4 the path runs through four zones (control, site operations, DMZ, enterprise), with TLS
and a login on every MQTT connection and encrypted OPC UA ([security.md](security.md)).

In scope:

- the edge gateway: mapping to the ISA-95 namespace, timestamps and quality, the journal, resending
  after an outage;
- both brokers as configured for the lab, including their logins and topic permissions;
- the bridge between them: acknowledging hop by hop, carrying the historian's state down, letting
  only rebirth requests through;
- the zones and conduits, and the TLS and OPC UA security settings;
- the historian writer: commit before acknowledging, one row per tag and source time, the database
  role it writes with;
- the schema those three rely on.

Out of scope, and why:

- **The DCS and the meters.** Here they are simulators, which serve as test tools. A real DCS is
  validated on its own, usually as a configured product (GAMP 5 category 4).
- **Anything that reads the historian:** reports, trends, batch review screens. These would be
  validated where they are used.
- **Security beyond the interface:** people and their access, engineering workstations, remote access,
  monitoring and alerting, patching, certificate rotation and revocation. [security.md](security.md)
  lists what Part 4 covers and what it leaves out.
- **Operating procedures:** backup and restore, archiving, time synchronisation of the edge, change
  control, periodic review, user access. A site would cover these in its procedures. The lab has no
  such procedures, and no user interface whose access would need managing.
- **Performance qualification.** PQ means running on the real plant, with real load, over time.
  Parts 1 and 2 measured capacity on one laptop; that is not PQ.

## GxP assessment

The plan assumes the historian's records are used in batch record review and in deviation
investigations. That makes them GxP records, so data-integrity expectations apply: 21 CFR Part 11
and EU GMP Annex 11 for electronic records, and ALCOA+ as the working checklist.

| ALCOA+ | What it means here | Where it is covered |
|---|---|---|
| Attributable | Each record names its source: the tag's ISA-95 path. The data is machine-generated, so there is no person to attribute it to. Since Part 4, only the authenticated edge identity can publish a node's data. | FS-01, FS-12, OQ-01, OQ-16 |
| Legible | Values are stored as numbers or text with their quality, and can be read with SQL. | schema |
| Contemporaneous | The record carries the time the source produced it, not the time it arrived. | FS-02, OQ-02, OQ-10 |
| Original | The first copy that arrives is kept, and later copies are dropped. The interface cannot alter a stored row. | FS-07, FS-08, OQ-07, OQ-08 |
| Accurate | The value, time and quality are equal to what the source produced. | OQ-02, OQ-11 |
| Complete | Nothing is lost through the outages in the requirements. Loss that the design cannot prevent is stated. | OQ-04, OQ-05, OQ-06, OQ-09, OQ-11 |
| Consistent | Values are stored in sequence, each once. | OQ-07 |
| Enduring | The data sits in PostgreSQL. Backup and retention belong to procedures. | out of scope |
| Available | The data can be read with SQL at any time. | out of scope |

**No audit trail.** Part 11 expects audit trails for record changes (11.10(e)). This interface has
no function that changes a record, and OQ-08 shows that its database role cannot change one. Only
the database owner can, and a site would control that account by procedure. The role can still
*insert* a row that never came from the DCS. Since Part 4, the brokers accept data only from
authenticated identities with permission for those topics (OQ-16), which narrows who could cause that
to someone holding the edge's or the bridge's key and password (R-18).

## GAMP 5 categories

| Component | Category | Reasoning |
|---|---|---|
| Edge gateway | 5, custom | Written for this lab. `config/uns.yaml` configures it, but the code itself is bespoke, so it gets the full life cycle: requirements, specification, risk-based testing. |
| Historian writer | 5, custom | Same reasoning. |
| Bridge | 5, custom | Same reasoning (Part 4). |
| HiveMQ CE | 1, infrastructure | A message broker, used as delivered with a configuration file, as the site and the DMZ broker. The configuration is under version control, and IQ checks both the version and the configuration. Its behaviour that matters here is tested through the interface (OQ-05, and R-02's finding from Part 2). |
| HiveMQ file RBAC extension | 1, infrastructure | Security software, used as delivered. What matters is its configuration (the logins and topic permissions, generated per installation), which OQ-15 and OQ-16 test directly. |
| TimescaleDB on PostgreSQL | 1, infrastructure | A database engine. IQ checks the version and the schema. |
| SQLite, bundled in the edge | 1, infrastructure | An embedded database engine. It is exercised through FS-03. |
| DCS and meter simulators | not part of the system | Test tools. The reference log the DCS simulator writes is what OQ-02, OQ-10 and OQ-11 compare against. |

## Approach

The approach is risk-based, following GAMP 5 (second edition).

1. **Requirements and functions.** The user requirements (URS) say what the process owner needs.
   The functional specification (FS) says how the interface meets each one.
2. **Risk assessment.** Each function gets a risk assessment with the GAMP 5 two-step method: a
   risk class from severity and probability, then a priority from class and detectability. High
   priority gets scripted tests with recorded evidence. Every risk here came out high or medium,
   so every function has a scripted test.
3. **Test scripts.** Each test has its acceptance criteria written down before execution.
4. **Execution.** One automated run, `tools/oq.py`, does the installation checks (IQ) and the
   operational tests (OQ) on a fresh stack. It records the actual results against the criteria and
   writes the evidence.
5. **Traceability.** A matrix from requirement to test, with the run's results, is generated from
   the same spec, so nothing can be in the matrix that is not in the spec, or the other way round.

All of steps 1 to 3 live in one file, [validation/spec.yaml](../../validation/spec.yaml), rendered
to [spec.md](spec.md).

Why automated: the edge, broker and historian are code and configuration under version control,
so the same run can be repeated after every change. That is cheaper than re-executing paper
scripts, and the evidence it records is the measurement itself, not a tester's screenshot.

### Making the tests able to fail

A test that cannot fail proves nothing. Two things check that these can:

- **Negative control.** The same run, with the Part 1 edge (no journal) in place of the current
  one, must fail the outage tests:

  ```
  EDGE_IMAGE=pharma-uns-lab-edge:part1 uv run tools/oq.py --phases baseline,cut
  ```

  For the security tests (Part 4), the same probes run against the Part 3 stack, which has two flat
  networks, plain MQTT and no logins, and must fail:

  ```
  uv run tools/oq.py --security-negative part3
  ```

- **Positive controls.** Each security test that expects a refusal also makes the allowed attempt
  (a valid login, a permitted subscription, a rebirth request), so a test cannot pass just because
  nothing works.

- **Independent reference.** The DCS simulator logs every value it writes for five reference
  units. Every check of accuracy compares the historian against that log, not against the edge's
  own records.

## Deliverables

| Document | File |
|---|---|
| Validation plan | this file |
| User requirements, functional spec, risk assessment, test scripts | [validation/spec.yaml](../../validation/spec.yaml), rendered as [spec.md](spec.md) |
| Test runner | [tools/oq.py](../../tools/oq.py) |
| Executed record with evidence | `runs/<run id>/`: report.md, trace.md, evidence/, manifest.sha256 |
| Traceability matrix with results | `runs/<run id>/trace.md` |
| Validation summary | [summary.md](summary.md) |

## Execution rules

- **Which runs count.** A record run is built from a clean working tree at a commit. A run from a
  dirty tree, or a `--quick` run with shortened phases, is marked "not for record".
- **Failures.** A failed test is a deviation. It is investigated, the cause is fixed and committed,
  and the whole run is repeated. Single tests are not re-run on their own for the record.
- **Integrity of the record.** Each run directory carries a SHA-256 manifest of its files, and the
  run is committed to git. That makes later changes visible. It is not an electronic signature.

## Acceptance

The interface is accepted for its intended use when a record run passes every test, and the
residual risks in the summary are accepted by whoever owns the process. In this lab, that is a
statement of what would be needed, not something that has happened.
