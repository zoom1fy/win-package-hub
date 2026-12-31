import { HashRouter, Navigate, Route, Routes } from "react-router-dom";
import { AppLayout } from "./app/AppLayout";
import { BootstrapErrorScreen, BootstrapSplash } from "./app/BootstrapScreens";
import { useAppBootstrap } from "./app/useAppBootstrap";
import { ActivityPage } from "./features/activity/ActivityPage";
import { DiscoverPage } from "./features/discover/DiscoverPage";
import { InstalledPage } from "./features/installed/InstalledPage";
import { ProviderGate } from "./features/onboarding/ProviderGate";
import { SettingsPage } from "./features/settings/SettingsPage";
import { SourcesPage } from "./features/sources/SourcesPage";
import { UpdatesPage } from "./features/updates/UpdatesPage";

/**
 * Root component: runs the bootstrap sequence (events -> snapshot -> ui_ready) and
 * renders the hash-routed application shell once the snapshot has been applied.
 */
export default function App() {
  const bootstrap = useAppBootstrap();

  if (bootstrap.phase === "loading") {
    return <BootstrapSplash />;
  }
  if (bootstrap.phase === "error") {
    return <BootstrapErrorScreen error={bootstrap.error} onRetry={bootstrap.retry} />;
  }

  return (
    <HashRouter>
      <Routes>
        <Route element={<AppLayout />}>
          <Route index element={<Navigate to="/discover" replace />} />
          <Route
            path="discover"
            element={
              <ProviderGate>
                <DiscoverPage />
              </ProviderGate>
            }
          />
          <Route
            path="installed"
            element={
              <ProviderGate>
                <InstalledPage />
              </ProviderGate>
            }
          />
          <Route
            path="updates"
            element={
              <ProviderGate>
                <UpdatesPage />
              </ProviderGate>
            }
          />
          <Route path="activity" element={<ActivityPage />} />
          <Route path="sources" element={<SourcesPage />} />
          <Route path="settings" element={<SettingsPage />} />
          <Route path="*" element={<Navigate to="/discover" replace />} />
        </Route>
      </Routes>
    </HashRouter>
  );
}
