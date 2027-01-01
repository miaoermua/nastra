import { useQuery } from "@tanstack/react-query";
import { ApiError, type ErrorCode } from "@nastra/api";

/** Repository the changelog page reads releases from. */
export const NASTRA_REPO = { owner: "miaoermua", repo: "nastra" } as const;

/** Human-facing releases page, used for links and the error state. */
export const RELEASES_PAGE_URL = `https://github.com/${NASTRA_REPO.owner}/${NASTRA_REPO.repo}/releases`;

/** One GitHub release, reduced to the fields the changelog page shows. */
export interface GitHubRelease {
  id: number;
  tag_name: string;
  name: string | null;
  body: string | null;
  html_url: string;
  published_at: string | null;
  prerelease: boolean;
  draft: boolean;
}

async function fetchReleases(signal?: AbortSignal): Promise<GitHubRelease[]> {
  const response = await fetch(
    `https://api.github.com/repos/${NASTRA_REPO.owner}/${NASTRA_REPO.repo}/releases?per_page=20`,
    { headers: { Accept: "application/vnd.github+json" }, signal },
  );
  if (!response.ok) {
    const code: ErrorCode =
      response.status === 403 || response.status === 429
        ? "RATE_LIMITED"
        : response.status === 404
          ? "SERVICE_NOT_FOUND"
          : "INTERNAL";
    throw new ApiError(code, `GitHub responded with ${response.status}`, response.status, "");
  }
  const data: unknown = await response.json();
  if (!Array.isArray(data)) return [];
  return (data as GitHubRelease[]).filter((release) => !release.draft);
}

/**
 * Public GitHub releases of the Nastra repository. Nothing is fetched until
 * `enabled` is true (the changelog view), and a successful response is reused
 * for five minutes so switching views does not spend the anonymous rate limit.
 */
export function useGitHubReleases(enabled: boolean) {
  return useQuery({
    queryKey: ["github", "releases", NASTRA_REPO.owner, NASTRA_REPO.repo],
    queryFn: ({ signal }) => fetchReleases(signal),
    enabled,
    staleTime: 5 * 60 * 1000,
    retry: 1,
  });
}
