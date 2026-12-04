import { Text, View } from "nsh";
import { L } from "../../lib/i18n";
import { runStatusIndicator } from "../../lib/statusFormat";
import { alpha, colors, corner, Icon, mono } from "../../ui";
import { isFlowEdgeTaken } from "./flowGeometry";
import type { FlowEdge, FlowGeometry, LiveFlowOverlay } from "./types";

const LOOP_LANE_W = 14;
const PARALLEL_LANE_W = 14;
const SPINE_W = 22;
const FORWARD_LANE_W = 12;

export function computeRailWidth(geometry: FlowGeometry): number {
  return (
    geometry.loopLaneCount * LOOP_LANE_W +
    (geometry.hasParallelBracket ? PARALLEL_LANE_W : 0) +
    SPINE_W +
    geometry.forwardLaneCount * FORWARD_LANE_W
  );
}

function edgeColor(
  edge: FlowEdge,
  overlay: LiveFlowOverlay | null,
  running?: boolean,
): string {
  if (overlay) {
    if (isFlowEdgeTaken(edge, overlay)) {
      return running ? colors.info : colors.up;
    }
    return alpha(colors.text, 0.14);
  }
  switch (edge.kind) {
    case "loop":
      return alpha(colors.warn, 0.85);
    case "error":
      return alpha(colors.danger, 0.6);
    case "limit":
      return alpha(colors.warn, 0.72);
    case "branch":
    case "next":
      return alpha(colors.info, 0.75);
    default:
      return alpha(colors.text, 0.22);
  }
}

function spineLineColor(
  active: boolean,
  overlay: LiveFlowOverlay | null,
  fromStepId?: string,
  toStepId?: string,
  isRunning?: boolean,
): string {
  if (!active) return "transparent";
  if (overlay && fromStepId && toStepId) {
    const taken =
      overlay.takenEdgeKeys.has(`${fromStepId}->${toStepId}`) ||
      (toStepId === "__end__" && overlay.takenToOutput && overlay.executedStepIds.has(fromStepId));
    if (taken) return isRunning ? colors.info : colors.up;
    return alpha(colors.text, 0.14);
  }
  if (overlay && fromStepId === "__start__" && toStepId && overlay.executedStepIds.has(toStepId)) {
    return isRunning ? colors.info : colors.up;
  }
  return alpha(colors.text, 0.2);
}

export interface RailAnchorCellProps {
  geometry: FlowGeometry;
  overlay: LiveFlowOverlay | null;
  kind: "start" | "output";
  isRunning?: boolean;
}

