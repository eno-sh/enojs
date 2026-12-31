#!/usr/bin/env bash
# Reproducible, disposable framework smoke tests for an already-built Eno binary.
# Run in Instabox (or another suitable Linux host); this script does not build Eno.
set -uo pipefail

ENO_BIN=${ENO_BIN:-"$(command -v eno 2>/dev/null || true)"}
TEST_ROOT=${TEST_ROOT:-"${TMPDIR:-/tmp}/eno-framework-tests-${USER:-user}"}
KEEP_TEST_PROJECTS=${KEEP_TEST_PROJECTS:-0}

if [[ -z "$ENO_BIN" || ! -x "$ENO_BIN" ]]; then
  echo "Set ENO_BIN to an executable Eno binary (for example ENO_BIN=/data/workspace/eno/target/release/eno)." >&2
  exit 2
fi
mkdir -p "$TEST_ROOT"
RESULTS="$TEST_ROOT/results.tsv"
: > "$RESULTS"

record() {
  printf '%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "${4//$'\n'/ }" | tee -a "$RESULTS"
}

cleanup_project() {
  if [[ "$KEEP_TEST_PROJECTS" != 1 ]]; then rm -rf -- "$1"; fi
}

run_project() {
  local label=$1 spec=$2 dir=$3; shift 3
  local -a create_args=("$@")
  local start status output
  rm -rf -- "$dir"
  start=$SECONDS
  if output=$(cd "$TEST_ROOT" && "$ENO_BIN" create "$spec" "$(basename "$dir")" -- "${create_args[@]}" 2>&1); then
    if [[ -f "$dir/package.json" ]]; then
      record "$label" create pass "$((SECONDS-start))s"
    else
      record "$label" create fail "scaffolder exited 0 but package.json is missing; output: $output"
      cleanup_project "$dir"
      return 1
    fi
  else
    status=$?
    record "$label" create fail "exit=$status: $output"
    cleanup_project "$dir"
    return 1
  fi
  (
    cd "$dir" || exit 1
    start=$SECONDS
    if output=$("$ENO_BIN" install 2>&1); then
      record "$label" install pass "$((SECONDS-start))s"
    else
      status=$?
      record "$label" install fail "exit=$status: $output"
      exit 1
    fi
    if python3 -c 'import json,sys; p=json.load(open("package.json")); sys.exit(0 if p.get("scripts",{}).get("build") else 1)' >/dev/null 2>&1; then
      start=$SECONDS
      if output=$("$ENO_BIN" run build 2>&1); then
        record "$label" build pass "$((SECONDS-start))s"
      else
        status=$?
        record "$label" build fail "exit=$status: $output"
        exit 1
      fi
    else
      record "$label" build skip "no package.json build script"
    fi
  )
  status=$?
  cleanup_project "$dir"
  return "$status"
}

run_express() {
  local dir="$TEST_ROOT/express-4" port start status output server_pid
  port=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()')
  dir="$TEST_ROOT/express-4"
  rm -rf -- "$dir"; mkdir -p "$dir"
  printf '{"name":"eno-express-smoke","version":"1.0.0"}\n' > "$dir/package.json"
  start=$SECONDS
  if output=$(cd "$dir" && "$ENO_BIN" add express@4.21.2 2>&1); then
    record express-4 install pass "$((SECONDS-start))s"
  else
    status=$?
    record express-4 install fail "exit=$status: $output"
    cleanup_project "$dir"
    return 1
  fi
  cat > "$dir/server.js" <<'JS'
const express = require("express");
const app = express();
app.get("/health", (_, res) => res.json({ ok: true, runtime: "eno" }));
app.listen(Number(process.env.PORT), "127.0.0.1", () => console.log("ready"));
JS
  (cd "$dir" && PORT="$port" "$ENO_BIN" run server.js > server.log 2>&1) &
  server_pid=$!
  start=$SECONDS
  local ready=0
  for _ in $(seq 1 20); do
    if curl -fsS --max-time 1 "http://localhost:$port/health" > "$dir/response.json" 2>/dev/null; then ready=1; break; fi
    sleep 1
  done
  kill "$server_pid" 2>/dev/null || true
  wait "$server_pid" 2>/dev/null || true
  if [[ $ready == 1 ]] && grep -q '"ok":true' "$dir/response.json"; then
    record express-4 dev-http pass "$((SECONDS-start))s"
  else
    record express-4 dev-http fail "server did not return expected JSON; log: $(tr '\n' ' ' < "$dir/server.log" 2>/dev/null)"
  fi
  cleanup_project "$dir"
}

