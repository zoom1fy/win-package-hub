// Localised labels and colour tones for job/batch states and actions.

import type {
  BatchStateDto,
  JobActionDto,
  JobStateDto,
  PhaseDto,
} from "../bindings";
import type { IconName } from "../components/Icon";
import type { MessageKey, Translator } from "./i18n";
import { jobStateKind, type JobStateKind } from "../stores/jobs";

export type UiTone = "neutral" | "accent" | "info" | "success" | "warning" | "danger";

const JOB_STATE_KEYS: Record<JobStateKind, MessageKey> = {
  queued: "job.state.queued",
  waiting_for_elevation: "job.state.waiting_for_elevation",
  running: "job.state.running",
  cancelling: "job.state.cancelling",
  succeeded: "job.state.succeeded",
  failed: "job.state.failed",
  cancelled: "job.state.cancelled",
  interrupted: "job.state.interrupted",
};

export function jobStateLabel(t: Translator, state: JobStateDto): string {
  return t(JOB_STATE_KEYS[jobStateKind(state)]);
}

/** Tooltip explaining a state in more detail (`undefined` when the label is enough). */
export function jobStateTitle(t: Translator, state: JobStateDto): string | undefined {
  if (typeof state !== "string") {
    return state.interrupted.reason === "helper_lost"
      ? t("job.state.interrupted.helper_lost")
      : undefined;
  }
  if (state === "waiting_for_elevation") return t("job.state.waiting_for_elevation.hint");
  return undefined;
}

export function jobStateTone(state: JobStateDto): UiTone {
  switch (jobStateKind(state)) {
    case "queued":
      return "neutral";
    case "waiting_for_elevation":
      return "warning";
    case "running":
      return "info";
    case "cancelling":
      return "warning";
    case "succeeded":
      return "success";
    case "failed":
      return "danger";
    case "cancelled":
      return "neutral";
    case "interrupted":
      return "warning";
  }
}

/** States in which the backend accepts a cancel request. */
export function canCancelJob(state: JobStateDto): boolean {
  const kind = jobStateKind(state);
  return kind === "queued" || kind === "waiting_for_elevation" || kind === "running";
}

const ACTION_KEYS: Record<JobActionDto, MessageKey> = {
  install: "job.action.install",
  uninstall: "job.action.uninstall",
  upgrade: "job.action.upgrade",
  pin: "job.action.pin",
  export: "job.action.export",
  import: "job.action.import",
  refresh_sources: "job.action.refresh_sources",
};

export function jobActionLabel(t: Translator, action: JobActionDto): string {
  return t(ACTION_KEYS[action]);
}

export function jobActionIcon(action: JobActionDto): IconName {
  switch (action) {
    case "install":
      return "download";
    case "uninstall":
      return "trash";
    case "upgrade":
      return "arrow-up";
    case "pin":
      return "shield";
    case "export":
      return "arrow-right";
    case "import":
      return "folder";
    case "refresh_sources":
      return "refresh-cw";
  }
}

const PHASE_KEYS: Record<PhaseDto, MessageKey> = {
  preparing: "job.phase.preparing",
  downloading: "job.phase.downloading",
  installing: "job.phase.installing",
  finalizing: "job.phase.finalizing",
};

type ActionPhase = "install" | "uninstall" | "upgrade" | "other";

function actionPhase(action: JobActionDto | null | undefined): ActionPhase {
  switch (action) {
    case "install":
      return "install";
    case "uninstall":
      return "uninstall";
    case "upgrade":
      return "upgrade";
    default:
      return "other";
  }
}

const INSTALLING_KEYS: Record<ActionPhase, MessageKey> = {
  install: "job.phase.installing.install",
  uninstall: "job.phase.installing.uninstall",
  upgrade: "job.phase.installing.upgrade",
  other: "job.phase.installing.other",
};

const FINALIZING_KEYS: Record<ActionPhase, MessageKey> = {
  install: "job.phase.finalizing.install",
  uninstall: "job.phase.finalizing.uninstall",
  upgrade: "job.phase.finalizing.upgrade",
  other: "job.phase.finalizing.other",
};

/**
 * Localised phase label. `installing`/`finalizing` depend on the job action: for
 * uninstall the phase is «Удаление»/«Завершение удаления», for upgrade «Обновление»/
 * «Завершение обновления», for install «Установка»/«Завершение установки»; other
 * actions fall back to neutral «Выполнение»/«Завершение».
 */
export function jobPhaseLabel(
  t: Translator,
  phase: PhaseDto | null | undefined,
  action?: JobActionDto | null,
): string | null {
  if (!phase) return null;
  switch (phase) {
    case "installing":
      return t(INSTALLING_KEYS[actionPhase(action)]);
    case "finalizing":
      return t(FINALIZING_KEYS[actionPhase(action)]);
    default:
      return t(PHASE_KEYS[phase]);
  }
}

const BATCH_STATE_KEYS: Record<BatchStateDto, MessageKey> = {
  queued: "batch.state.queued",
  running: "batch.state.running",
  completed: "batch.state.completed",
  completed_with_errors: "batch.state.completed_with_errors",
  cancelled: "batch.state.cancelled",
};

export function batchStateLabel(t: Translator, state: BatchStateDto): string {
  return t(BATCH_STATE_KEYS[state]);
}

export function batchStateTone(state: BatchStateDto): UiTone {
  switch (state) {
    case "queued":
      return "neutral";
    case "running":
      return "info";
    case "completed":
      return "success";
    case "completed_with_errors":
      return "danger";
    case "cancelled":
      return "neutral";
  }
}
