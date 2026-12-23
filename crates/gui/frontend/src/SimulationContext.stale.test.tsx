/**
 * @vitest-environment jsdom
 *
 * The "results are out of date" issue after a restart, when the
 * session has marked no edit and only the saved record knows.
 */
import { cleanup, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const world = vi.hoisted(() => ({
  scenarioId: null as string | null,
  base: "simulated",
  scenario: "simulated",
  refetches: [] as string[],
}));

vi.mock("./AppContext", () => {
  return {
    useAppState: () => ({
      bumpProjects: () => world.refetches.push("projects"),
      bumpScenarios: () => world.refetches.push("scenarios"),
      projectsVersion: 0,
      scenariosVersion: 0,
      activeProjectId: "p1",
      activeScenarioId: world.scenarioId,
      networkLoadFailure: null,
    }),
  };
});

vi.mock("./hooks", async (original) => {
  const projects = [{ id: "p1", state: "" }];
  const scenarios = [{ id: "s1", state: "" }];
  return {
    ...(await original<typeof import("./hooks")>()),
    listenRunQueueUpdate: () => Promise.resolve(() => {}),
    listenSimulationProgress: () => Promise.resolve(() => {}),
    useProjects: () => {
      projects[0].state = world.base;
      return projects;
    },
    useScenarios: () => {
      scenarios[0].state = world.scenario;
      return scenarios;
    },
  };
});

import { SimulationProvider, useSimulation } from "./SimulationContext";

async function issueCodes(): Promise<string[]> {
  const { result } = renderHook(() => useSimulation(), {
    wrapper: SimulationProvider,
  });
  // Let the mount-time fetches settle before reading what they produced.
  await waitFor(() => expect(result.current.issues).toBeDefined());
  return result.current.issues.map((i) => i.code ?? "");
}

beforeEach(() => {
  world.scenarioId = null;
  world.base = "simulated";
  world.scenario = "simulated";
});

describe("the stale-results issue", () => {
  it("is raised for a base model whose record says stale", async () => {
    world.base = "stale";
    expect(await issueCodes()).toContain("RESULTS-STALE");
  });

  it("is raised for a scenario whose record says stale", async () => {
    world.scenarioId = "s1";
    world.scenario = "stale";
    expect(await issueCodes()).toContain("RESULTS-STALE");
  });

  it("is not raised for a current scenario over a stale base model", async () => {
    world.scenarioId = "s1";
    world.base = "stale";
    expect(await issueCodes()).not.toContain("RESULTS-STALE");
  });

  // A rain file is edited in another program, and nothing inside the app
  // happens when it is saved.
  it("is looked for again when the window is returned to", async () => {
    await issueCodes();
    world.refetches = [];
    window.dispatchEvent(new Event("focus"));
    expect(world.refetches).toEqual(["projects", "scenarios"]);
    cleanup();
    window.dispatchEvent(new Event("focus"));
    expect(world.refetches).toHaveLength(2);
  });
});
