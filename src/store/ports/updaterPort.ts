import type {
  AppUpdate,
  DownloadUpdateOptions,
  ShellInfo,
  UpdateCheckOptions,
  UpdateProgress,
} from "nsh/updater";

export type { AppUpdate, DownloadUpdateOptions, ShellInfo, UpdateCheckOptions, UpdateProgress };

/**
 * Seam isolating `nsh/updater` native self-update primitives so store logic and UI
 * components can be tested deterministically with `FakeUpdaterAdapter`.
 */
export interface UpdaterPort {
  shellInfo(): ShellInfo;
  checkForUpdate(options?: UpdateCheckOptions | null): Promise<AppUpdate | null>;
  downloadUpdate(
    onProgress?: ((progress: UpdateProgress) => void) | null,
    options?: DownloadUpdateOptions | null,
  ): Promise<void>;
  installOnQuit(): Promise<void>;
  installAndRestart(): Promise<void>;
}
