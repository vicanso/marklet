import type { IconName } from "../../ui";

/** Normalizes panel frontmatter icon names to supported Lucide role icons. */
export function safePanelIcon(raw?: string | null): IconName {
  switch (raw) {
    case "activity":
    case "alert":
    case "bookmark":
    case "bot":
    case "brain":
    case "chart":
    case "clock":
    case "document":
    case "gauge":
    case "globe":
    case "layers":
    case "panel-right":
    case "plug":
    case "search":
    case "server":
    case "sliders":
    case "sparkles":
    case "steps":
    case "terminal":
    case "tools":
    case "workflow":
    case "zap":
      return raw;
    default:
      return "panel-right";
  }
}
