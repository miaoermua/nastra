import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { QueryCache, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { ApiClient, ApiClientProvider, isAuthError } from "@nastra/api";
import "./i18n";
import "./index.css";
import App from "./App";

// Same-origin by default (embedded in nastra-web); override for dev split.
const api = new ApiClient({ baseUrl: import.meta.env.VITE_API_BASE_URL ?? "" });

const queryClient = new QueryClient({
  defaultOptions: {
    queries: { retry: 1, refetchOnWindowFocus: false },
  },
  queryCache: new QueryCache({
    onError: (error) => {
      // Session expiry can happen on any query, not just the initial guard.
      if (isAuthError(error) && window.location.pathname !== "/login") {
        window.location.replace("/login");
      }
    },
  }),
});

const rootEl = document.getElementById("root");
if (!rootEl) throw new Error("#root not found");

createRoot(rootEl).render(
  <StrictMode>
    <ApiClientProvider client={api}>
      <QueryClientProvider client={queryClient}>
        <App />
      </QueryClientProvider>
    </ApiClientProvider>
  </StrictMode>,
);