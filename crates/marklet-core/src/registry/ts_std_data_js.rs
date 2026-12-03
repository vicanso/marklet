pub const STD_TABLE_JS: &str = r#"
export function groupBy(rows, keyOrFn) {
  const groups = Object.create(null);
  const getter = typeof keyOrFn === "function" ? keyOrFn : (r) => r?.[keyOrFn];
  for (const row of rows || []) {
    const key = String(getter(row) ?? "");
    if (!groups[key]) groups[key] = [];
    groups[key].push(row);
  }
  return Object.assign({}, groups);
}

function evalMetric(items, spec) {
  const op = spec.op;
  const field = spec.field;
  if (op === "count") {
    if (!field) return items.length;
    let c = 0;
    for (const r of items) if (r?.[field] !== undefined && r?.[field] !== null) c++;
    return c;
  }
  if (op === "count_distinct") {
    const seen = new Set();
    for (const r of items) {
      const v = field ? r?.[field] : r;
      if (v !== undefined && v !== null) seen.add(typeof v === "object" ? JSON.stringify(v) : v);
    }
    return seen.size;
  }
  if (op === "sum" || op === "avg") {
    let total = 0;
    let count = 0;
    for (const r of items) {
      const n = Number(field ? r?.[field] : r);
      if (Number.isFinite(n)) {
        total += n;
        count++;
      }
    }
    if (op === "sum") return total;
    return count === 0 ? null : total / count;
  }
  if (op === "min" || op === "max") {
    let best = null;
    for (const r of items) {
      const v = field ? r?.[field] : r;
      if (v === undefined || v === null) continue;
      if (best === null) {
        best = v;
      } else if (op === "min" ? v < best : v > best) {
        best = v;
      }
    }
    return best;
  }
  throw new Error("Unsupported aggregate op: " + op);
}

export function aggregate(rows, opts) {
  const byFields = Array.isArray(opts.by) ? opts.by : opts.by ? [opts.by] : [];
  const metrics = opts.metrics || {};
  const buckets = new Map();

  for (const row of rows || []) {
    const keyVals = byFields.map((f) => row?.[f]);
    const keyId = JSON.stringify(keyVals);
    let bucket = buckets.get(keyId);
    if (!bucket) {
      bucket = { keyVals, items: [] };
      buckets.set(keyId, bucket);
    }
    bucket.items.push(row);
  }

  const out = [];
  for (const bucket of buckets.values()) {
    const entry = {};
    for (let i = 0; i < byFields.length; i++) {
      entry[byFields[i]] = bucket.keyVals[i];
    }
    for (const [name, spec] of Object.entries(metrics)) {
      entry[name] = evalMetric(bucket.items, spec);
    }
    out.push(entry);
  }
  return out;
}

export function pivot(rows, opts) {
  const { rowKey, colKey, valueField, agg = "sum" } = opts;
  const colSet = new Set();
  const rowMap = new Map();

  for (const row of rows || []) {
    const rk = row?.[rowKey];
    const ck = String(row?.[colKey] ?? "");
    colSet.add(ck);
    const rkKey = JSON.stringify(rk);
    let entry = rowMap.get(rkKey);
    if (!entry) {
      entry = { rk, byCol: new Map() };
      rowMap.set(rkKey, entry);
    }
    let arr = entry.byCol.get(ck);
    if (!arr) {
      arr = [];
      entry.byCol.set(ck, arr);
    }
    arr.push(row);
  }

  const cols = Array.from(colSet);
  const out = [];
  for (const entry of rowMap.values()) {
    const rec = { [rowKey]: entry.rk };
    for (const ck of cols) {
      const items = entry.byCol.get(ck) || [];
      rec[ck] = items.length === 0 ? (agg === "count" || agg === "sum" ? 0 : null) : evalMetric(items, { op: agg, field: valueField });
    }
    out.push(rec);
  }
  return out;
}

function compareValues(a, b, order) {
  const aNull = a === undefined || a === null;
  const bNull = b === undefined || b === null;
  if (aNull && bNull) return 0;
  if (aNull) return 1;
  if (bNull) return -1;
  const dir = order === "desc" ? -1 : 1;
  if (typeof a === "number" && typeof b === "number") {
    return a < b ? -dir : a > b ? dir : 0;
  }
  const sa = String(a);
  const sb = String(b);
  return sa < sb ? -dir : sa > sb ? dir : 0;
}

export function sortBy(rows, specs) {
  const normalized = (Array.isArray(specs) ? specs : [specs]).map((s) => {
    if (typeof s === "string") {
      return s.startsWith("-") ? { field: s.slice(1), order: "desc" } : { field: s, order: "asc" };
    }
    return { field: s.field, order: s.order === "desc" ? "desc" : "asc" };
  });
  return Array.from(rows || []).sort((a, b) => {
    for (const { field, order } of normalized) {
      const cmp = compareValues(a?.[field], b?.[field], order);
      if (cmp !== 0) return cmp;
    }
    return 0;
  });
}

export function topN(rows, opts) {
  const { by, n, order = "desc" } = opts;
  const sorted = sortBy(rows, [{ field: by, order }]);
  return sorted.slice(0, Math.max(0, Number(n) || 0));
}

