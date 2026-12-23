-- Historian schema. One row per sample, whichever format it came in.
create extension if not exists timescaledb;

create table samples (
    source_time timestamptz not null,           -- from the DCS (OPC UA SourceTimestamp) or the Modbus poll
    tag         text        not null,           -- path below the area: conjugation/cr-101/tic-101/pv
    value       double precision,               -- numbers and booleans (1/0)
    value_text  text,                           -- batch id, phase, recipe
    quality     smallint    not null,           -- 192 good, 64 uncertain, 0 bad
    fmt         text        not null,           -- 'json' or 'sparkplug'
    recv_time   timestamptz not null,           -- when the historian got the MQTT message
    ingest_time timestamptz not null default now()  -- when its batch was written
);
select create_hypertable('samples', by_range('source_time', interval '1 hour'));
create index on samples (tag, source_time desc);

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
    rebirth_requests bigint not null
);
