use super::strip_typescript_for_sandbox;

#[test]
fn strips_interfaces_types_params_generics_and_export_default() {
    let ts = r#"
import type { ToolContext } from "./types";

interface InputShape {
  items: { name: string; count?: number }[];
}

type OutShape = {
  total: number;
  tags: Array<string>;
};

const identity = <T,>(v: T): T => v;

function pickName(item: { name: string }, fallback: string = "n/a"): string {
  return (item.name as string | undefined) ?? fallback;
}

export default async function (input: InputShape, ctx: ToolContext): Promise<OutShape> {
  const seen = new Set<string>();
  const label: string = `count: ${input.items.length as number}`;
  const ternaryCheck = input.items.length > 0 ? pickName(input.items[0]!) : "none";
  void label;
  void identity(ternaryCheck);
  for (const row of input.items) {
    seen.add(row.name);
  }
  return { total: seen.size, tags: [...seen] } satisfies OutShape;
}
"#;
    let js = strip_typescript_for_sandbox(ts).expect("strip succeeds");
    assert!(js.contains("var __marklet_default__ = async function"));
    assert!(!js.contains("interface InputShape"));
    assert!(!js.contains("type OutShape"));
    assert!(!js.contains("as string"));
    assert!(!js.contains("satisfies OutShape"));
    assert!(js.contains("new Set ()") || js.contains("new Set(") || js.contains("new Set   "));
    // Verify QuickJS compiles stripped output cleanly
    use rquickjs::CatchResultExt;
    let rt = rquickjs::Runtime::new().unwrap();
    let ctx = rquickjs::Context::full(&rt).unwrap();
    ctx.with(|qctx| {
        qctx.compile(js.as_str(), "test.js", true)
            .catch(&qctx)
            .unwrap_or_else(|e| panic!("QuickJS compile failed: {e}\n---JS---\n{js}"));
    });
}

#[test]
fn rejects_non_type_imports_in_sandbox() {
    let ts = r#"
import fs from "node:fs";
export default async function () { return fs.existsSync("."); }
"#;
    let err = strip_typescript_for_sandbox(ts).unwrap_err();
    assert!(err.contains("runtime"));
}

#[test]
fn strips_nested_generic_closing_angles() {
    let ts = r#"
type NestedMap = Map<string, Array<Record<string, unknown>>>;

function wrap(x: Array<Record<string, unknown>>): Promise<Array<Record<string, unknown>>> {
  return Promise.resolve(x);
}

const arrowWrap = (x: Array<Map<string, Set<number>>>): Array<Map<string, Set<number>>> => x;

export default async function (input: Record<string, unknown>) {
  const rows: Array<Record<string, unknown>> = [];
  const deep: Array<Map<string, Set<number>>> = [];
  const castRows = (input.rows ?? []) as Array<Record<string, unknown>>;
  const m: NestedMap = new Map<string, Array<Record<string, unknown>>>();
  void deep;
  void m;
  void arrowWrap(deep);
  rows.push(...castRows);
  return await wrap(rows);
}
"#;
    let js = strip_typescript_for_sandbox(ts).expect("strip nested generics succeeds");
    assert!(js.contains("const rows   = [];") || js.contains("const rows  = [];") || js.contains("const rows"));
    use rquickjs::CatchResultExt;
    let rt = rquickjs::Runtime::new().unwrap();
    let ctx = rquickjs::Context::full(&rt).unwrap();
    ctx.with(|qctx| {
        qctx.compile(js.as_str(), "nested_generics.js", true)
            .catch(&qctx)
            .unwrap_or_else(|e| panic!("QuickJS compile failed: {e}\n---JS---\n{js}"));
    });
}
