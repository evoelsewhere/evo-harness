import path from "node:path";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig, type Plugin } from "vite";

const host = process.env.TAURI_DEV_HOST;

/** Each page's startup module: it mounts that page's app. */
const STARTUP = ["src/main.tsx", "src/mates/main.tsx", "src/quick-entry/main.tsx"];

/**
 * Fails the build when a page could load another page's startup module.
 * Code shared between pages can be hoisted into a chunk that also holds a
 * startup module; loading that chunk mounts the other page's app (Customize
 * once brought Evo Mates up in the main window).
 */
function onePagePerWindow(): Plugin {
  return {
    name: "evo-one-page-per-window",
    apply: "build",
    generateBundle(_, bundle) {
      const chunks = new Map(
        Object.values(bundle)
          .filter((item) => item.type === "chunk")
          .map((chunk) => [chunk.fileName, chunk]),
      );
      const startupOf = (fileName: string) => {
        const ids = chunks.get(fileName)?.moduleIds ?? [];
        return STARTUP.find((startup) => ids.some((id) => id.replaceAll("\\", "/").endsWith(`/${startup}`)));
      };
      for (const entry of chunks.values()) {
        if (!entry.isEntry) continue;
        // Every chunk this page can load, now or later.
        const seen = new Set<string>();
        const queue = [entry.fileName];
        while (queue.length > 0) {
          const name = queue.pop()!;
          if (seen.has(name)) continue;
          seen.add(name);
          const chunk = chunks.get(name);
          if (chunk) queue.push(...chunk.imports, ...chunk.dynamicImports);
        }
        const own = [...seen].map(startupOf).filter((startup) => startup !== undefined);
        const pages = new Set(own);
        if (pages.size > 1) {
          const holders = [...seen].filter((name) => startupOf(name)).join(", ");
          this.error(`${entry.fileName} can load the startup of ${[...pages].join(" and ")} (${holders})`);
        }
      }
    },
  };
}

// Tauri expects a fixed dev port and leaves the terminal output to cargo.
export default defineConfig({
  plugins: [react(), tailwindcss(), onePagePerWindow()],
  resolve: {
    alias: {
      "@": path.resolve(import.meta.dirname, "./src"),
    },
  },
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host ? { protocol: "ws", host, port: 1421 } : undefined,
    watch: { ignored: ["**/src-tauri/**"] },
  },
  envPrefix: ["VITE_", "TAURI_ENV_*"],
  build: {
    // Tauri's webviews: WebView2 (Chromium) on Windows, WebKit on macOS/Linux.
    target: process.env.TAURI_ENV_PLATFORM === "windows" ? "chrome105" : "safari15",
    minify: !process.env.TAURI_ENV_DEBUG,
    sourcemap: !!process.env.TAURI_ENV_DEBUG,
    rollupOptions: {
      input: {
        main: path.resolve(import.meta.dirname, "index.html"),
        // The quick entry box: its own small page (docs/features/quick-entry, NFR-1).
        "quick-entry": path.resolve(import.meta.dirname, "quick-entry.html"),
        // Evo Mates: the second front end's window (docs/features/evo-mates, FR-1; ADR 0028).
        mates: path.resolve(import.meta.dirname, "mates.html"),
      },
    },
  },
});
