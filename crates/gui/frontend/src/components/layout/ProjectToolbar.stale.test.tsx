/**
 * @vitest-environment jsdom
 *
 * A target whose saved record says its results are stale, in the toolbar.
 *
 * The toolbar used to copy that record into the session's edited marker, with
 * the time it happened to read it. Reading it again during a run made an old
 * edit look newer than the run, so the marker outlived a run that had
 * answered it.
 */
import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ScenarioDto } from "../../hooks";

const world = vi.hoisted(() => ({
  state: "stale",
  scenarioId: null as string | null,
  scenarios: [] as unknown[],
}));

vi.mock("../../AppContext", () => ({
  useActiveProject: () => ({
    project: { id: "p1", name: "Town", state: world.state },
    engine: "wds",
  }),
  useAppState: () => ({
    activeScenarioId: world.scenarioId,
    setActiveScenarioId: () => {},
    scenariosVersion: 0,
    openRunModal: () => {},
    openScenariosModal: () => {},
  }),
}));
vi.mock("../../engine/registry", () => ({ engineComponents: () => ({}) }));
vi.mock("./UnitSystemPicker", () => ({ UnitSystemPicker: () => null }));
vi.mock("../../hooks/network", async (original) => ({
  ...(await original<typeof import("../../hooks/network")>()),
  listenNetworkChangedPayload: () => Promise.resolve(() => {}),
}));
vi.mock("../../hooks", async (original) => ({
  ...(await original<typeof import("../../hooks")>()),
  useScenarios: () => world.scenarios,
}));

import {
  NetworkVersionProvider,
  useNetworkVersion,
} from "../../hooks/NetworkVersionContext";
import { ProjectToolbar } from "./ProjectToolbar";

const STALE_HINT = "Network edited since last run. Rerun simulation.";

let session: ReturnType<typeof useNetworkVersion>;
function Probe() {
  session = useNetworkVersion();
  return null;
}
function ui() {
  return (
    <NetworkVersionProvider>
      <Probe />
      <ProjectToolbar />
    </NetworkVersionProvider>
  );
}
function runButtonHint(): string | null {
  return (
    screen
      .getByText("Simulate")
      .closest("[data-tooltip]")
      ?.getAttribute("data-tooltip") ?? null
  );
}

beforeEach(() => {
  vi.useFakeTimers();
  world.state = "stale";
  world.scenarioId = null;
  world.scenarios = [];
});
afterEach(() => {
  vi.useRealTimers();
});

describe("ProjectToolbar with stale results on record", () => {
  it("offers a rerun with nothing edited in this session", () => {
    render(ui());
    expect(runButtonHint()).toBe(STALE_HINT);
  });

  it("offers one for a stale scenario over a current base model", () => {
    const row: ScenarioDto = {
      id: "s1",
      projectId: "p1",
      parentScenarioId: null,
      name: "Storm",
      state: "stale",
    };
    world.state = "simulated";
    world.scenarios = [row];
    world.scenarioId = "s1";
    render(ui());
    expect(runButtonHint()).toBe(STALE_HINT);
  });

  it("drops the warning once a run started before it was read finishes", () => {
    vi.setSystemTime(30_000);
    const { rerender } = render(ui());
    // The run started at 20, the record was read again at 30.
    act(() => session.clearEdited("p1", null, 20));
    world.state = "simulated";
    rerender(ui());
    expect(runButtonHint()).not.toBe(STALE_HINT);
  });
});
