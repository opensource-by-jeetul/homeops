import "@fontsource/ibm-plex-sans/400.css";
import "@fontsource/ibm-plex-sans/600.css";
import "@fontsource/ibm-plex-mono/400.css";
import "./styles/tokens.css";
import "./styles/app.css";

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { createBrowserRouter, RouterProvider } from "react-router";
import { AuthGate } from "./app/AuthGate";
import { Shell } from "./app/Shell";
import { Empty } from "./design-system";
import { Discovery } from "./features/discovery/Discovery";
import { Audit } from "./features/integrations/Audit";
import { Integrations } from "./features/integrations/Integrations";
import { ChangesFeed } from "./features/inventory/Changes";
import { EntityDetail } from "./features/inventory/EntityDetail";
import { Inventory } from "./features/inventory/Inventory";
import { Overview } from "./features/overview/Overview";
import { Topology } from "./features/topology/Topology";
import { ApiError } from "./lib/api";

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 10_000,
      refetchOnWindowFocus: true,
      // 4xx are answers, not glitches; retry only transient failures.
      retry: (n, err) => !(err instanceof ApiError && err.status < 500) && n < 2,
    },
  },
});

const router = createBrowserRouter([
  {
    element: <AuthGate>{(user) => <Shell user={user} />}</AuthGate>,
    children: [
      { index: true, element: <Overview /> },
      { path: "inventory", element: <Inventory /> },
      { path: "entities/:id", element: <EntityDetail /> },
      { path: "topology", element: <Topology /> },
      { path: "changes", element: <ChangesFeed /> },
      { path: "discovery", element: <Discovery /> },
      { path: "integrations", element: <Integrations /> },
      { path: "audit", element: <Audit /> },
      { path: "*", element: <Empty title="Not found">This page does not exist.</Empty> },
    ],
  },
]);

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>
  </StrictMode>,
);
