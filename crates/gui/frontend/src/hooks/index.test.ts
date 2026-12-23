/**
 * Tests for the hooks barrel (hooks/index.ts) — exercises functions that
 * have logic independent of the Tauri runtime (fallback paths, default
 * values, etc.).
 *
 * The `@tauri-apps/api/core` module is mocked so `tryInvoke` either returns
 * `null` (simulating the non-Tauri browser path) or a controlled value.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// ── Mock @tauri-apps/api/core before any data/ imports ────────────────────────
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

// Import after mock is established.
import { invoke } from "@tauri-apps/api/core";
import {
  cancelRunQueue,
  enqueueRuns,
  fetchProjectsShared,
  getVersions,
  hasResults,
  type Project,
  projectHasNetwork,
  resultsOutOfDate,
  type SimParams,
  targetState,
  updateSimParams,
} from "./index";
import { formatIpcError, onIpcError, tryInvoke, tryInvokeOr } from "./ipc";

const mockInvoke = vi.mocked(invoke);

/** Make `isTauri()` return true for the current test. */
function stubTauriShell() {
  vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
}

beforeEach(() => {
  // Reset call history but don't change implementation between tests.
  mockInvoke.mockReset();
  // Default: behave as if outside Tauri (window.__TAURI_INTERNALS__ absent).
  // isTauri() reads `window`, which is `undefined` in the Node environment,
  // so tryInvoke will return null by default without any special setup.
});

afterEach(() => {
  vi.unstubAllGlobals();
});

// ── getVersions ───────────────────────────────────────────────────────────────

describe("getVersions", () => {
  it("returns fallback versions when not inside a Tauri shell", async () => {
    const result = await getVersions();
    expect(result.hydra).toBe("0.0.0");
    expect(result.app).toBe("0.0.0");
  });
});

// ── tryInvoke / onIpcError ────────────────────────────────────────────────────

describe("tryInvoke error reporting", () => {
  it("outside Tauri: resolves null without invoking or reporting", async () => {
    const handler = vi.fn();
    const off = onIpcError(handler);
    const result = await tryInvoke("list_projects");
    off();
    expect(result).toBeNull();
    expect(mockInvoke).not.toHaveBeenCalled();
    expect(handler).not.toHaveBeenCalled();
  });

  it("inside Tauri: a rejected command resolves null AND reports to onIpcError", async () => {
    stubTauriShell();
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    mockInvoke.mockRejectedValueOnce("db is corrupted");
    const handler = vi.fn();
    const off = onIpcError(handler);
    const result = await tryInvoke("list_projects");
    off();
    warn.mockRestore();
    expect(result).toBeNull();
    expect(handler).toHaveBeenCalledWith("list_projects", "db is corrupted");
  });

  it("unregistering the handler stops reporting", async () => {
    stubTauriShell();
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    mockInvoke.mockRejectedValueOnce("boom");
    const handler = vi.fn();
    onIpcError(handler)();
    await tryInvoke("list_projects");
    warn.mockRestore();
    expect(handler).not.toHaveBeenCalled();
  });
});

describe("tryInvokeOr", () => {
  it("outside Tauri: resolves the fallback without invoking", async () => {
    const result = await tryInvokeOr<string[]>("list_scenarios", undefined, []);
    expect(result).toEqual([]);
    expect(mockInvoke).not.toHaveBeenCalled();
  });

  it("inside Tauri: resolves the command's value when it succeeds", async () => {
    stubTauriShell();
    mockInvoke.mockResolvedValueOnce(["s1"]);
    const result = await tryInvokeOr<string[]>(
      "list_scenarios",
      { projectId: "p1" },
      [],
    );
    expect(result).toEqual(["s1"]);
    expect(mockInvoke).toHaveBeenCalledWith("list_scenarios", {
      projectId: "p1",
    });
  });

  it("inside Tauri: a rejected command resolves the fallback", async () => {
    stubTauriShell();
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    mockInvoke.mockRejectedValueOnce("boom");
    const result = await tryInvokeOr<boolean>("delete_scenario", {}, false);
    warn.mockRestore();
    expect(result).toBe(false);
  });

  it("a null command result maps to the fallback", async () => {
    stubTauriShell();
    mockInvoke.mockResolvedValueOnce(null);
    const result = await tryInvokeOr<number>("get_count", undefined, 7);
    expect(result).toBe(7);
  });
});

describe("formatIpcError", () => {
  it("unwraps Error messages and passes strings through", () => {
    expect(formatIpcError(new Error("nope"))).toBe("nope");
    expect(formatIpcError("plain string")).toBe("plain string");
    expect(formatIpcError({ code: 1 })).toBe('{"code":1}');
  });
});

// ── Mutating queue / sim-params commands propagate errors ─────────────────────