/** Leading rail gutter for the Start and Output boundary nodes. */
export function RailBoundaryGutter(props: RailAnchorCellProps) {
  const g = () => props.geometry;
  const loopLanes = () => Array.from({ length: g().loopLaneCount }, (_, idx) => idx);
  const forwardLanes = () => Array.from({ length: g().forwardLaneCount }, (_, idx) => idx);
  const firstStepId = () => g().nodes[0]?.step.id;
  const lastNode = () => g().nodes[g().nodes.length - 1];

  const outputIncomingSpine = () => {
    if (g().nodes.length === 0) return true;
    const last = lastNode();
    if (!last) return false;
    return last.connectsToOutput && !last.outgoingEdges.some((e) => e.toIndex === "output");
  };

  const outputForwardEdges = () =>
    props.kind === "output"
      ? g().forwardEdges.filter((e) => e.toIndex === "output")
      : [];

  const maxOutputLane = () => {
    const list = outputForwardEdges();
    return list.length > 0 ? Math.max(...list.map((e) => e.lane)) : -1;
  };

  const outputStubColor = () => {
    const list = outputForwardEdges();
    if (list.length === 0) return null;
    const taken = list.find((e) => isFlowEdgeTaken(e, props.overlay));
    return edgeColor(taken ?? list[0], props.overlay, props.isRunning);
  };

  return (
    <View
      accessibilityElementsHidden
      style={{
        width: computeRailWidth(g()),
        flexShrink: 0,
        flexDirection: "row",
        alignItems: "stretch",
      }}
    >
      <Each of={loopLanes()} key={(l) => String(l)}>
        {() => <View style={{ width: LOOP_LANE_W }} />}
      </Each>

      <If when={g().hasParallelBracket}>
        <View style={{ width: PARALLEL_LANE_W }} />
      </If>

      {/* Main spine anchor for Start or Output */}
      <View style={{ width: SPINE_W, alignItems: "center", justifyContent: "center", position: "relative" }}>
        <If when={props.kind === "output" && maxOutputLane() >= 0 && Boolean(outputStubColor())}>
          <View
            style={{
              position: "absolute",
              top: "50%",
              marginTop: -1,
              height: 2,
              left: SPINE_W / 2 + 4,
              right: 0,
              backgroundColor: outputStubColor()!,
            }}
          />
        </If>

        <If when={props.kind === "output"}>
          <View
            style={{
              position: "absolute",
              top: 0,
              bottom: "50%",
              left: SPINE_W / 2 - 1,
              width: 2,
              backgroundColor: spineLineColor(
                outputIncomingSpine(),
                props.overlay,
                lastNode()?.step.id,
                "__end__",
                props.isRunning,
              ),
            }}
          />
        </If>

        <View
          style={{
            width: 10,
            height: 10,
            borderRadius: 5,
            borderWidth: 2,
            borderColor:
              props.kind === "start"
                ? colors.up
                : props.overlay?.takenToOutput
                  ? colors.up
                  : colors.accent,
            backgroundColor: colors.background,
          }}
        />

        <If when={props.kind === "start"}>
          <View
            style={{
              position: "absolute",
              top: "50%",
              bottom: 0,
              left: SPINE_W / 2 - 1,
              width: 2,
              backgroundColor: spineLineColor(
                true,
                props.overlay,
                "__start__",
                firstStepId() ?? "__end__",
                props.isRunning,
              ),
            }}
          />
        </If>
      </View>

      {/* Forward edges terminating into Output */}
      <Each of={forwardLanes()} key={(l) => String(l)}>
        {(lane) => {
          const arrivingAtOutput = () =>
            outputForwardEdges().filter((e) => e.lane === lane());
          const activeColor = () => {
            const list = arrivingAtOutput();
            if (list.length === 0) return null;
            const taken = list.find((e) => isFlowEdgeTaken(e, props.overlay));
            return edgeColor(taken ?? list[0], props.overlay, props.isRunning);
          };
          const horizColor = () => {
            if (props.kind !== "output" || lane() > maxOutputLane()) return null;
            const list = outputForwardEdges().filter((e) => e.lane >= lane());
            if (list.length === 0) return null;
            const taken = list.find((e) => isFlowEdgeTaken(e, props.overlay));
            return edgeColor(taken ?? list[0], props.overlay, props.isRunning);
          };
          return (
            <View style={{ width: FORWARD_LANE_W, position: "relative" }}>
              <If when={Boolean(activeColor())}>
                <View
                  style={{
                    position: "absolute",
                    top: 0,
                    bottom: "50%",
                    marginBottom: -1,
                    left: FORWARD_LANE_W / 2 - 1,
                    width: 2,
                    backgroundColor: activeColor()!,
                  }}
                />
              </If>
              <If when={Boolean(horizColor())}>
                <View
                  style={{
                    position: "absolute",
                    top: "50%",
                    marginTop: -1,
                    height: 2,
                    left: 0,
                    ...(lane() < maxOutputLane()
                      ? { right: 0 }
                      : { width: FORWARD_LANE_W / 2 + 1 }),
                    backgroundColor: horizColor()!,
                  }}
                />
              </If>
            </View>
          );
        }}
      </Each>
    </View>
  );
}

export interface RailGapGutterProps {
  geometry: FlowGeometry;
  overlay: LiveFlowOverlay | null;
  gapIndex: number;
  isRunning?: boolean;
}

/**
 * Leading rail gutter spanning each insertion slot (`0..steps.length`) so vertical
 * branch, loop, parallel bracket, and spine tracks stay 100% continuous between rows.
 */
