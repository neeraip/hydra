/**
 * @vitest-environment jsdom
 *
 * The "network changed since the last run" issue after a restart, when the
 * session has marked no edit and only the saved record knows.
 */
import { renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const world = vi.hoisted(() => ({
  scenarioId: null as string | null,
  base: "simulated",
  scenario: "simulated",
}));

vi.mock("./AppContext", () => {
  const noop = () => {};
  return {
    useAppState: () => ({
      bumpProjects: noop,
      bumpScenarios: noop,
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
});
