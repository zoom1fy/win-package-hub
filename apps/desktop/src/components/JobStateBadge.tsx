import type { BatchStateDto, JobStateDto } from "../bindings";
import { useT } from "../lib/i18n";
import {
  batchStateLabel,
  batchStateTone,
  jobStateLabel,
  jobStateTitle,
  jobStateTone,
} from "../lib/jobLabels";
import { jobStateKind } from "../stores/jobs";
import { Badge } from "./Badge";
import { Spinner } from "./Spinner";

export function JobStateBadge({ state }: { state: JobStateDto }) {
  const t = useT();
  const title = jobStateTitle(t, state);
  return (
    <Badge tone={jobStateTone(state)} size="md" title={title}>
      {jobStateKind(state) === "waiting_for_elevation" ? (
        <Spinner size={11} label={null} />
      ) : null}
      {jobStateLabel(t, state)}
    </Badge>
  );
}

export function BatchStateBadge({ state }: { state: BatchStateDto }) {
  const t = useT();
  return (
    <Badge tone={batchStateTone(state)} size="md">
      {batchStateLabel(t, state)}
    </Badge>
  );
}
