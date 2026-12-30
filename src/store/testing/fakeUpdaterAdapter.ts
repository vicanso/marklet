import type {
  AppUpdate,
  DownloadUpdateOptions,
  ShellInfo,
  UpdateCheckOptions,
  UpdateProgress,
  UpdaterPort,
} from "../ports/updaterPort";

/** In-memory `UpdaterPort` test double with deterministic progress, cancellation, and error simulation. */
export class FakeUpdaterAdapter implements UpdaterPort {
  shellInfoResult: ShellInfo;
  nextUpdate: AppUpdate | null = null;
  checkHandler: ((options?: UpdateCheckOptions | null) => Promise<AppUpdate | null>) | null = null;
  downloadHandler:
    | ((
        onProgress?: ((progress: UpdateProgress) => void) | null,
        options?: DownloadUpdateOptions | null,
      ) => Promise<void>)
    | null = null;
  installOnQuitHandler: (() => Promise<void>) | null = null;
  installAndRestartHandler: (() => Promise<void>) | null = null;

  checkCalls: Array<UpdateCheckOptions | null | undefined> = [];
  downloadCalls = 0;
  installOnQuitCalls = 0;
  installAndRestartCalls = 0;

  constructor(shellInfo?: Partial<ShellInfo>) {
    this.shellInfoResult = {
      version: "0.2.0",
      build: 1,
      nshVersion: "0.11.1",
      packages: false,
      ...shellInfo,
    };
  }

  shellInfo(): ShellInfo {
    return { ...this.shellInfoResult };
  }

  async checkForUpdate(options?: UpdateCheckOptions | null): Promise<AppUpdate | null> {
    this.checkCalls.push(options);
    if (this.checkHandler) {
      return await this.checkHandler(options);
    }
    return this.nextUpdate ? { ...this.nextUpdate } : null;
  }

  async downloadUpdate(
    onProgress?: ((progress: UpdateProgress) => void) | null,
    options?: DownloadUpdateOptions | null,
  ): Promise<void> {
    this.downloadCalls += 1;
    const signal = options?.signal ?? null;
    if (signal?.aborted) {
      throw Object.assign(new Error("Download aborted"), {
        name: "AbortError",
        code: "ABORT_ERR",
      });
    }
    if (this.downloadHandler) {
      await this.downloadHandler(onProgress, options);
      return;
    }
    onProgress?.({ received: 500, total: 1000 });
    onProgress?.({ received: 1000, total: 1000 });
  }

  async installOnQuit(): Promise<void> {
    this.installOnQuitCalls += 1;
    if (this.installOnQuitHandler) {
      await this.installOnQuitHandler();
    }
  }

  async installAndRestart(): Promise<void> {
    this.installAndRestartCalls += 1;
    if (this.installAndRestartHandler) {
      await this.installAndRestartHandler();
    }
  }
}
