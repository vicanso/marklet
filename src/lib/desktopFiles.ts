import { writeFile } from "fs/promises";
import {
  FileDialog,
  isAvailable as desktopAvailable,
  moveToTrash,
  openPath,
  revealPath,
} from "nsh/desktop";
import { L } from "./i18n";
import { pushToast } from "../ui";

/** Join a base directory path and relative path using the base path's separator style. */
export function joinLocalPath(baseDir: string, relativePath: string): string {
  const sep = baseDir.includes("\\") ? "\\" : "/";
  const trimmedBase = baseDir.replace(/[\\/]+$/, "");
  const normalizedRel = relativePath.replace(/^[\\/]+/, "").replace(/[\\/]+/g, sep);
  return trimmedBase ? `${trimmedBase}${sep}${normalizedRel}` : normalizedRel;
}

/** Open the native cross-platform folder picker dialog and return the chosen path, or `null`. */
export async function pickWorkspaceDirectory(title?: string): Promise<string | null> {
  if (!desktopAvailable) return null;
  return await FileDialog.openFolder({
    title: title ?? L("Select Marklet Workspace Directory", "选择 Marklet 工作区目录"),
  });
}

/** Show a local file or directory in the OS file manager (Finder / File Explorer). */
export async function revealLocalPath(path: string): Promise<boolean> {
  if (!desktopAvailable) return false;
  try {
    const trimmed = path.trim();
    if (!trimmed) throw new Error("revealPath requires a non-empty path");
    await revealPath(trimmed);
    return true;
  } catch (err) {
    pushToast({
      title: L("Failed to reveal in file manager", "无法在文件管理器中显示"),
      description: err instanceof Error ? err.message : String(err),
      tone: "danger",
    });
    return false;
  }
}

/** Open a local file or directory using the system default application. */
export async function openLocalPath(path: string): Promise<boolean> {
  if (!desktopAvailable) return false;
  try {
    const trimmed = path.trim();
    if (!trimmed) throw new Error("openPath requires a non-empty path");
    await openPath(trimmed);
    return true;
  } catch (err) {
    pushToast({
      title: L("Failed to open path externally", "无法使用外部应用打开"),
      description: err instanceof Error ? err.message : String(err),
      tone: "danger",
    });
    return false;
  }
}

/** Move a local file or directory to the system Trash / Recycle Bin. */
export async function trashLocalPath(path: string): Promise<boolean> {
  if (!desktopAvailable) return false;
  try {
    const trimmed = path.trim();
    if (!trimmed) throw new Error("moveToTrash requires a non-empty path");
    await moveToTrash(trimmed);
    return true;
  } catch (err) {
    pushToast({
      title: L("Failed to move to Trash", "移到废纸篓失败"),
      description: err instanceof Error ? err.message : String(err),
      tone: "danger",
    });
    return false;
  }
}

/** Open a native save dialog and write UTF-8 text content to the chosen destination path. */
export async function exportTextWithSaveDialog(opts: {
  fileName: string;
  title?: string;
  directory?: string | null;
  content: string;
}): Promise<string | null> {
  if (!desktopAvailable) return null;
  try {
    const dest = await FileDialog.saveFile({
      title: opts.title ?? L("Export Markdown Copy", "导出 Markdown 副本"),
      fileName: opts.fileName,
      directory: opts.directory ?? undefined,
      filters: [{ name: "Markdown", extensions: ["md", "markdown"] }],
    });
    if (!dest) return null;
    await writeFile(dest, opts.content);
    pushToast({
      title: L("Exported Markdown copy", "已导出 Markdown 副本"),
      description: dest,
      tone: "info",
      timeoutMs: 2600,
    });
    return dest;
  } catch (err) {
    pushToast({
      title: L("Export failed", "导出失败"),
      description: err instanceof Error ? err.message : String(err),
      tone: "danger",
    });
    return null;
  }
}
