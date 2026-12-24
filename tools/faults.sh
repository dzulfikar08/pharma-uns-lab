#!/usr/bin/env bash
# Written for the Part 1 to 3 stack (two networks, plain MQTT, JSON or Sparkplug). The Part 4 stack has
# zones, TLS and logins and carries Sparkplug only: run this from the part3 tag (git checkout part3).
# Part 2 measurements: what reaches the historian through an outage.
#
#   SCENARIO=cut FORMAT=sparkplug UNITS=500 tools/faults.sh
#
# SCENARIO
#   cut        the edge's uplink (uns network) is cut for OUTAGE_S seconds (default 600), no FIN/RST
#   broker     the broker is restarted
#   historian  the historian is killed for OUTAGE_S seconds (default 300)
#   edgekill   uplink cut for OUTAGE_S (default 300); halfway through, the edge is killed and
#              started again 30 s later, still cut off
#   clock      no outage: the edge's clock runs CLOCK_OFFSET (default +5s) ahead (libfaketime)
#   steady     no outage (overhead of the journal)
# EDGE_IMAGE   pharma-uns-lab-edge (this code) or pharma-uns-lab-edge:part1 (no store-and-forward)
#
# Each run starts from scratch (fresh broker, database and journal), settles WARMUP seconds, injects
# the fault, waits for the edge to report its backlog delivered (or RECOVER_S for the part 1 edge),
# then TAIL seconds more. Measured over the whole run, from the database, the edge's journal and
# the watchdog counter every reactor unit increments once a second:
#   watchdog_missing   counter values that never reached the historian: data lost end to end
#   journal_missing    rows in the edge's journal that are not in the historian (this edge only)
#   duplicates         rows dropped because the same value at that source time was already stored, by how they came
# Results append to docs/results/part2.csv.
set -euo pipefail
cd "$(dirname "$0")/.."

SCENARIO=${SCENARIO:?cut, broker, historian, edgekill, clock or steady}
FORMAT=${FORMAT:-sparkplug}
UNITS=${UNITS:-50}
EDGE_IMAGE=${EDGE_IMAGE:-pharma-uns-lab-edge}
BACKFILL=${BACKFILL:-live-first}
STORE_SYNC=${STORE_SYNC:-NORMAL}
BACKFILL_RATE=${BACKFILL_RATE:-10000}
WARMUP=${WARMUP:-60}
TAIL=${TAIL:-30}
RECOVER_S=${RECOVER_S:-900}
CLOCK_OFFSET=${CLOCK_OFFSET:-+5s}
case $SCENARIO in
  cut) OUTAGE_S=${OUTAGE_S:-600} ;;
  historian|edgekill) OUTAGE_S=${OUTAGE_S:-300} ;;
  steady|clock) OUTAGE_S=${OUTAGE_S:-120} ;;
  *) OUTAGE_S=${OUTAGE_S:-0} ;;
esac
export FORMAT UNITS EDGE_IMAGE BACKFILL STORE_SYNC BACKFILL_RATE
edition=$([ "$EDGE_IMAGE" = pharma-uns-lab-edge ] && echo part2 || echo part1)

OUT=docs/results/part2.csv
mkdir -p docs/results
[ -f "$OUT" ] || echo "run_at,scenario,edge,format,units,backfill,backfill_rate,store_sync,outage_s,tags,rows,watchdog_expected,watchdog_missing,journal_rows,journal_missing,journal_undelivered,historian_extra,dup_live,dup_backfill,dup_birth,backfill_rows,out_of_order,seq_gaps,seq_lost,rebirths,edge_backfill_ms,last_outage_row_s,live_p50_ms,live_p99_ms,live_max_ms,recovery_live_p50_ms,recovery_live_p99_ms,recovery_live_max_ms,meter_lag_p50_ms,edge_lag_p50_ms,edge_cpu_pct,historian_cpu_pct,db_cpu_pct,recovery_all_p50_ms,recovery_all_p99_ms,recovery_all_max_ms" > "$OUT"

now() { python3 -c 'import datetime;print(datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3]+"Z")'; }
psql() { docker compose exec -T db psql -U postgres -d historian -At -F, "$@"; }
edge=pharma-uns-lab-edge-1
net=pharma-uns-lab_uns
log() { echo "[$(date +%T)] $*"; }

log "== $SCENARIO: $edition edge, $FORMAT, $UNITS units, outage ${OUTAGE_S}s"
docker compose down -v >/dev/null 2>&1 || true
if [ "$SCENARIO" = clock ]; then
  export FAKETIME=$CLOCK_OFFSET EDGE_PRELOAD=/usr/local/lib/libfaketime.so.1
fi
docker compose up -d >/dev/null 2>&1
sleep "$WARMUP"
t_start=$(psql -c "select to_char(min(source_time) at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') from samples")
stats=$(mktemp)
( while true; do docker stats --no-stream --format '{{.Name}}\t{{.CPUPerc}}' >> "$stats" 2>/dev/null; sleep 5; done ) &
statpid=$!
trap 'kill $statpid 2>/dev/null || true' EXIT

