# Zones, conduits and security (Part 4)

Part 4 of pharma-uns-lab puts the interface from Parts 1 to 3 into zones, adds logins and
encryption, and adds tests of what each part can and cannot reach to the validation package. It
follows the shape of IEC 62443-3-2: describe the system under consideration, split it into zones
and conduits, assess the risk of each, and write down the requirements that come out. **No security
level is claimed or assessed.** A site would do this with its OT security team, against its own
threat model, and an assessor would check the result. Nothing here was reviewed by anyone. Write-up:
[Four zones and a bridge](https://dzulfikar.com/articles/pharma-uns-lab-zones/).

## The system under consideration

```
 control zone              site operations zone                DMZ                  enterprise zone
 ┌──────────────────┐      ┌─────────────────────────────┐     ┌──────────────┐     ┌──────────────────────────┐
 │ DCS     (OPC UA) │◄─C1──┤ edge ──► site broker ◄── bridge ├─C2─►│ DMZ broker   │◄─C3─┤ historian ──► TimescaleDB │
 │ meters  (Modbus) │      │          (HiveMQ CE)              │     │ (HiveMQ CE)  │     │                          │
 └──────────────────┘      └─────────────────────────────┘     └──────────────┘     └──────────────────────────┘
```

Each zone is an internal Docker network: no route out of the host, no route to the other networks.
A container on two networks is the conduit between them. Arrows point the way connections are
opened. Every connection across a boundary is opened from the plant side towards the DMZ, or from
the enterprise towards the DMZ. The DMZ opens nothing, and nothing opens a connection into the
control or site operations zone. No port is published on the host; the test tools use `docker exec`.

| Conduit | From | To | Protocol | Protection |
|---|---|---|---|---|
| C1 | edge | DCS, port 4840 | OPC UA | Basic256Sha256 SignAndEncrypt; both application certificates pinned; username login; read-only user |
| C1 | edge | meters, port 5020 | Modbus TCP | none: Modbus has no security, so it never leaves the control zone |
| C2 | bridge | DMZ broker, port 8883 | MQTT | TLS with a client certificate; login; topic permissions |
| C3 | historian | DMZ broker, port 8883 | MQTT | TLS with a client certificate; login; topic permissions |
| inside site operations | edge, bridge | site broker, port 8883 | MQTT | TLS with a client certificate; login; topic permissions |
| inside enterprise | historian | database, port 5432 | PostgreSQL | password (SCRAM); least-privilege role (Part 3) |

**Why a broker in the DMZ.** With a broker on each side of the boundary, the enterprise never opens
a connection into the site and the site never accepts one. The bridge, which runs on the site
side, pushes data out. The only thing that comes back down is what the bridge chooses to forward:
the historian's online state and rebirth requests.

**Where the historian sits.** Many pharma sites keep the GMP historian at level 3 and replicate it
to level 4. Here it is in the enterprise zone, so the GMP data path crosses the DMZ, which is the
part being tested. Either choice is defensible, but it decides which zone holds the record, and so
which zone's controls the validation depends on.

**Docker networks are not firewalls.** Docker's isolation between networks does what separate
VLANs with a deny-all firewall would do for these flows, and OQ-14 checks that it does. It has no
rule set per conduit, no logging, and no protocol inspection. A container with a leg in two
networks stands in for the firewall rule that would allow its one flow. In a real plant, a host in
two zones is exactly what conduits are meant to avoid.

## What the bridge has to get right

A second broker adds a hop, and the Part 2 guarantee (nothing is acknowledged that the next hop
does not have) has to survive it:

- **Custody, hop by hop.** The bridge acknowledges a message to the site broker only after the DMZ
  broker has acknowledged it. If the DMZ link drops, it resends everything the DMZ broker had not
  acknowledged. Duplicates are possible, and the historian drops exact copies (Part 3).
- **The host state crosses the boundary.** The edge publishes only while the historian's Sparkplug
  STATE says it is online, but the historian's STATE lives on the DMZ broker. The bridge publishes it
  to the site broker, and as online only while its own DMZ link is up. Without that, a DMZ outage
  would leave the edge publishing into the site broker, whose queue for the bridge holds 20,000
  messages, which is a little over two minutes at 50 units (150 messages a second). After that the broker would drop messages it had
  already acknowledged to the edge. With it, the edge keeps the data in its journal.
- **Commands are filtered.** The bridge passes down only NCMD messages whose every metric is
  `Node Control/Rebirth` = true, and never subscribes to device commands (DCMD). The broker
  permissions say the same thing a second time.

## Identities and permissions

| Identity | Broker | May publish | May subscribe |
|---|---|---|---|
| edge | site | its own node's NBIRTH, NDEATH, NDATA, DBIRTH, DDEATH, DDATA (not retained) | its own NCMD; the historian's STATE |
| bridge | site | the historian's STATE (retained); NCMD | every node's data topics |
| bridge | DMZ | every node's data topics (not retained) | NCMD; the historian's STATE |
| historian | DMZ | its own STATE (retained); NCMD | the Sparkplug group |
| edge | DCS (OPC UA) | nothing (no Write, Call or HistoryUpdate) | read, browse, subscribe |

Nobody has a superuser login on either broker. Passwords are stored as salted PBKDF2 hashes, with
210,000 iterations, in the brokers' `credentials.xml`. `tools/pki.sh` generates every certificate,
key and password per installation into `pki/` and `secrets/`, which git ignores. Each container
gets only its own.

## IEC 62443-3-3 requirements touched

The table lists where the lab implements or tests something against a system requirement (SR). It
is not a compliance claim, and a requirement left out of the table is not covered.

| SR | Requirement | In the lab | Test |
|---|---|---|---|
| 1.2 | Software process and device identification and authentication | client certificates and a login per identity on MQTT; application certificate and login on OPC UA | OQ-15, OQ-17 |
| 1.5 | Authenticator management | generated per installation, hashed on the brokers, not in git; no rotation | IQ-05 |
| 1.8 | Public key infrastructure certificates | a lab CA; no revocation list | (residual) |
| 2.1 | Authorization enforcement | topic permissions per identity; a read-only OPC UA user; the bridge's command filter | OQ-16, OQ-17, OQ-18 |
| 3.1 | Communication integrity | TLS; OPC UA signing | OQ-15, OQ-17 |
| 3.3 | Security functionality verification | the automated security tests, run on every change | OQ-14 to OQ-18 |
| 4.1 | Information confidentiality | TLS; OPC UA encryption; Modbus only inside the control zone | OQ-14, OQ-15 |
| 5.1 | Network segmentation | four zones | OQ-14 |
| 5.2 | Zone boundary protection | deny by default; only the conduits are open, opened towards the DMZ | OQ-14 |
| 7.7 | Least functionality | broker JMX off, no plain-TCP listener, no host ports | IQ-05, OQ-14 |

## What this does not cover

- **People.** There are no human users, no engineering workstation, no remote access and no HMI.
  Those are where most real access control lives.
- **Monitoring.** The brokers and the DCS simulator log refused logins and requests, but nothing
  collects, protects or alerts on those logs (SR 2.8, SR 6.1, SR 6.2).
- **The life of a credential.** Nothing is rotated or revoked. Certificates are not bound to
  usernames: any certificate from the lab CA, with a valid password, connects. A stolen key and
  password are accepted until someone notices (R-18).
- **Supply chain and patching.** Images are pinned by tag, not by digest. IQ checks versions, but
  nothing checks for vulnerabilities.
- **Denial of service** (SR 7.1) and resource limits.
- **Modbus.** It has no authentication. Any device in the control zone can read or write the
  meters. The zone is the only protection.
