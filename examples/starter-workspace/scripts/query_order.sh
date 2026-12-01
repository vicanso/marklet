#!/bin/sh
ORDER_ID=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --order-id)
      ORDER_ID="$2"
      shift 2
      ;;
    *)
      shift
      ;;
  esac
done

if [ -z "$ORDER_ID" ]; then
  echo "missing --order-id" >&2
  exit 1
fi

case "$ORDER_ID" in
  ORD-2026001)
    cat <<'JSON'
{"order_id":"ORD-2026001","status":"delivered","amount_cents":29900,"currency":"CNY","delivered_days_ago":2,"carrier":"SF-Express","tracking_no":"SF1002938471","item":"Mechanical Keyboard K8"}
JSON
    ;;
  ORD-2026002)
    cat <<'JSON'
{"order_id":"ORD-2026002","status":"in_transit","amount_cents":15900,"currency":"CNY","delivered_days_ago":0,"carrier":"YTO","tracking_no":"YT992011834","item":"USB-C Dock Pro"}
JSON
    ;;
  *)
    printf '{"order_id":"%s","status":"paid","amount_cents":9900,"currency":"CNY","delivered_days_ago":0,"carrier":"Pending","tracking_no":"","item":"Standard Order"}\n' "$ORDER_ID"
    ;;
esac
