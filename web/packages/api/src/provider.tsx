import { createContext, useContext, type ReactNode } from "react";
import { ApiClient } from "./client";

const ApiClientContext = createContext<ApiClient | null>(null);

/**
 * The shell creates one ApiClient (base URL from env) and modules consume it
 * through this context, so modules never read build-time env vars themselves.
 */
export function ApiClientProvider({
  client,
  children,
}: {
  client: ApiClient;
  children: ReactNode;
}): ReactNode {
  return <ApiClientContext.Provider value={client}>{children}</ApiClientContext.Provider>;
}

export function useApiClient(): ApiClient {
  const client = useContext(ApiClientContext);
  if (!client) {
    throw new Error("useApiClient must be used within ApiClientProvider");
  }
  return client;
}