export function RailGapGutter(props: RailGapGutterProps) {
  const g = () => props.geometry;
  const gapIdx = () => props.gapIndex;

  // Render loop lanes ordered outer-left to inner-right: lane (loopLaneCount - 1) .. 0
  const loopCols = () =>
    Array.from({ length: g().loopLaneCount }, (_, c) => g().loopLaneCount - 1 - c);
  const forwardCols = () => Array.from({ length: g().forwardLaneCount }, (_, c) => c);

  const parallelActive = () => {
    const idx = gapIdx();
    if (idx <= 0 || idx >= g().nodes.length) return false;
    const prevSpan = g().nodes[idx - 1]?.parallelSpanIndex;
    const nextSpan = g().nodes[idx]?.parallelSpanIndex;
    return prevSpan !== null && prevSpan !== undefined && prevSpan === nextSpan;
  };

  const spineActive = () => {
    const idx = gapIdx();
    if (g().nodes.length === 0) return true;
    if (idx === 0) return true;
    if (idx === g().nodes.length) {
      const last = g().nodes[idx - 1];
      return Boolean(last?.connectsToOutput && !last.outgoingEdges.some((e) => e.toIndex === "output"));
    }
    return Boolean(g().nodes[idx - 1]?.fallsThroughToNext);
  };

  const spineFromId = () => {
    const idx = gapIdx();
    if (idx === 0) return "__start__";
    return g().nodes[idx - 1]?.step.id;
  };

  const spineToId = () => {
    const idx = gapIdx();
    if (idx >= g().nodes.length) return "__end__";
    return g().nodes[idx]?.step.id;
  };

  return (
    <View
      accessibilityElementsHidden
      style={{
        width: computeRailWidth(g()),
        flexShrink: 0,
        flexDirection: "row",
        alignItems: "stretch",
      }}
    >
      <Each of={loopCols()} key={(l) => String(l)}>
        {(lane) => {
          const crossing = () =>
            g().loopEdges.filter((e) => {
              const toIdx = typeof e.toIndex === "number" ? e.toIndex : 0;
              return e.lane === lane() && toIdx < gapIdx() && gapIdx() <= e.fromIndex;
            });
          const color = () => {
            const list = crossing();
            if (list.length === 0) return null;
            const taken = list.find((e) => isFlowEdgeTaken(e, props.overlay));
            return edgeColor(taken ?? list[0], props.overlay, props.isRunning);
          };
          return (
            <View style={{ width: LOOP_LANE_W, position: "relative" }}>
              <If when={Boolean(color())}>
                <View
                  style={{
                    position: "absolute",
                    top: 0,
                    bottom: 0,
                    left: LOOP_LANE_W / 2 - 1,
                    width: 2,
                    backgroundColor: color()!,
                  }}
                />
              </If>
            </View>
          );
        }}
      </Each>

      <If when={g().hasParallelBracket}>
        <View style={{ width: PARALLEL_LANE_W, position: "relative" }}>
          <If when={parallelActive()}>
            <View
              style={{
                position: "absolute",
                top: 0,
                bottom: 0,
                left: 4,
                width: 2,
                backgroundColor: alpha(colors.info, 0.7),
              }}
            />
          </If>
        </View>
      </If>

      {/* Main spine segment */}
      <View style={{ width: SPINE_W, position: "relative" }}>
        <If when={spineActive()}>
          <View
            style={{
              position: "absolute",
              top: 0,
              bottom: 0,
              left: SPINE_W / 2 - 1,
              width: 2,
              backgroundColor: spineLineColor(
                true,
                props.overlay,
                spineFromId(),
                spineToId(),
                props.isRunning,
              ),
            }}
          />
        </If>
      </View>

      {/* Forward branch/jump lanes */}
      <Each of={forwardCols()} key={(l) => String(l)}>
        {(lane) => {
          const crossing = () =>
            g().forwardEdges.filter((e) => {
              if (e.lane !== lane()) return false;
              const end = e.toIndex === "output" ? g().nodes.length : e.toIndex;
              return e.fromIndex < gapIdx() && gapIdx() <= end;
            });
          const color = () => {
            const list = crossing();
            if (list.length === 0) return null;
            const taken = list.find((e) => isFlowEdgeTaken(e, props.overlay));
            return edgeColor(taken ?? list[0], props.overlay, props.isRunning);
          };
          return (
            <View style={{ width: FORWARD_LANE_W, position: "relative" }}>
              <If when={Boolean(color())}>
                <View
                  style={{
                    position: "absolute",
                    top: 0,
                    bottom: 0,
                    left: FORWARD_LANE_W / 2 - 1,
                    width: 2,
                    backgroundColor: color()!,
                  }}
                />
              </If>
            </View>
          );
        }}
      </Each>
    </View>
  );
}

