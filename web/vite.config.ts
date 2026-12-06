import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [tailwindcss()],
  esbuild: {
    jsx: "automatic",
    jsxImportSource: "preact",
  },
  server: {
    proxy: {
      "/v1": "http://127.0.0.1:8766",
      "/sync": "http://127.0.0.1:8766",
      "/msync": "http://127.0.0.1:8766",
      "/health": "http://127.0.0.1:8766",
    },
  },
});
