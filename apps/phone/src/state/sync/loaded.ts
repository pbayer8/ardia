import { whenSettled } from "../../lib/passwords";
import { syncData, useSync } from "./store";

const SYNC_SETTLE_MS = 5_000;

export const syncLoaded = (within = SYNC_SETTLE_MS) => whenSettled(syncData, (data) => data.loaded, useSync.subscribe, within);
