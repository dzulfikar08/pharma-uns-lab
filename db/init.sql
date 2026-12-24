-- Historian schema. One row per sample, whichever format it came in.
create extension if not exists timescaledb;

create table samples (
    source_time timestamptz not null,           -- from the DCS (OPC UA SourceTimestamp) or the Modbus poll
    tag         text        not null,           -- path below the area: conjugation/cr-101/tic-101/pv
    value       double precision,               -- numbers and booleans (1/0); null for a Bad value without one
    value_text  text,                           -- batch id, phase, recipe
    quality     smallint    not null,           -- 192 good, 64 uncertain, 0 bad
    fmt         text        not null,           -- 'json' or 'sparkplug'
    recv_time   timestamptz not null,           -- when the historian got the MQTT message
    via         text        not null default 'live', -- live, backfill (stored at the edge during an outage) or birth
    ingest_time timestamptz not null default now(), -- when its batch was written
    seq         bigserial                       -- arrival order: tells apart values with the same source time
);
select create_hypertable('samples', by_range('source_time', interval '1 hour'));
-- A value delivered twice is stored once. Two different values with the same source time (a
-- DCS can change a parameter twice in one scan) are both kept, in arrival order (seq).
create unique index on samples (tag, source_time desc, value, value_text, quality) nulls not distinct;

-- Every 10 s, per format: what came over MQTT and what the Sparkplug checks saw.
create table ingest_stats (
    time             timestamptz not null default now(),
    fmt              text   not null,
    messages         bigint not null,
    bytes            bigint not null,   -- topic + payload
    samples          bigint not null,
    seq_gaps         bigint not null,   -- a message whose seq was not the next one
    seq_late         bigint not null,   -- a skipped seq that arrived within 2 s (reordered)
    seq_lost         bigint not null,   -- a skipped seq that never arrived
    unknown_alias    bigint not null,
    rebirth_requests bigint not null,
    out_of_order     bigint not null default 0,  -- a live value older than one already received for the tag
    backfill         bigint not null default 0,  -- samples flagged historical
    stored_live      bigint not null default 0,  -- rows written, by how they came
    stored_backfill  bigint not null default 0,
    stored_birth     bigint not null default 0,
    dup_live         bigint not null default 0,  -- rows dropped because the same value at the same source time was already stored
    dup_backfill     bigint not null default 0,
    dup_birth        bigint not null default 0,
    edge_lag_p50_ms  bigint                      -- Sparkplug: receive time minus the payload (edge clock) timestamp
);

-- Sparkplug alias state, written with the rows of the message it came from. A restarted historian
-- loads it, so DDATA the broker queued for it while it was down decodes before the next birth.
create table sparkplug_aliases (
    node     text     not null,
    device   text     not null,
    alias    bigint   not null,
    name     text     not null,
    datatype int      not null,
    quality  smallint not null,   -- last quality: live data sends it only when it changes
    primary key (node, device, alias)
);

-- The historian writes as its own role, which can add rows but never change or remove them:
-- samples are INSERT-only (ON CONFLICT DO NOTHING needs no UPDATE); RETURNING needs SELECT.
-- Only the database owner can alter data, which a site would control by procedure (Part 3, OQ-08).
-- Its password is set by 20-password.sh from a generated secret (tools/pki.sh).
create role historian_writer login;
grant select, insert on samples to historian_writer;
grant usage on sequence samples_seq_seq to historian_writer;
grant insert on ingest_stats to historian_writer;
grant select, insert, update on sparkplug_aliases to historian_writer;
