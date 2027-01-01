import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  optimizeDeps: {
    // Workspace packages ship TypeScript sources consumed directly by Vite.
    exclude: [
      "@nastra/api",
      "@nastra/ui",
      "@nastra/services",
      "@nastra/logs",
      "@nastra/logs/nav",
      "@nastra/files",
      "@nastra/settings",
      "@nastra/settings/store",
      "@nastra/settings/nav",
    ],
  },
  server: {
    // Dev proxy to a locally running nastra-web; override target if needed.
    proxy: {
      "/api": { target: "http://127.0.0.1:8421", changeOrigin: true },
    },
  },
});