t_fault=$(now)
case $SCENARIO in
  cut)
    log "cutting the uplink"; docker network disconnect "$net" "$edge"
    sleep "$OUTAGE_S"
    log "restoring the uplink"; docker network connect "$net" "$edge" ;;
  broker)
    log "restarting the broker"; docker compose restart broker >/dev/null 2>&1 ;;
  historian)
    log "killing the historian"; docker compose kill historian >/dev/null 2>&1
    sleep "$OUTAGE_S"
    log "starting the historian"; docker compose start historian >/dev/null 2>&1 ;;
  edgekill)
    log "cutting the uplink"; docker network disconnect "$net" "$edge"
    sleep $((OUTAGE_S / 2))
    log "killing the edge"; docker compose kill edge >/dev/null 2>&1
    sleep 30
    log "starting the edge (still cut off)"; docker compose start edge >/dev/null 2>&1
    sleep $((OUTAGE_S / 2 - 30))
    log "restoring the uplink"; docker network connect "$net" "$edge" ;;
  steady|clock)
    sleep "$OUTAGE_S" ;;
esac
t_restore=$(now)

# Recovery: this edge logs "backfill done" (or "publishing undelivered=0") after it reconnects.
edge_bf_ms=""
if [ "$edition" = part2 ] && [ "$SCENARIO" != steady ] && [ "$SCENARIO" != clock ]; then
  end=$((SECONDS + RECOVER_S))
  while [ $SECONDS -lt $end ]; do
    l=$(docker compose logs edge --since "$t_restore" --no-log-prefix 2>/dev/null | sed 's/\x1b\[[0-9;]*m//g')
    if echo "$l" | grep -q "backfill done"; then
      edge_bf_ms=$(echo "$l" | grep "backfill done" | tail -1 | grep -o 'ms=[0-9]*' | cut -d= -f2); break
    fi
    if echo "$l" | grep -q "publishing undelivered=0"; then edge_bf_ms=0; break; fi
    sleep 5
  done
  log "edge backlog delivered: ${edge_bf_ms:-not within ${RECOVER_S}s} ms"
  if [ -z "$edge_bf_ms" ]; then
    mkdir -p docs/results/logs
    f=docs/results/logs/$(date -u +%Y%m%dT%H%M%SZ)-$SCENARIO-$FORMAT-edge.log
    docker compose logs edge --no-log-prefix 2>/dev/null | sed 's/\x1b\[[0-9;]*m//g' | grep -v "lookup address" > "$f"
    log "edge log saved to $f"
  fi
elif [ "$edition" = part1 ] && [ "$SCENARIO" != steady ] && [ "$SCENARIO" != clock ]; then
  # No backlog report: wait until the historian has gone 30 s without receiving outage-era data.
  end=$((SECONDS + RECOVER_S)); quiet=0
  while [ $SECONDS -lt $end ] && [ $quiet -lt 6 ]; do
    n=$(psql -c "select count(*) from samples where source_time < '$t_restore' and ingest_time > now() - interval '5 seconds'")
    if [ "$n" = 0 ]; then quiet=$((quiet + 1)); else quiet=0; fi
    sleep 5
  done
fi
sleep "$TAIL"
t_end=$(now)
kill $statpid 2>/dev/null || true

# Reconcile the edge's journal against the historian (this edge only). Window: source time from the
# first stored sample to 20 s before the end, so nothing still in flight counts as missing.
jrows=""; jmiss=""; jund=""; extra=""
if [ "$edition" = part2 ]; then
  docker compose stop -t 2 edge >/dev/null 2>&1
  tmp=$(mktemp -d)
  docker cp "$edge:/data/." "$tmp/" >/dev/null
  lo=$(python3 -c "import datetime as d;print(int(d.datetime.fromisoformat('$t_start'.replace('Z','+00:00')).timestamp()*1000))")
  hi=$(python3 -c "import datetime as d;print(int(d.datetime.fromisoformat('$t_end'.replace('Z','+00:00')).timestamp()*1000)-20000)")
  sqlite3 -csv "$tmp/journal.db" "select t.path, j.source_ms, j.acked from journal j join tags t on t.id = j.tag where j.source_ms between $lo and $hi" > "$tmp/j.csv"
  docker compose cp "$tmp/j.csv" db:/tmp/j.csv >/dev/null
  psql -c "drop table if exists journal_export; create table journal_export (tag text, source_ms bigint, acked int, ts timestamptz);" >/dev/null
  psql -c "copy journal_export (tag, source_ms, acked) from '/tmp/j.csv' csv" >/dev/null
  psql -c "update journal_export set ts = 'epoch'::timestamptz + source_ms * interval '1 millisecond'; create index on journal_export (tag, ts); analyze journal_export;" >/dev/null
  IFS=, read -r jrows jmiss jund extra <<< "$(psql -c "
    select (select count(*) from journal_export),
           (select count(*) from journal_export j where not exists (select 1 from samples s where s.tag = j.tag and s.source_time = j.ts)),
           (select count(*) from journal_export where acked = 0),
           (select count(*) from samples s where s.source_time between to_timestamp($lo / 1000.0) and to_timestamp($hi / 1000.0)
              and not exists (select 1 from journal_export j where j.tag = s.tag and j.ts = s.source_time))")"
  rm -rf "$tmp"
