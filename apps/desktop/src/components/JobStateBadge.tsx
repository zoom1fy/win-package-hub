import type { BatchStateDto, JobStateDto } from "../bindings";
import { useT } from "../lib/i18n";
import { batchStateLabel, batchStateTone, jobStateLabel, jobStateTone } from "../lib/jobLabels";
import { Badge } from "./Badge";

export function JobStateBadge({ state }: { state: JobStateDto }) {
  const t = useT();
  return (
    <Badge tone={jobStateTone(state)} size="md">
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
