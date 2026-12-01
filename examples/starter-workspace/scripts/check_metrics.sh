#!/bin/sh
SERVICE=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --service)
      SERVICE="$2"
      shift 2
      ;;
    *)
      shift
      ;;
  esac
done

if [ -z "$SERVICE" ]; then
  echo "missing --service" >&2
  exit 1
fi

case "$SERVICE" in
  checkout-api)
    cat <<'JSON'
{"service":"checkout-api","status":"degraded","cpu_pct":94.2,"mem_pct":81.5,"error_rate_5m":0.14,"p99_ms":1840,"last_deploy":"2h ago"}
JSON
    ;;
  *)
    printf '{"service":"%s","status":"healthy","cpu_pct":22.4,"mem_pct":41.0,"error_rate_5m":0.001,"p99_ms":38,"last_deploy":"3d ago"}\n' "$SERVICE"
    ;;
esac
