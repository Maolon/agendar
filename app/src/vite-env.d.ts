/// <reference types="vite/client" />

interface ImportMetaEnv {
  readonly VITE_AGENDAR_FIXTURES?: string;
  readonly VITE_AGENDAR_MOCK_PLUGIN?: string;
  readonly VITE_AGENDAR_DEV_PLUGIN_FIXTURE?: string;
  readonly VITE_AGENDAR_DEV_PLUGIN_STAGE?: "atlas";
  readonly VITE_AGENDAR_DEV_PLUGIN_DIAGNOSTICS?: "1";
  readonly VITE_AGENDAR_DEV_PLUGIN_RETRY?: "1";
}

interface ImportMeta {
  readonly env: ImportMetaEnv;
}