run_hono() {
  local dir="$TEST_ROOT/hono" port start status output server_pid ready=0
  port=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()')
  rm -rf -- "$dir"; mkdir -p "$dir"
  printf '{"name":"eno-hono-smoke","version":"1.0.0"}\n' > "$dir/package.json"
  start=$SECONDS
  if output=$(cd "$dir" && "$ENO_BIN" add hono @hono/node-server 2>&1); then
    record hono install pass "$((SECONDS-start))s"
  else
    status=$?
    record hono install fail "exit=$status: $output"
    cleanup_project "$dir"
    return 1
  fi
  cat > "$dir/server.js" <<'JS'
const { Hono } = require("hono");
const { serve } = require("@hono/node-server");
const app = new Hono();
app.get("/health", (c) => c.json({ ok: true, runtime: "eno" }));
serve({ fetch: app.fetch, port: Number(process.env.PORT), hostname: "127.0.0.1" }, () => console.log("ready"));
JS
  (cd "$dir" && PORT="$port" "$ENO_BIN" run server.js > server.log 2>&1) &
  server_pid=$!
  start=$SECONDS
  for _ in $(seq 1 20); do
    if curl -fsS --max-time 1 "http://127.0.0.1:$port/health" > "$dir/response.json" 2>/dev/null; then ready=1; break; fi
    sleep 1
  done
  kill "$server_pid" 2>/dev/null || true
  wait "$server_pid" 2>/dev/null || true
  if [[ $ready == 1 ]] && grep -q '"ok":true' "$dir/response.json"; then
    record hono dev-http pass "$((SECONDS-start))s"
  else
    record hono dev-http fail "server did not return expected JSON; log: $(tr '\n' ' ' < "$dir/server.log" 2>/dev/null)"
  fi
  cleanup_project "$dir"
}

run_fastify() {
  local dir="$TEST_ROOT/fastify" port start status output server_pid ready=0
  port=$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1]);s.close()')
  rm -rf -- "$dir"; mkdir -p "$dir"
  printf '{"name":"eno-fastify-smoke","version":"1.0.0"}\n' > "$dir/package.json"
  start=$SECONDS
  if output=$(cd "$dir" && "$ENO_BIN" add fastify@5.3.3 2>&1); then
    record fastify-5 install pass "$((SECONDS-start))s"
  else
    status=$?
    record fastify-5 install fail "exit=$status: $output"
    cleanup_project "$dir"
    return 1
  fi
  cat > "$dir/server.js" <<'JS'
const Fastify = require("fastify");
const app = Fastify();
app.get("/health", async () => ({ ok: true, runtime: "eno" }));
app.listen({ port: Number(process.env.PORT), host: "127.0.0.1" }).then(() => console.log("ready"));
JS
  (cd "$dir" && PORT="$port" "$ENO_BIN" run server.js > server.log 2>&1) &
  server_pid=$!
  start=$SECONDS
  for _ in $(seq 1 20); do
    if curl -fsS --max-time 1 "http://127.0.0.1:$port/health" > "$dir/response.json" 2>/dev/null; then ready=1; break; fi
    sleep 1
  done
  kill "$server_pid" 2>/dev/null || true
  wait "$server_pid" 2>/dev/null || true
  if [[ $ready == 1 ]] && grep -q '"ok":true' "$dir/response.json"; then
    record fastify-5 dev-http pass "$((SECONDS-start))s"
  else
    record fastify-5 dev-http fail "server did not return expected JSON; log: $(tr '\n' ' ' < "$dir/server.log" 2>/dev/null)"
  fi
  cleanup_project "$dir"
}

printf 'Eno: '; "$ENO_BIN" --version
printf 'Temporary test root: %s\n' "$TEST_ROOT"

if [[ "${TEST_ONLY:-all}" == fastify ]]; then
  run_fastify
else
  run_project vite-current create-vite@latest "$TEST_ROOT/vite-current" --template vanilla || true
  run_project vite-older create-vite@5.5.2 "$TEST_ROOT/vite-older" --template vanilla || true
  run_express || true
  run_hono || true
  run_fastify || true
  # These intentionally preserve scaffold errors as compatibility findings; they do not imply pass.
  run_project astro create-astro@latest "$TEST_ROOT/astro" --yes || true
  run_project expo create-expo-app@latest "$TEST_ROOT/expo-compat" --template blank --yes || true
fi


printf '\nResults (framework,phase,status,detail):\n'
cat "$RESULTS"
printf '\nFull output and retained projects: %s\n' "$TEST_ROOT"
