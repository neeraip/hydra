// @vitest-environment jsdom
/**
 * What the app is left saying after a model load settles.
 *
 * The real providers are mounted, with only the Tauri seams replaced,
 * because the defect was in how they meet: a failed load and an absent
 * model arrived as one answer, and the effect that read it cleared the
 * failure the IPC handler had just recorded.
 */
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

/** What `load_project_network` does for a target; `null` is the base. */
let backend: (scenarioId: string | null) => ArrayBuffer | Promise<ArrayBuffer>;
const loads: (string | null)[] = [];
/** What the import dialog answers; `null` is a cancelled dialog. */
let imported: object | null = null;

vi.mock("@tauri-apps/api/core", () => ({
  isTauri: () => true,
  transformCallback: () => 0,
  invoke: async (cmd: string, args?: { scenarioId?: string | null }) => {
    if (cmd === "list_projects")
      return [{ id: "p1", name: "P", engine: "wds" }];
    if (cmd === "open_and_load_network") return imported;
    if (cmd === "get_network_snapshot") return snapshot(true);
    if (cmd !== "load_project_network") return null;
    const scenarioId = args?.scenarioId ?? null;
    loads.push(scenarioId);
    return backend(scenarioId);
  },
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async () => () => {},
  emit: async () => {},
}));

import { AppProvider, useAppState } from "./AppContext";
import { CommandPalette } from "./components/modals/CommandPalette";
import {
  NetworkDataProvider,
  useNetworkData,
} from "./hooks/NetworkDataContext";
import {
  NetworkVersionProvider,
  useNetworkVersion,
} from "./hooks/NetworkVersionContext";

/** A snapshot of an empty model (`present`), or of no model at all. */
function snapshot(present: boolean): ArrayBuffer {
  // Header, then nine empty string columns of a u32 length each.
  const view = new DataView(new ArrayBuffer(32 + 9 * 4));
  view.setUint32(0, 3, true);
  view.setUint32(4, present ? 1 : 0, true);
  return view.buffer;
}

let app: ReturnType<typeof useAppState>;
let data: ReturnType<typeof useNetworkData>;
let version: number;
function Probe() {
  version = useNetworkVersion().version;
  app = useAppState();
  data = useNetworkData();
  return app.commandPaletteOpen ? <CommandPalette /> : null;
}

/** Wait until the store settles, having asked for the model `count` times. */
async function settled(count: number) {
  await waitFor(
    () => {
      expect(loads).toHaveLength(count);
      expect(data.loading).toBe(false);
    },
    { timeout: 5000 },
  );
}

beforeEach(() => {
  loads.length = 0;
  localStorage.clear();
  vi.spyOn(console, "warn").mockImplementation(() => {});
  vi.spyOn(console, "error").mockImplementation(() => {});
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  // jsdom has no scrolling; the palette scrolls its active row into view.
  Element.prototype.scrollIntoView = () => {};
  vi.stubGlobal("matchMedia", (media: string) => ({
    matches: false,
    media,
    addEventListener() {},
    removeEventListener() {},
  }));
  render(
    <NetworkVersionProvider>
      <NetworkDataProvider>
        <AppProvider>
          <Probe />
        </AppProvider>
      </NetworkDataProvider>
    </NetworkVersionProvider>,
  );
});

describe("a project whose base model cannot be read", () => {
  it("leaves the loading state and keeps the reason", async () => {
    backend = () => {
      throw "line 12: bad number";
    };
    const before = version;
    act(() => app.openProject("p1"));
    await settled(3);
    expect(app.networkLoadFailure).toBe("line 12: bad number");
    // Version-keyed hooks refetch, and the next edit is not the one skipped.
    expect(version).toBe(before + 1);
    expect(data.nodes).toEqual([]);
  });

  it("does not say the same of the next project opened", async () => {
    backend = () => {
      throw "line 12: bad number";
    };
    act(() => app.openProject("p1"));
    await settled(3);
    // Held open: the reason must go when the project does, not when the
    // next one happens to finish loading.
    backend = () => new Promise(() => {});
    act(() => app.openProject("p2"));
    expect(app.networkLoadFailure).toBeNull();
  });
});

describe("importing a model over one that cannot be read", () => {
  /** Run the palette's import command and let its answer land. */
  async function importModel() {
    act(() => app.openCommandPalette("import model"));
    const command = await screen.findByText("Import model file…");
    const tick = () =>
      new Promise<void>((resolve) => {
        setTimeout(resolve, 0);
      });
    // The command does nothing until the open project's engine is known.
    await act(tick);
    await act(async () => {
      fireEvent.click(command);
      await tick();
    });
  }

  beforeEach(async () => {
    backend = () => {
      throw "line 12: bad number";
    };
    act(() => app.openProject("p1"));
    await settled(3);
  });

  it("answers the failure", async () => {
    imported = {
      network: { nodes: [], links: [], fileStem: "m" },
      findings: [],
      repairs: [],
    };
    const before = version;
    await importModel();
    expect(version).toBe(before + 1);
    expect(app.networkLoadFailure).toBeNull();
  });

  it("keeps the failure when the dialog is cancelled", async () => {
    imported = null;
    await importModel();
    expect(app.networkLoadFailure).toBe("line 12: bad number");
  });
});

it("a load that answers late does not blame the project now open", async () => {
  let fail: (reason: string) => void = () => {};
  backend = () =>
    new Promise((_, reject) => {
      fail = reject;
    });
  act(() => app.openProject("p1"));
  await waitFor(() => expect(loads).toHaveLength(1));
  const failFirst = fail;
  backend = () => snapshot(true);
  act(() => app.openProject("p2"));
  await settled(2);
  await act(async () => failFirst("line 12: bad number"));
  expect(app.networkLoadFailure).toBeNull();
});

it("a project with no model yet is empty, not failed", async () => {
  backend = () => snapshot(false);
  act(() => app.openProject("p1"));
  await settled(3);
  expect(app.networkLoadFailure).toBeNull();
});

it("a load that succeeds on a later attempt leaves no failure", async () => {
  backend = () => {
    if (loads.length < 2) throw "busy";
    return snapshot(true);
  };
  act(() => app.openProject("p1"));
  await settled(2);
  expect(app.networkLoadFailure).toBeNull();
});

it("a scenario that cannot be read shows the base and says why", async () => {
  backend = (scenarioId) => {
    if (scenarioId !== null) throw "line 12: bad number";
    return snapshot(true);
  };
  act(() => app.openProject("p1"));
  await settled(1);
  act(() => app.setActiveScenarioId("s1"));
  // Three tries at the scenario, the base in its place, and the base again
  // once it is the active target.
  await settled(6);
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0));
  });
  expect(loads).toEqual([null, "s1", "s1", "s1", null, null]);
  expect(app.activeScenarioId).toBeNull();
  expect(app.networkLoadFailure).toBe(
    "The scenario could not be loaded, so the base model is shown: line 12: bad number",
  );

  // The next target that loads is the answer to it.
  backend = () => snapshot(true);
  act(() => app.setActiveScenarioId("s2"));
  await settled(7);
  await waitFor(() => expect(app.networkLoadFailure).toBeNull());
});
