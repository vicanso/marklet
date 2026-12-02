const YAML_RESERVED_SCALAR_RE =
  /^(?:true|false|yes|no|on|off|null|~|[-+]?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][-+]?\d+)?|0x[0-9a-fA-F]+|0o[0-7]+|\.inf|-\.inf|\.nan)$/i;
const YAML_UNSAFE_CHARS_RE = /[:#[\]{},&*!|>'"%@`?\n\r\t]|^\s|\s$|^[-?]\s|^-\s*$|^\{\{|\}\}/;

/** Format a YAML key safely (quote boolean/numeric/special keys so serde_yaml reads them as strings). */
export function formatYamlKey(key: string): string {
  if (key.length === 0) return '""';
  if (YAML_RESERVED_SCALAR_RE.test(key) || /[^a-zA-Z0-9_.-]/.test(key)) {
    return JSON.stringify(key);
  }
  return key;
}

/** Format a scalar YAML value safely. */
export function formatYamlScalar(value: unknown): string {
  if (value === null || value === undefined) return "null";
  if (typeof value === "boolean") return value ? "true" : "false";
  if (typeof value === "number") return Number.isFinite(value) ? String(value) : "null";
  const str = String(value);
  if (str.length === 0) return '""';
  if (
    YAML_RESERVED_SCALAR_RE.test(str) ||
    YAML_UNSAFE_CHARS_RE.test(str) ||
    str.includes("{{") ||
    str.includes("}}")
  ) {
    return JSON.stringify(str);
  }
  return str;
}

function isPrimitive(value: unknown): boolean {
  return (
    value === null ||
    typeof value === "string" ||
    typeof value === "number" ||
    typeof value === "boolean"
  );
}

/** Serialize an arbitrary JSON/YAML value as clean indented YAML lines (without leading key). */
export function serializeYamlBlock(value: unknown, indent: number): string[] {
  const pad = " ".repeat(indent);

  if (value === null || value === undefined) {
    return [`${pad}null`];
  }
  if (isPrimitive(value)) {
    return [`${pad}${formatYamlScalar(value)}`];
  }

  if (Array.isArray(value)) {
    if (value.length === 0) return [`${pad}[]`];
    const lines: string[] = [];
    for (const item of value) {
      if (isPrimitive(item)) {
        lines.push(`${pad}- ${formatYamlScalar(item)}`);
      } else if (Array.isArray(item)) {
        if (item.length === 0) {
          lines.push(`${pad}- []`);
        } else {
          lines.push(`${pad}-`);
          lines.push(...serializeYamlBlock(item, indent + 2));
        }
      } else if (typeof item === "object" && item !== null) {
        const entries = Object.entries(item as Record<string, unknown>).filter(
          ([, v]) => v !== undefined,
        );
        if (entries.length === 0) {
          lines.push(`${pad}- {}`);
        } else {
          entries.forEach(([k, v], idx) => {
            const prefix = idx === 0 ? `${pad}- ` : `${pad}  `;
            lines.push(...serializeYamlKeyValue(prefix, indent + 2, k, v));
          });
        }
      }
    }
    return lines;
  }

  const entries = Object.entries(value as Record<string, unknown>).filter(
    ([, v]) => v !== undefined,
  );
  if (entries.length === 0) return [`${pad}{}`];

  const lines: string[] = [];
  for (const [k, v] of entries) {
    lines.push(...serializeYamlKeyValue(pad, indent, k, v));
  }
  return lines;
}

/** Serialize a key-value pair into YAML lines at the given indentation. */
export function serializeYamlKeyValue(
  prefix: string,
  baseIndent: number,
  key: string,
  value: unknown,
): string[] {
  const formattedKey = formatYamlKey(key);

  if (value === null || value === undefined || isPrimitive(value)) {
    return [`${prefix}${formattedKey}: ${formatYamlScalar(value)}`];
  }

  if (Array.isArray(value)) {
    if (value.length === 0) {
      return [`${prefix}${formattedKey}: []`];
    }
    if (value.every(isPrimitive)) {
      const inline = `[${value.map((v) => JSON.stringify(v)).join(", ")}]`;
      if (inline.length <= 76 && !inline.includes("\n")) {
        return [`${prefix}${formattedKey}: ${inline}`];
      }
    }
    return [
      `${prefix}${formattedKey}:`,
      ...serializeYamlBlock(value, baseIndent + 2),
    ];
  }

  const entries = Object.entries(value as Record<string, unknown>).filter(
    ([, v]) => v !== undefined,
  );
  if (entries.length === 0) {
    return [`${prefix}${formattedKey}: {}`];
  }
  return [
    `${prefix}${formattedKey}:`,
    ...serializeYamlBlock(value, baseIndent + 2),
  ];
}

/** Serialize a `Record<string, string>` step field such as `cases`, placing `default` last. */
export function serializeStringMapYaml(
  fieldName: string,
  map: Record<string, string> | undefined,
): string[] {
  const entries = Object.entries(map ?? {}).filter(
    ([k, v]) => k.length > 0 || (fieldName === "cases" && v.trim().length > 0),
  );
  if (entries.length === 0) {
    return [`    ${fieldName}: {}`];
  }
  const lines = [`    ${fieldName}:`];
  const ordered = [
    ...entries.filter(([k]) => k !== "default"),
    ...entries.filter(([k]) => k === "default"),
  ];
  for (const [k, target] of ordered) {
    lines.push(`      ${formatYamlKey(k)}: ${formatYamlScalar(target)}`);
  }
  return lines;
}
