import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AgentStudio } from "../components/AgentStudio";
import { studioSnapshot } from "./studioFixtures";

const hosts = vi.hoisted(() => ({ loaded: [] as string[] }));
vi.mock("../plugins/productionHost", () => {
  hosts.loaded.push("production");
  return {};
});
vi.mock("../plugins/fixtureHost", () => {
  hosts.loaded.push("fixture");
  return {};
});

const root = resolve(import.meta.dirname, "../../..");

afterEach(cleanup);

describe("the app without plugins", () => {
  it("ships no plugin or theme pack: the only ones in the repository are the conformance kit's fixtures", () => {
    const tracked = execFileSync("git", ["ls-files"], { cwd: root, encoding: "utf8" }).split("\n");
    const packs = tracked.filter((file) => /(?:^|\/)(?:plugin|theme)\.json$/.test(file));
    expect(packs.filter((file) => !file.startsWith("app/plugin-kit/fixtures/"))).toEqual([]);
    for (const name of ["tauri.conf.json", "tauri.macos.conf.json"]) {
      const config = JSON.parse(readFileSync(resolve(root, "app/src-tauri", name), "utf8"));
      expect(config.bundle?.resources, name).toBeUndefined();
    }
  });

  it("keeps plugins and the layouts they bring out of the introduction pages", () => {
    for (const page of ["README.md", "README.zh-CN.md", "docs/index.html", "docs/index.md", "docs/llms.txt"]) {
      expect(readFileSync(resolve(root, page), "utf8"), page).not.toMatch(/plug-?in|插件|外掛|studio/i);
    }
  });

  it("draws the Studio with the built-in room and never loads a plugin host", async () => {
    const view = render(<AgentStudio mode="room" snapshot={studioSnapshot()} motion={false} onSelect={() => undefined} />);
    await new Promise((done) => setTimeout(done, 50));
    expect(view.container.querySelector("canvas")).not.toBeNull();
    expect(view.container.querySelector("iframe")).toBeNull();
    expect(screen.queryByText(/plugin/i)).toBeNull();
    expect(hosts.loaded).toEqual([]);
  });
});
