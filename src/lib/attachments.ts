export const MAX_IMAGE_ATTACHMENT_BYTES = 10 * 1024 * 1024;

export type { AttachmentPreviewResponse, SpooledAttachmentInfo } from "../store/protocolTypes";

const ATTACHMENT_PATH_RE =
  /(?:^|[\\/])attachments[\\/]([0-9a-f]{64}\.(?:png|jpg|webp|gif))$/i;
const ATTACHMENT_BARE_RE = /^([0-9a-f]{64}\.(?:png|jpg|webp|gif))$/i;

/** Extract `<sha256>.<ext>` when `raw` points into `<marklet_home>/attachments/` or is a canonical filename. */
export function extractAttachmentFilename(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const pathMatch = ATTACHMENT_PATH_RE.exec(trimmed);
  if (pathMatch) return pathMatch[1].toLowerCase();
  const bareMatch = ATTACHMENT_BARE_RE.exec(trimmed);
  if (bareMatch) return bareMatch[1].toLowerCase();
  return null;
}

/** Return true when `raw` is an inline base64 `data:image/...` URI. */
export function isDataImageUri(raw: string): boolean {
  return /^data:image\/[a-z0-9.+-]+;base64,/i.test(raw.trim());
}

/** Encode raw image bytes as a `data:<mime>;base64,...` URI (enforcing the 10 MiB limit). */
export function arrayBufferToDataUrl(buf: ArrayBuffer, mimeHint?: string): string {
  if (buf.byteLength === 0) {
    throw new Error("Empty image file");
  }
  if (buf.byteLength > MAX_IMAGE_ATTACHMENT_BYTES) {
    throw new Error("Image exceeds 10 MiB limit");
  }
  const mime =
    mimeHint && mimeHint.toLowerCase().startsWith("image/") ? mimeHint : "image/png";
  const b64 = Buffer.from(new Uint8Array(buf)).toString("base64");
  return `data:${mime};base64,${b64}`;
}

/** Convert an NSH/DOM `File` handle into a base64 `data:image/...` URI. */
export async function fileToDataUrl(file: File): Promise<string> {
  if (file.size > MAX_IMAGE_ATTACHMENT_BYTES) {
    throw new Error("Image exceeds 10 MiB limit");
  }
  const buf = await file.arrayBuffer();
  return arrayBufferToDataUrl(buf, file.type);
}
