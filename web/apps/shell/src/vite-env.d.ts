/// <reference types="vite/client" />

interface ImportMetaEnv {
  /** API base URL, e.g. "https://nas.example:8421". Empty means same-origin. */
  readonly VITE_API_BASE_URL?: string;
}

interface ImportMeta {
  readonly env: ImportMetaEnv;
}