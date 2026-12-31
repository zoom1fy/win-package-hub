import { useNavigate } from "react-router-dom";
import { useUiStore } from "../../stores/ui";

/**
 * Returns a callback that switches to Activity → "Активные" and opens the job log
 * panel, so the target `JobCard` expands its log and scrolls into view.
 */
export function useOpenJobInActivity(): (jobId: string) => void {
  const navigate = useNavigate();
  return (jobId: string) => {
    const ui = useUiStore.getState();
    ui.setActivityTab("active");
    ui.openLog(jobId);
    navigate("/activity");
  };
}
