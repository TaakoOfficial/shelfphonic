#!/bin/sh
# Follows the guide's move from SQLite to PostgreSQL with the Compose files, on a built image:
# sh scripts/smoke_postgres.sh IMAGE
set -eu
cd "$(dirname "$0")/.."

export SHELFPHONIC_PORT="${SHELFPHONIC_PORT:-14286}"
export POSTGRES_PASSWORD=onlyForThisSmokeTest
url="http://127.0.0.1:$SHELFPHONIC_PORT/api/v1"
account='{"username":"admin","password":"correct horse battery","token_delivery":"body"}'

# The image under test, and a volume in place of a folder of books on this computer.
override=.smoke-postgres.yml
cat > "$override" <<END
services:
  shelfphonic:
    image: $1
    volumes:
      - books:/books:ro
volumes:
  books:
END

sqlite() { docker compose -p shelfphonic-smoke -f docker-compose.yml -f "$override" "$@"; }
postgres() {
    docker compose -p shelfphonic-smoke -f docker-compose.yml -f "$override" -f docker-compose.postgres.yml "$@"
}
send() {
    curl --fail --silent --show-error --header 'content-type: application/json' --data "$2" "$url$1" >/dev/null
}
finish() {
    status=$?
    [ "$status" = 0 ] || postgres logs --tail 50 || true
    postgres down --volumes >/dev/null 2>&1 || true
    rm -f "$override"
}
trap finish EXIT

sqlite up --detach --no-build --wait
send /setup '{"username":"admin","password":"correct horse battery"}'
sqlite exec -T shelfphonic shelfphonic backup /data/move.db
sqlite stop
echo "ok: backed up from SQLite"

postgres run --rm --no-TTY shelfphonic restore /data/move.db
postgres up --detach --no-build --wait
send /auth/login "$account"
names=$(postgres exec -T postgres psql -U shelfphonic -d shelfphonic -tAc 'SELECT username FROM users')
[ "$names" = admin ]
echo "ok: restored into PostgreSQL, and the same account signs in"

postgres exec -T shelfphonic shelfphonic check
postgres exec -T shelfphonic shelfphonic backup /data/back.db
postgres stop
sqlite run --rm --no-TTY shelfphonic restore /data/back.db
sqlite up --detach --no-build --wait
send /auth/login "$account"
echo "ok: moved back to SQLite"
