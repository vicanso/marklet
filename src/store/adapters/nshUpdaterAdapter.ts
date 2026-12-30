import {
  checkForUpdate,
  downloadUpdate,
  installAndRestart,
  installOnQuit,
  shellInfo,
} from "nsh/updater";
import type { UpdaterPort } from "../ports/updaterPort";

/** Production `UpdaterPort` backed by NSH's built-in `nsh/updater` module. */
export function createNshUpdaterAdapter(): UpdaterPort {
  return {
    shellInfo: () => shellInfo(),
    checkForUpdate: (options) => checkForUpdate(options),
    downloadUpdate: (onProgress, options) => downloadUpdate(onProgress, options),
    installOnQuit: () => installOnQuit(),
    installAndRestart: () => installAndRestart(),
  };
}
