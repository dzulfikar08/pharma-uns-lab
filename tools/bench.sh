#!/usr/bin/env bash
# Written for the Part 1 to 3 stack (two networks, plain MQTT, JSON or Sparkplug). The Part 4 stack has
# zones, TLS and logins and carries Sparkplug only: run this from the part3 tag (git checkout part3).
# Part 1 measurements: JSON vs Sparkplug B at several plant sizes.
#   tools/bench.sh                    # json and sparkplug, 1, 50 and 500 units
#   FORMATS=json UNITS_LIST="50" tools/bench.sh
# For each run: fresh tables, the whole pipeline restarted with that FORMAT and UNITS, WARMUP
# seconds to settle, then WINDOW seconds measured. Results append to docs/results/part1.csv.
set -euo pipefail
cd "$(dirname "$0")/.."

FORMATS=${FORMATS:-"json sparkplug"}
UNITS_LIST=${UNITS_LIST:-"1 50 500"}
WARMUP=${WARMUP:-20}
WINDOW=${WINDOW:-60}
PUBLISH_MS=${PUBLISH_MS:-250}
MQTT_NODELAY=${MQTT_NODELAY:-1}
export MQTT_NODELAY
OUT=docs/results/part1.csv
mkdir -p docs/results
[ -f "$OUT" ] || echo "run_at,format,units,nodelay,tags,publish_ms,window_s,samples,samples_per_s,changing_pv_samples_per_tag_s,messages_per_s,bytes_per_s,bytes_per_sample,dcs_lat_p50_ms,dcs_lat_p95_ms,dcs_lat_p99_ms,dcs_lat_max_ms,meter_lat_p50_ms,meter_lat_p99_ms,seq_gaps,seq_late,seq_lost,rebirth_requests,not_good,edge_cpu_pct,broker_cpu_pct,historian_cpu_pct,dcs_sim_cpu_pct,dcs_late_slots" > "$OUT"

now() { python3 -c 'import datetime;print(datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3]+"Z")'; }
psql() { docker compose exec -T db psql -U postgres -d historian -At -F, "$@"; }

cpu_avg() { # container name pattern, samples file
  awk -F'\t' -v pat="$1" '$1 ~ pat { gsub("%","",$2); s+=$2; n++ } END { if (n) printf "%.1f", s/n; else print "" }' "$2"
}

docker compose up -d --wait broker db >/dev/null
for fmt in $FORMATS; do
  for units in $UNITS_LIST; do
    echo "== $fmt, $units units"
    docker compose stop edge historian dcs-sim ems-sim >/dev/null 2>&1 || true
    psql -c "truncate samples; truncate ingest_stats;" >/dev/null
    FORMAT=$fmt UNITS=$units PUBLISH_MS=$PUBLISH_MS docker compose up -d --force-recreate dcs-sim ems-sim historian edge >/dev/null
    sleep "$WARMUP"
    t0=$(now)
    stats=$(mktemp)
    end=$((SECONDS + WINDOW))
    while [ $SECONDS -lt $end ]; do
      docker stats --no-stream --format '{{.Name}}\t{{.CPUPerc}}' >> "$stats"
      sleep 2
    done
    t1=$(now)
    sleep 2 # let the last batch land
    late=$(docker compose logs dcs-sim 2>/dev/null | grep -o 'late slots [0-9]*' | tail -3 | awk '{s+=$3} END {print s+0}')
    row=$(psql -c "
      with w as (
        select * from samples where recv_time >= '$t0' and recv_time < '$t1' and source_time >= '$t0'::timestamptz - interval '2 seconds'
      ), lat as (
        select extract(epoch from (recv_time - source_time)) * 1000 as ms from w where tag not like 'utilities/%'
      ), mlat as (
        select percentile_cont(0.50) within group (order by extract(epoch from (recv_time - source_time)) * 1000) p50,
               percentile_cont(0.99) within group (order by extract(epoch from (recv_time - source_time)) * 1000) p99
        from w where tag like 'utilities/%'
      ), pv as (
        select count(*)::float / nullif(count(distinct tag), 0) / $WINDOW as per_tag from w where tag ~ '/(tic|aic|sic)-[0-9]+/pv$'
      ), st as (
        select sum(messages) m, sum(bytes) b, sum(samples) s, sum(seq_gaps) g, sum(seq_late) gl, sum(seq_lost) gx, sum(rebirth_requests) rb from ingest_stats
        where time > '$t0'::timestamptz + interval '10 seconds' and time <= '$t1'::timestamptz + interval '1 second'
      )
      select (select count(distinct tag) from samples),
             (select count(*) from w),
             round((select count(*) from w)::numeric / $WINDOW, 1),
             round((select per_tag from pv)::numeric, 3),
             round((st.m / nullif((select count(*) from ingest_stats where time > '$t0'::timestamptz + interval '10 seconds' and time <= '$t1'::timestamptz + interval '1 second'), 0) / 10.0)::numeric, 1),
             round((st.b / nullif((select count(*) from ingest_stats where time > '$t0'::timestamptz + interval '10 seconds' and time <= '$t1'::timestamptz + interval '1 second'), 0) / 10.0)::numeric, 0),
             round((st.b::numeric / nullif(st.s, 0)), 1),
             round(percentile_cont(0.50) within group (order by ms)::numeric, 0),
             round(percentile_cont(0.95) within group (order by ms)::numeric, 0),
             round(percentile_cont(0.99) within group (order by ms)::numeric, 0),
             round(max(ms)::numeric, 0),
             round((select p50 from mlat)::numeric, 0),
             round((select p99 from mlat)::numeric, 0),
             coalesce(st.g, 0), coalesce(st.gl, 0), coalesce(st.gx, 0), coalesce(st.rb, 0),
             (select count(*) from w where quality < 192)
      from lat, st group by st.m, st.b, st.s, st.g, st.gl, st.gx, st.rb;")
    IFS=, read -r tags samples sps pv mps bps bpsample p50 p95 p99 pmax m50 m99 gaps late lost rebirths notgood <<< "$row"
    edge=$(cpu_avg 'edge' "$stats"); broker=$(cpu_avg 'broker' "$stats"); hist=$(cpu_avg 'historian' "$stats"); dcs=$(cpu_avg 'dcs-sim' "$stats")
    rm -f "$stats"
    line="$(date -u +%FT%TZ),$fmt,$units,$MQTT_NODELAY,$tags,$PUBLISH_MS,$WINDOW,$samples,$sps,$pv,$mps,$bps,$bpsample,$p50,$p95,$p99,$pmax,$m50,$m99,$gaps,$late,$lost,$rebirths,$notgood,$edge,$broker,$hist,$dcs,$late"
    echo "$line" >> "$OUT"
    echo "   samples/s $sps, per PV tag/s $pv, msgs/s $mps, bytes/sample $bpsample, DCS delay p50/p95/p99 $p50/$p95/$p99 ms, meter delay p50/p99 $m50/$m99 ms, seq gaps $gaps (late $late, lost $lost), rebirths $rebirths, CPU edge $edge% broker $broker% historian $hist% dcs-sim $dcs%, late slots $late"
  done
done
docker compose stop edge historian dcs-sim ems-sim >/dev/null