export function toMarkdown(rows, opts = {}) {
  const list = Array.isArray(rows) ? rows : [];
  if (list.length === 0) return "(empty table)";
  const maxRows = typeof opts.maxRows === "number" ? Math.max(1, opts.maxRows) : 50;
  let columns = Array.isArray(opts.columns) ? opts.columns.slice() : null;
  if (!columns) {
    if (Array.isArray(list[0])) {
      columns = list[0].map((_, i) => "col_" + (i + 1));
    } else {
      const seen = new Set();
      columns = [];
      for (const r of list.slice(0, maxRows)) {
        if (r && typeof r === "object") {
          for (const k of Object.keys(r)) {
            if (!seen.has(k)) {
              seen.add(k);
              columns.push(k);
            }
          }
        }
      }
    }
  }
  const esc = (v) =>
    String(v === undefined || v === null ? "" : typeof v === "object" ? JSON.stringify(v) : v)
      .replace(/\|/g, "\\|")
      .replace(/\r?\n/g, " ");
  const header = "| " + columns.map(esc).join(" | ") + " |";
  const sep = "| " + columns.map(() => "---").join(" | ") + " |";
  const body = list.slice(0, maxRows).map((r) => {
    const cells = columns.map((c, idx) => (Array.isArray(r) ? esc(r[idx]) : esc(r?.[c])));
    return "| " + cells.join(" | ") + " |";
  });
  return [header, sep, ...body].join("\n");
}
"#;

pub const STD_CSV_JS: &str = r#"
function parseRecords(text, delimiter) {
  const rows = [];
  let row = [];
  let field = "";
  let inQuotes = false;
  const s = String(text ?? "");

  for (let i = 0; i < s.length; i++) {
    const ch = s[i];
    if (inQuotes) {
      if (ch === '"') {
        if (i + 1 < s.length && s[i + 1] === '"') {
          field += '"';
          i++;
        } else {
          inQuotes = false;
        }
      } else {
        field += ch;
      }
      continue;
    }

    if (ch === '"' && field.length === 0) {
      inQuotes = true;
    } else if (ch === delimiter) {
      row.push(field);
      field = "";
    } else if (ch === "\r") {
      if (i + 1 < s.length && s[i + 1] === "\n") i++;
      row.push(field);
      rows.push(row);
      row = [];
      field = "";
    } else if (ch === "\n") {
      row.push(field);
      rows.push(row);
      row = [];
      field = "";
    } else {
      field += ch;
    }
  }

  if (inQuotes) {
    throw new Error("csv parse error: unterminated quoted field");
  }
  if (field.length > 0 || row.length > 0) {
    row.push(field);
    rows.push(row);
  }
  return rows;
}

export function parse(text, opts = {}) {
  const delimiter = typeof opts.delimiter === "string" && opts.delimiter.length === 1 ? opts.delimiter : ",";
  const useHeader = opts.header !== undefined ? Boolean(opts.header) : true;
  const records = parseRecords(text, delimiter);
  if (records.length === 0) return [];
  if (!useHeader) return records;

  const headers = records[0];
  const out = [];
  for (let i = 1; i < records.length; i++) {
    const rec = records[i];
    const obj = {};
    for (let c = 0; c < headers.length; c++) {
      obj[headers[c]] = c < rec.length ? rec[c] : "";
    }
    out.push(obj);
  }
  return out;
}

function formatCell(val, delimiter) {
  const str = val === undefined || val === null ? "" : String(val);
  if (str.includes(delimiter) || str.includes('"') || str.includes("\n") || str.includes("\r")) {
    return '"' + str.replace(/"/g, '""') + '"';
  }
  return str;
}

export function stringify(rows, opts = {}) {
  const delimiter = typeof opts.delimiter === "string" && opts.delimiter.length === 1 ? opts.delimiter : ",";
  const list = Array.isArray(rows) ? rows : [];
  if (list.length === 0 && !Array.isArray(opts.columns)) return "";

  const isArrayRows = list.length > 0 && Array.isArray(list[0]);
  let columns = Array.isArray(opts.columns) ? opts.columns.slice() : null;
  if (!columns && !isArrayRows) {
    const seen = new Set();
    columns = [];
    for (const row of list) {
      if (row && typeof row === "object") {
        for (const k of Object.keys(row)) {
          if (!seen.has(k)) {
            seen.add(k);
            columns.push(k);
          }
        }
      }
    }
  }

  const includeHeader = opts.header !== undefined ? Boolean(opts.header) : !isArrayRows;
  const lines = [];
  if (includeHeader && columns && columns.length > 0) {
    lines.push(columns.map((c) => formatCell(c, delimiter)).join(delimiter));
  }
  for (const row of list) {
    if (Array.isArray(row)) {
      lines.push(row.map((v) => formatCell(v, delimiter)).join(delimiter));
    } else if (columns) {
      lines.push(columns.map((c) => formatCell(row?.[c], delimiter)).join(delimiter));
    }
  }
  return lines.join("\n");
}
"#;