export interface RailStepGutterProps {
  geometry: FlowGeometry;
  stepIndex: number;
  selected: boolean;
  hasError: boolean;
  overlay: LiveFlowOverlay | null;
  isRunning?: boolean;
}

/**
 * Leading rail gutter beside step row `stepIndex`: draws loop return arcs,
 * parallel group brackets, node marker (or live execution indicator / terminal ring),
 * and forward branch/jump elbows. Stretches automatically with expanded step height.
 */
export function RailStepGutter(props: RailStepGutterProps) {
  const g = () => props.geometry;
  const idx = () => props.stepIndex;
  const node = () => g().nodes[idx()];

  const loopCols = () =>
    Array.from({ length: g().loopLaneCount }, (_, c) => g().loopLaneCount - 1 - c);
  const forwardCols = () => Array.from({ length: g().forwardLaneCount }, (_, c) => c);

  const execRecord = () =>
    node() && props.overlay ? props.overlay.latestByStepId.get(node()!.step.id) ?? null : null;

  const nodeCircleFill = () => {
    const rec = execRecord();
    if (rec) {
      const st = runStatusIndicator(rec.status);
      if (st === "done") return colors.up;
      if (st === "running") return colors.info;
      if (st === "waiting") return colors.pending;
      if (st === "error") return colors.danger;
    }
    if (props.hasError) return colors.danger;
    if (props.selected) return colors.info;
    return colors.surface;
  };

  const nodeCircleTextColor = () => {
    if (execRecord() || props.hasError || props.selected) return colors.onAccent;
    return colors.muted;
  };

  const prevStepId = () => (idx() === 0 ? "__start__" : g().nodes[idx() - 1]?.step.id);
  const nextStepId = () =>
    idx() + 1 < g().nodes.length ? g().nodes[idx() + 1]?.step.id : "__end__";

  const showTopSpine = () => Boolean(node()?.hasIncomingFallthrough);
  const showBottomSpine = () => {
    const n = node();
    if (!n) return false;
    if (n.fallsThroughToNext) return true;
    return (
      idx() === g().nodes.length - 1 &&
      n.connectsToOutput &&
      !n.outgoingEdges.some((e) => e.toIndex === "output")
    );
  };

  const rowLoopEdges = () =>
    g().loopEdges.filter((e) => {
      const toIdx = typeof e.toIndex === "number" ? e.toIndex : 0;
      return toIdx === idx() || e.fromIndex === idx();
    });

  const maxLoopLane = () => {
    const list = rowLoopEdges();
    return list.length > 0 ? Math.max(...list.map((e) => e.lane)) : -1;
  };

  const loopBridgeAtParallelColor = () => {
    const matches = rowLoopEdges();
    if (matches.length === 0) return null;
    const taken = matches.find((e) => isFlowEdgeTaken(e, props.overlay));
    return edgeColor(taken ?? matches[0], props.overlay, props.isRunning);
  };

  const rowForwardEdges = () =>
    g().forwardEdges.filter((e) => e.fromIndex === idx() || e.toIndex === idx());

  const maxForwardLane = () => {
    const list = rowForwardEdges();
    return list.length > 0 ? Math.max(...list.map((e) => e.lane)) : -1;
  };

  const leftStubColor = () => {
    const loopColor = loopBridgeAtParallelColor();
    if (loopColor) return loopColor;
    if (node()?.parallelRole === "start" || node()?.parallelRole === "end" || node()?.parallelRole === "single") {
      return alpha(colors.info, 0.65);
    }
    return null;
  };

  const rightStubColor = () => {
    const fwdMatch = rowForwardEdges();
    if (fwdMatch.length === 0) return null;
    const taken = fwdMatch.find((e) => isFlowEdgeTaken(e, props.overlay));
    return edgeColor(taken ?? fwdMatch[0], props.overlay, props.isRunning);
  };

  return (
    <View
      accessibilityElementsHidden
      style={{
        width: computeRailWidth(g()),
        flexShrink: 0,
        flexDirection: "row",
        alignItems: "stretch",
      }}
    >
      {/* 1. Loop back-edge return tracks */}
      <Each of={loopCols()} key={(l) => String(l)}>
        {(lane) => {
          const selfLoop = () =>
            g().loopEdges.find(
              (e) => e.lane === lane() && e.toIndex === idx() && e.fromIndex === idx(),
            );
          const entersTarget = () =>
            g().loopEdges.find(
              (e) => e.lane === lane() && e.toIndex === idx() && e.fromIndex !== idx(),
            );
          const exitsSource = () =>
            g().loopEdges.find(
              (e) => e.lane === lane() && e.fromIndex === idx() && e.toIndex !== idx(),
            );
          const passesThrough = () =>
            g().loopEdges.filter((e) => {
              const toIdx = typeof e.toIndex === "number" ? e.toIndex : 0;
              return e.lane === lane() && toIdx < idx() && idx() < e.fromIndex;
            });

          const passThroughColor = () => {
            const list = passesThrough();
            if (list.length === 0) return null;
            const taken = list.find((e) => isFlowEdgeTaken(e, props.overlay));
            return edgeColor(taken ?? list[0], props.overlay, props.isRunning);
          };

          const loopHorizColor = () => {
            if (selfLoop() || lane() > maxLoopLane()) return null;
            const matches = rowLoopEdges().filter((e) => e.lane >= lane());
            if (matches.length === 0) return null;
            const taken = matches.find((e) => isFlowEdgeTaken(e, props.overlay));
            return edgeColor(taken ?? matches[0], props.overlay, props.isRunning);
          };

          return (
            <View style={{ width: LOOP_LANE_W, position: "relative" }}>
              <If when={Boolean(passThroughColor())}>
                <View
                  style={{
                    position: "absolute",
                    top: 0,
                    bottom: 0,
                    left: LOOP_LANE_W / 2 - 1,
                    width: 2,
                    backgroundColor: passThroughColor()!,
                  }}
                />
              </If>

              <If when={Boolean(selfLoop())}>
                <>
                  <View
                    style={{
                      position: "absolute",
                      top: "26%",
                      bottom: "26%",
                      left: LOOP_LANE_W / 2 - 1,
                      width: 2,
                      backgroundColor: edgeColor(selfLoop()!, props.overlay, props.isRunning),
                    }}
                  />
                  <View
                    style={{
                      position: "absolute",
                      top: "26%",
                      left: LOOP_LANE_W / 2 - 1,
                      right: 0,
                      height: 2,
                      backgroundColor: edgeColor(selfLoop()!, props.overlay, props.isRunning),
                    }}
                  />
                  <View
                    style={{
                      position: "absolute",
                      bottom: "26%",
                      left: LOOP_LANE_W / 2 - 1,
                      right: 0,
                      height: 2,
                      backgroundColor: edgeColor(selfLoop()!, props.overlay, props.isRunning),
                    }}
                  />
                </>
              </If>

              <If when={Boolean(entersTarget())}>
                <View
                  style={{
                    position: "absolute",
                    top: "50%",
                    marginTop: -1,
                    bottom: 0,
                    left: LOOP_LANE_W / 2 - 1,
                    width: 2,
                    backgroundColor: edgeColor(entersTarget()!, props.overlay, props.isRunning),
                  }}
                />
              </If>

              <If when={Boolean(exitsSource())}>
                <View
                  style={{
                    position: "absolute",
                    top: 0,
                    bottom: "50%",
                    marginBottom: -1,
                    left: LOOP_LANE_W / 2 - 1,
                    width: 2,
                    backgroundColor: edgeColor(exitsSource()!, props.overlay, props.isRunning),
                  }}
                />
              </If>

              <If when={Boolean(loopHorizColor())}>
                <View
                  style={{
                    position: "absolute",
                    top: "50%",
                    marginTop: -1,
                    height: 2,
                    left: lane() < maxLoopLane() ? 0 : LOOP_LANE_W / 2 - 1,
                    right: 0,
                    backgroundColor: loopHorizColor()!,
                  }}
                />
              </If>
            </View>
          );
        }}
      </Each>

      {/* 2. Parallel group bracket lane */}
      <If when={g().hasParallelBracket}>
        <View style={{ width: PARALLEL_LANE_W, position: "relative" }}>
          <If when={Boolean(loopBridgeAtParallelColor())}>
            <View
              style={{
                position: "absolute",
                top: "50%",
                left: 0,
                right: 0,
                height: 2,
                marginTop: -1,
                backgroundColor: loopBridgeAtParallelColor()!,
              }}
            />
          </If>
          <If when={node()?.parallelRole === "start"}>
            <>
              <View
                style={{
                  position: "absolute",
                  top: "20%",
                  bottom: 0,
                  left: 4,
                  width: 2,
                  backgroundColor: alpha(colors.info, 0.75),
                }}
              />
              <View
                style={{
                  position: "absolute",
                  top: "20%",
                  left: 4,
                  right: 2,
                  height: 2,
                  backgroundColor: alpha(colors.info, 0.75),
                }}
              />
            </>
          </If>
          <If when={node()?.parallelRole === "middle"}>
            <View
              style={{
                position: "absolute",
                top: 0,
                bottom: 0,
                left: 4,
                width: 2,
                backgroundColor: alpha(colors.info, 0.75),
              }}
            />
          </If>
          <If when={node()?.parallelRole === "end"}>
            <>
              <View
                style={{
                  position: "absolute",
                  top: 0,
                  bottom: "20%",
                  left: 4,
                  width: 2,
                  backgroundColor: alpha(colors.info, 0.75),
                }}
              />
              <View
                style={{
                  position: "absolute",
                  bottom: "20%",
                  left: 4,
                  right: 2,
                  height: 2,
                  backgroundColor: alpha(colors.info, 0.75),
                }}
              />
            </>
          </If>
          <If when={node()?.parallelRole === "single"}>
            <>
              <View
                style={{
                  position: "absolute",
                  top: "20%",
                  bottom: "20%",
                  left: 4,
                  width: 2,
                  backgroundColor: alpha(colors.info, 0.75),
                }}
              />
              <View
                style={{
                  position: "absolute",
                  top: "20%",
                  left: 4,
                  right: 2,
                  height: 2,
                  backgroundColor: alpha(colors.info, 0.75),
                }}
              />
              <View
                style={{
                  position: "absolute",
                  bottom: "20%",
                  left: 4,
                  right: 2,
                  height: 2,
                  backgroundColor: alpha(colors.info, 0.75),
                }}
              />
            </>
          </If>
        </View>
      </If>

      {/* 3. Main spine + step index / live indicator marker */}
      <View style={{ width: SPINE_W, alignItems: "center", justifyContent: "center", position: "relative" }}>
        <If when={Boolean(leftStubColor())}>
          <View
            style={{
              position: "absolute",
              top: "50%",
              left: 0,
              width: SPINE_W / 2 - 8,
              height: 2,
              marginTop: -1,
              backgroundColor: leftStubColor()!,
            }}
          />
        </If>

        <If when={Boolean(rightStubColor())}>
          <View
            style={{
              position: "absolute",
              top: "50%",
              right: 0,
              width: SPINE_W / 2 - 8,
              height: 2,
              marginTop: -1,
              backgroundColor: rightStubColor()!,
            }}
          />
        </If>

        <If when={showTopSpine()}>
          <View
            style={{
              position: "absolute",
              top: 0,
              bottom: "50%",
              left: SPINE_W / 2 - 1,
              width: 2,
              backgroundColor: spineLineColor(
                true,
                props.overlay,
                prevStepId(),
                node()?.step.id,
                props.isRunning,
              ),
            }}
          />
        </If>

        <If when={showBottomSpine()}>
          <View
            style={{
              position: "absolute",
              top: "50%",
              bottom: 0,
              left: SPINE_W / 2 - 1,
              width: 2,
              backgroundColor: spineLineColor(
                true,
                props.overlay,
                node()?.step.id,
                nextStepId(),
                props.isRunning,
              ),
            }}
          />
        </If>

        {/* Terminal stop ring vs standard numbered node circle */}
        <View
          style={{
            width: 18,
            height: 18,
            borderRadius: node()?.isTerminal ? 5 : 9,
            borderWidth: node()?.isTerminal ? 2 : 1,
            borderColor: node()?.isTerminal
              ? colors.accent
              : props.hasError
                ? colors.danger
                : props.selected
                  ? colors.info
                  : alpha(colors.text, 0.2),
            backgroundColor: nodeCircleFill(),
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Text
            style={{
              fontFamily: mono,
              fontSize: 10,
              fontWeight: "600",
              color: nodeCircleTextColor(),
              fontVariant: ["tabular-nums"],
            }}
          >
            {String(idx() + 1)}
          </Text>
        </View>
      </View>

      {/* 4. Forward branch / jump connector lanes */}
      <Each of={forwardCols()} key={(l) => String(l)}>
        {(lane) => {
          const exiting = () =>
            g().forwardEdges.find(
              (e) => e.lane === lane() && e.fromIndex === idx(),
            );
          const arriving = () =>
            g().forwardEdges.find(
              (e) => e.lane === lane() && e.toIndex === idx(),
            );
          const passing = () =>
            g().forwardEdges.filter((e) => {
              if (e.lane !== lane()) return false;
              const end = e.toIndex === "output" ? g().nodes.length : e.toIndex;
              return e.fromIndex < idx() && idx() < end;
            });

          const passingColor = () => {
            const list = passing();
            if (list.length === 0) return null;
            const taken = list.find((e) => isFlowEdgeTaken(e, props.overlay));
            return edgeColor(taken ?? list[0], props.overlay, props.isRunning);
          };

          const forwardHorizColor = () => {
            if (lane() > maxForwardLane()) return null;
            const matches = rowForwardEdges().filter((e) => e.lane >= lane());
            if (matches.length === 0) return null;
            const taken = matches.find((e) => isFlowEdgeTaken(e, props.overlay));
            return edgeColor(taken ?? matches[0], props.overlay, props.isRunning);
          };

          return (
            <View style={{ width: FORWARD_LANE_W, position: "relative" }}>
              <If when={Boolean(passingColor())}>
                <View
                  style={{
                    position: "absolute",
                    top: 0,
                    bottom: 0,
                    left: FORWARD_LANE_W / 2 - 1,
                    width: 2,
                    backgroundColor: passingColor()!,
                  }}
                />
              </If>

              <If when={Boolean(exiting())}>
                <View
                  style={{
                    position: "absolute",
                    top: "50%",
                    marginTop: -1,
                    bottom: 0,
                    left: FORWARD_LANE_W / 2 - 1,
                    width: 2,
                    backgroundColor: edgeColor(exiting()!, props.overlay, props.isRunning),
                  }}
                />
              </If>

              <If when={Boolean(arriving())}>
                <View
                  style={{
                    position: "absolute",
                    top: 0,
                    bottom: "50%",
                    marginBottom: -1,
                    left: FORWARD_LANE_W / 2 - 1,
                    width: 2,
                    backgroundColor: edgeColor(arriving()!, props.overlay, props.isRunning),
                  }}
                />
              </If>

              <If when={Boolean(forwardHorizColor())}>
                <View
                  style={{
                    position: "absolute",
                    top: "50%",
                    marginTop: -1,
                    height: 2,
                    left: 0,
                    ...(lane() < maxForwardLane()
                      ? { right: 0 }
                      : { width: FORWARD_LANE_W / 2 + 1 }),
                    backgroundColor: forwardHorizColor()!,
                  }}
                />
              </If>
            </View>
          );
        }}
      </Each>
    </View>
  );
}

/** Compact Loop Budget strip rendered on steps participating in a loop back-edge. */
export function LoopBudgetBanner(props: {
  labelEn: string;
  labelZh: string;
  testID?: string;
  active?: boolean;
}) {
  return (
    <View
      testID={props.testID}
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 5,
        paddingHorizontal: 7,
        paddingVertical: 2,
        borderRadius: corner.badge,
        borderCurve: "continuous",
        backgroundColor: props.active ? alpha(colors.up, 0.14) : alpha(colors.warn, 0.12),
      }}
    >
      <Icon
        name="refresh"
        size={11}
        tint={props.active ? colors.up : colors.warn}
      />
      <Text
        style={{
          fontSize: 11.5,
          fontWeight: "500",
          color: props.active ? colors.up : colors.warn,
          numberOfLines: 1,
        }}
      >
        {L(props.labelEn, props.labelZh)}
      </Text>
    </View>
  );
}