describe("mutating commands propagate backend errors", () => {
  it("enqueueRuns rejects when the backend command fails", async () => {
    stubTauriShell();
    mockInvoke.mockRejectedValueOnce("queue is locked");
    await expect(enqueueRuns("p1", [null])).rejects.toBe("queue is locked");
  });

  it("cancelRunQueue rejects when the backend command fails", async () => {
    stubTauriShell();
    mockInvoke.mockRejectedValueOnce("no such project");
    await expect(cancelRunQueue("p1")).rejects.toBe("no such project");
  });

  it("updateSimParams rejects when the backend command fails", async () => {
    stubTauriShell();
    mockInvoke.mockRejectedValueOnce("read-only filesystem");
    await expect(updateSimParams("p1", {} as SimParams)).rejects.toBe(
      "read-only filesystem",
    );
  });

  it("enqueueRuns rejects outside a Tauri shell (no silent no-op)", async () => {
    await expect(enqueueRuns("p1", [null])).rejects.toThrow(
      "Not running inside Tauri",
    );
  });
});

// ── list_projects dedup ───────────────────────────────────────────────────────

describe("fetchProjectsShared", () => {
  it("shares one in-flight list_projects invoke between concurrent callers", async () => {
    stubTauriShell();
    let resolve: (rows: unknown) => void = () => {};
    mockInvoke.mockImplementationOnce(
      () =>
        new Promise((r) => {
          resolve = r;
        }),
    );
    const a = fetchProjectsShared();
    const b = fetchProjectsShared();
    expect(mockInvoke).toHaveBeenCalledTimes(1);
    resolve([{ id: "p1" }]);
    const [ra, rb] = await Promise.all([a, b]);
    expect(ra).toEqual([{ id: "p1" }]);
    expect(rb).toBe(ra);
  });

  it("issues a fresh invoke once the previous fetch settled", async () => {
    stubTauriShell();
    mockInvoke.mockResolvedValueOnce([]);
    await fetchProjectsShared();
    mockInvoke.mockResolvedValueOnce([]);
    await fetchProjectsShared();
    expect(mockInvoke).toHaveBeenCalledTimes(2);
  });
});

// ── projectHasNetwork ────────────────────────────────────────────────────────

describe("projectHasNetwork", () => {
  const base: Project = {
    id: "p1",
    name: "Test",
    engine: "wds",
    scenarioCount: 0,
    state: "draft",
    modifiedLabel: "Just now",
    nodeCount: 0,
    linkCount: 0,
    sourceCrs: "EPSG:4326",
    insights: null,
    folderMissing: false,
  };

  it("is false for a project created without importing a model", () => {
    expect(projectHasNetwork(base)).toBe(false);
  });

  it("is false when there is no project at all", () => {
    expect(projectHasNetwork(null)).toBe(false);
  });

  it("is true once the project has elements", () => {
    expect(projectHasNetwork({ ...base, nodeCount: 2, linkCount: 1 })).toBe(
      true,
    );
  });

  it("counts links alone as a network", () => {
    // Defensive: a model that parses always has nodes, so this shape should
    // not occur — but reading it as "empty" would hide a real network.
    expect(projectHasNetwork({ ...base, linkCount: 1 })).toBe(true);
  });
});

// ── run state words ──────────────────────────────────────────────────────────

// The backend writes these words into the project and scenario records. Its
// side is `dto_state_stale_when_the_model_changed_since_the_run` in
// `commands/projects.rs`; a renamed word has to fail on both.
describe("the backend's word for results older than the model", () => {
  it("is 'stale', which still has results", () => {
    expect(hasResults("stale")).toBe(true);
    expect(hasResults("simulated")).toBe(true);
  });

  it("no other state has results", () => {
    for (const s of ["draft", "ready", "not-run", "running", "failed"]) {
      expect(hasResults(s)).toBe(false);
    }
    expect(hasResults(null)).toBe(false);
    expect(hasResults(undefined)).toBe(false);
  });

  it("is enough on its own to call results out of date", () => {
    // After a restart the session has marked nothing.
    expect(resultsOutOfDate(false, "stale")).toBe(true);
    expect(resultsOutOfDate(true, "simulated")).toBe(true);
    expect(resultsOutOfDate(false, "simulated")).toBe(false);
    expect(resultsOutOfDate(false, null)).toBe(false);
  });
});

describe("targetState", () => {
  const scenarios = [
    { id: "s1", state: "stale" },
    { id: "s2", state: "simulated" },
  ];

  it("reads the project's own state for the base model", () => {
    expect(targetState({ state: "simulated" }, scenarios, null)).toBe(
      "simulated",
    );
  });

  it("reads the scenario's state for a scenario, never the base model's", () => {
    expect(targetState({ state: "simulated" }, scenarios, "s1")).toBe("stale");
    expect(targetState({ state: "stale" }, scenarios, "s2")).toBe("simulated");
  });

  it("is null until the record has loaded", () => {
    expect(targetState(undefined, [], null)).toBeNull();
    expect(targetState({ state: "stale" }, [], "s1")).toBeNull();
  });
});
