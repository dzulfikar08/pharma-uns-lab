#!/bin/bash
# Sets the historian role's password from the generated secret (tools/pki.sh) at first start.
set -euo pipefail
pw=$(cat /run/secrets/pg-historian)
psql -v ON_ERROR_STOP=1 -X -q -U postgres -d historian -v pw="$pw" <<'SQL'
alter role historian_writer password :'pw';
SQL
