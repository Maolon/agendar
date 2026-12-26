import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

export default defineConfig(({ command }) => {
  if (command === "serve" && process.env.VITE_AGENDAR_FIXTURES === undefined) {
    process.env.VITE_AGENDAR_FIXTURES = "1";
  }
  return {
    plugins: [react()],
    clearScreen: false,
    server: {
      port: 1420,
      strictPort: true,
      host: "localhost",
      hmr: { port: 1420 },
    },
    build: {
      target: "es2022",
      sourcemap: false,
    },
  };
});