fi

row=$(psql -c "
  with wd as (
    select tag, value::bigint v from samples
    where tag like '%/watchdog' and source_time >= '$t_start' and source_time < '$t_end'::timestamptz - interval '20 seconds'
  ), wdt as (
    select tag, max(v) - min(v) + 1 expected, count(distinct v) got from wd group by tag
  ), st as (
    select sum(dup_live) dl, sum(dup_backfill) db, sum(dup_birth) dbi, sum(stored_backfill) bf, sum(out_of_order) oo,
           sum(seq_gaps) g, sum(seq_lost) gl, sum(rebirth_requests) rb from ingest_stats
  ), live as (
    select extract(epoch from (recv_time - source_time)) * 1000 ms, source_time from samples
    where via = 'live' and tag not like 'utilities/%'
  ), rec as (
    -- Everything the DCS produced in the 120 s after the link came back, however it arrived
    -- (in-order mode sends it as backlog).
    select extract(epoch from (recv_time - source_time)) * 1000 ms from samples
    where via <> 'birth' and tag not like 'utilities/%'
      and source_time between '$t_restore' and '$t_restore'::timestamptz + interval '120 seconds'
  )
  select (select count(distinct tag) from samples), (select count(*) from samples),
         (select sum(expected) from wdt), (select sum(expected - got) from wdt),
         st.dl, st.db, st.dbi, st.bf, st.oo, st.g, st.gl, st.rb,
         (select round(extract(epoch from max(ingest_time) - '$t_restore'::timestamptz)::numeric, 1) from samples
            where source_time between '$t_fault' and '$t_restore'),
         (select round(percentile_cont(0.5) within group (order by ms)::numeric) from live where source_time between '$t_fault'::timestamptz - interval '30 seconds' and '$t_fault'),
         (select round(percentile_cont(0.99) within group (order by ms)::numeric) from live where source_time between '$t_fault'::timestamptz - interval '30 seconds' and '$t_fault'),
         (select round(max(ms)::numeric) from live where source_time between '$t_fault'::timestamptz - interval '30 seconds' and '$t_fault'),
         (select round(percentile_cont(0.5) within group (order by ms)::numeric) from live where source_time between '$t_restore' and '$t_restore'::timestamptz + interval '120 seconds'),
         (select round(percentile_cont(0.99) within group (order by ms)::numeric) from live where source_time between '$t_restore' and '$t_restore'::timestamptz + interval '120 seconds'),
         (select round(max(ms)::numeric) from live where source_time between '$t_restore' and '$t_restore'::timestamptz + interval '120 seconds'),
         (select round(percentile_cont(0.5) within group (order by extract(epoch from (recv_time - source_time)) * 1000)::numeric) from samples where tag like 'utilities/%' and via = 'live'),
         (select percentile_cont(0.5) within group (order by edge_lag_p50_ms) from ingest_stats where edge_lag_p50_ms is not null),
         (select round(percentile_cont(0.5) within group (order by ms)::numeric) from rec),
         (select round(percentile_cont(0.99) within group (order by ms)::numeric) from rec),
         (select round(max(ms)::numeric) from rec)
  from st")
IFS=, read -r tags rows wexp wmiss dl db dbi bf oo g gl rb last lp50 lp99 lmax rp50 rp99 rmax mlag elag ap50 ap99 amax <<< "$row"
cpu() { awk -F'\t' -v pat="$1" '$1 ~ pat { gsub("%","",$2); s+=$2; n++ } END { if (n) printf "%.1f", s/n }' "$stats"; }
line="$(date -u +%FT%TZ),$SCENARIO,$edition,$FORMAT,$UNITS,$BACKFILL,$BACKFILL_RATE,$STORE_SYNC,$OUTAGE_S,$tags,$rows,$wexp,$wmiss,$jrows,$jmiss,$jund,$extra,$dl,$db,$dbi,$bf,$oo,$g,$gl,$rb,$edge_bf_ms,$last,$lp50,$lp99,$lmax,$rp50,$rp99,$rmax,$mlag,$elag,$(cpu edge),$(cpu historian),$(cpu 'db-1'),$ap50,$ap99,$amax"
rm -f "$stats"
echo "$line" >> "$OUT"
log "$line"
