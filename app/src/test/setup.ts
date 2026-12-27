import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach } from "vitest";
import { clearVideoPreviewCache } from "../components/VideoPlayer";
import { clearAllMailDrafts } from "../state/mailDrafts";
import { clearLocalStore } from "../state/localStore";

afterEach(() => {
  cleanup();
  clearAllMailDrafts();
  clearVideoPreviewCache();
  clearLocalStore();
});
