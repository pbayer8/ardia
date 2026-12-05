import { tabDatabase } from "../store/database";
import { countUsage } from "../telemetry/telemetry";
import { createHistoryLog, type HistoryLog } from "./historyLog";

let log: HistoryLog | null = null;

export const history = (): HistoryLog => (log ??= createHistoryLog(tabDatabase(), { onReread: () => countUsage("history_rereads") }));
