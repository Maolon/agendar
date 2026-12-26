import { describe, expect, it } from "vitest";
import { FallbackWatchdog } from "../plugins/fallback";
import { fallbackNotice, PLUGIN_NOTICES } from "../plugins/notices";
import { HangSentinel, type SentinelStorage } from "../plugins/sentinel";

class MemoryStorage implements SentinelStorage {
  values = new Map<string, string>();
  getItem(key: string) { return this.values.get(key) ?? null; }
  setItem(key: string, value: string) { this.values.set(key, value); }
  removeItem(key: string) { this.values.delete(key); }
}

describe("hang sentinel", () => {
  it("arms at mount, clears after 10 s healthy, and stays clear on clean dispose/shutdown", () => {
    const storage = new MemoryStorage();
    const sentinel = new HangSentinel(storage);
    expect(sentinel.mount("digest-a", 0)).toBe("armed");
    expect(storage.values.size).toBe(1);
    sentinel.healthy(9999);
    expect(storage.values.size).toBe(1);
    sentinel.healthy(10_000);
    expect(storage.values.size).toBe(0);

    sentinel.mount("digest-a", 20_000);
    sentinel.cleanDispose();
    const restarted = new HangSentinel(storage);
    expect(restarted.mount("digest-a", 30_000)).toBe("armed");
    restarted.cleanShutdown();
    expect(storage.values.size).toBe(0);
  });

  it("keeps a crashed digest off across restarts until Try again", () => {
    const storage = new MemoryStorage();
    expect(new HangSentinel(storage).mount("digest-a", 0)).toBe("armed");
    const restarted = new HangSentinel(storage);
    expect(restarted.mount("digest-a", 50_000)).toBe("found");
    restarted.tryAgain(60_000);
    expect(storage.values.size).toBe(1);
    restarted.cleanDispose();
    expect(new HangSentinel(storage).mount("digest-a", 70_000)).toBe("armed");
  });
});

describe("fallback watchdog", () => {
  it("tears down after 3 s without ready or a frame", () => {
    const waiting = new FallbackWatchdog(0);
    expect(waiting.check(2999)).toBe("running");
    expect(waiting.check(3000)).toBe("teardown");

    const noFrame = new FallbackWatchdog(0);
    noFrame.ready(0);
    noFrame.expectFrame(0);
    expect(noFrame.check(2999)).toBe("sprites");
    expect(noFrame.check(3000)).toBe("teardown");
  });

  it("draws sprites after 0.5 s, resets on a frame and stays off after a fatal failure", () => {
    const watchdog = new FallbackWatchdog(0);
    watchdog.ready(0);
    watchdog.expectFrame(0);
    expect(watchdog.check(499)).toBe("running");
    expect(watchdog.check(500)).toBe("sprites");
    watchdog.frame(1000);
    expect(watchdog.check(1499)).toBe("running");
    watchdog.expectFrame(1000);
    expect(watchdog.check(1500)).toBe("sprites");
    expect(watchdog.fail()).toBe("teardown");
    expect(watchdog.check(1500)).toBe("teardown");
  });

  it("never times out idle/parked mounts and pauses only an outstanding frame", () => {
    const idle = new FallbackWatchdog(0);
    idle.ready(0);
    expect(idle.check(60_000)).toBe("running");
    idle.expectFrame(0);
    idle.pauseFrames();
    expect(idle.check(60_000)).toBe("running");
    idle.resumeFrames(60_000);
    expect(idle.check(62_999)).toBe("sprites");
    expect(idle.check(63_000)).toBe("teardown");
  });
});

describe("fallback notices", () => {
  it("is silent with no plugin and terse for changes, verification and teardown", () => {
    for (const language of ["en", "zh-Hans", "zh-Hant"] as const) {
      expect(fallbackNotice("none", language)).toBeNull();
      expect(fallbackNotice("platform", language)).toBeNull();
      expect(fallbackNotice("verification", language)).toBe(PLUGIN_NOTICES[language].verification);
      expect(fallbackNotice("changed", language)).toBe(PLUGIN_NOTICES[language].changed);
      expect(fallbackNotice("hang", language)).toBe(PLUGIN_NOTICES[language].off);
      expect(fallbackNotice("parked", language)).toBe(PLUGIN_NOTICES[language].off);
    }
    for (const copy of [PLUGIN_NOTICES["zh-Hans"], PLUGIN_NOTICES["zh-Hant"]]) {
      expect(copy.off).toContain("agent");
      expect(copy.changed).toContain("agent");
      expect(copy.verification).toContain("agent");
    }
  });
});
