import { QueryClient, type QueryClientConfig } from "@tanstack/react-query";

// Fresh QueryClient per call so tests stay isolated. Retries are disabled so
// failures surface immediately; pass `queryDefaults` to add per-test options.
export function makeQueryClient(
  queryDefaults: NonNullable<
    NonNullable<QueryClientConfig["defaultOptions"]>["queries"]
  > = {},
): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: { retry: false, ...queryDefaults },
      mutations: { retry: false },
    },
  });
}
