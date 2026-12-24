#!/usr/bin/env bash
# Written for the Part 1 to 3 stack (two networks, plain MQTT, JSON or Sparkplug). The Part 4 stack has
# zones, TLS and logins and carries Sparkplug only: run this from the part3 tag (git checkout part3).
# The part 2 runs: `tools/part2-matrix.sh steady`, then `a` and `b` (faults, 200 units). Each line is one tools/faults.sh run.
cd "$(dirname "$0")/.."
P1=pharma-uns-lab-edge:part1
run() { env "$@" UNITS=${UNITS:-200} tools/faults.sh 2>&1 | grep '^\[' || echo "FAILED: $*"; }
case ${1:-a} in
steady)
  # Journal overhead with no faults, at 500 units.
  for f in json sparkplug; do
    UNITS=500 run SCENARIO=steady FORMAT=$f EDGE_IMAGE=$P1
    UNITS=500 run SCENARIO=steady FORMAT=$f
    UNITS=500 run SCENARIO=steady FORMAT=$f STORE_SYNC=FULL
  done ;;
a)
  for f in json sparkplug; do
    run SCENARIO=cut FORMAT=$f
    run SCENARIO=cut FORMAT=$f EDGE_IMAGE=$P1
  done ;;
b)
  for f in json sparkplug; do
    run SCENARIO=broker FORMAT=$f
    run SCENARIO=broker FORMAT=$f EDGE_IMAGE=$P1
    run SCENARIO=historian FORMAT=$f
    run SCENARIO=edgekill FORMAT=$f
    run SCENARIO=clock FORMAT=$f
  done
  run SCENARIO=historian FORMAT=sparkplug EDGE_IMAGE=$P1
  for f in json sparkplug; do
    run SCENARIO=cut OUTAGE_S=120 FORMAT=$f BACKFILL=in-order
    run SCENARIO=cut OUTAGE_S=120 FORMAT=$f
    run SCENARIO=cut OUTAGE_S=60 FORMAT=$f BACKFILL_RATE=0
  done ;;
c)
  # A safe backlog rate for JSON over a 10-minute cut; in-order vs live-first with the delay of
  # everything created after the reconnect.
  run SCENARIO=cut FORMAT=json BACKFILL_RATE=5000
  run SCENARIO=cut FORMAT=json BACKFILL_RATE=2500
  for f in json sparkplug; do
    run SCENARIO=cut OUTAGE_S=120 FORMAT=$f BACKFILL=in-order
    run SCENARIO=cut OUTAGE_S=120 FORMAT=$f
  done ;;
esac
