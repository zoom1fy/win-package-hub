import { QueryClientProvider, type QueryClient } from "@tanstack/react-query";
import { render, type RenderResult } from "@testing-library/react";
import type { ReactElement } from "react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { createQueryClient } from "../lib/queryClient";

export interface RenderWithProvidersOptions {
  /** Initial route when the router is enabled (default `/`). */
  route?: string;
  /** Wrap in a `MemoryRouter` (default `true`). */
  withRouter?: boolean;
  /** Provide a pre-populated QueryClient. */
  queryClient?: QueryClient;
}

export interface RenderWithProvidersResult extends RenderResult {
  queryClient: QueryClient;
}

/** Renders UI inside a fresh TanStack Query client and a MemoryRouter. */
export function renderWithProviders(
  ui: ReactElement,
  options: RenderWithProvidersOptions = {},
): RenderWithProvidersResult {
  const { route = "/", withRouter = true, queryClient = createQueryClient() } = options;
  const content = withRouter ? (
    <MemoryRouter initialEntries={[route]}>
      <Routes>
        <Route path="*" element={ui} />
      </Routes>
    </MemoryRouter>
  ) : (
    ui
  );
  const result = render(
    <QueryClientProvider client={queryClient}>{content}</QueryClientProvider>,
  );
  return { ...result, queryClient };
}
