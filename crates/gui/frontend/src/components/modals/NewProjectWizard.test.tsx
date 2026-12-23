/** @vitest-environment jsdom */
import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

/**
 * Locating a data file from the wizard's review. Two references can share a
 * file name, so the backend has to be told which row was clicked. It used
 * to guess from the picked file's folder, and could give one rain gage the
 * other's record.
 */

const { invoke, showToast } = vi.hoisted(() => ({
  invoke: vi.fn(),
  showToast: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("../../AppContext", () => ({
  useAppState: () => ({ createProject: vi.fn(), showToast }),
}));
vi.mock("../../hooks", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../hooks")>()),
  useNetworkVersion: () => ({ bumpNetwork: vi.fn() }),
}));

import type { ImportedModel, SidecarRef } from "../../hooks";
import { NewProjectWizard } from "./NewProjectWizard";

const rain = (file: string, carried: boolean): SidecarRef => ({
  file,
  label: `rain file "${file}"`,
  carried,
  supported: true,
});

const IMPORTED: ImportedModel = {
  network: { nodes: [], links: [], fileStem: "two gages" },
  nodeCount: 2,
  linkCount: 0,
  findings: [],
  repairs: [],
  coordinatesProjected: false,
  engine: "uds",
  sidecars: [rain("rain.dat", false), rain("site2/rain.dat", false)],
};

const row = (file: string) =>
  within(screen.getByText(`rain file "${file}"`).closest("li") as HTMLElement);

describe("NewProjectWizard data files", () => {
  it("names the clicked reference when it asks for the file", async () => {
    // The IPC wrapper calls the backend only inside a Tauri window.
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "attach_aux_file")
        return [rain("rain.dat", false), rain("site2/rain.dat", true)];
      return []; // the engine list, which falls back to the built-in one
    });
    render(<NewProjectWizard initial={IMPORTED} onClose={() => {}} />);

    fireEvent.click(
      row("site2/rain.dat").getByRole("button", { name: "Locate…" }),
    );

    await waitFor(() =>
      expect(row("site2/rain.dat").getByText("will be imported")).toBeTruthy(),
    );
    expect(
      row("rain.dat").getByRole("button", { name: "Locate…" }),
    ).toBeTruthy();
    const calls = invoke.mock.calls.filter(
      ([cmd]) => cmd === "attach_aux_file",
    );
    expect(calls).toEqual([
      ["attach_aux_file", { reference: "site2/rain.dat" }],
    ]);
    expect(showToast).not.toHaveBeenCalled();
  });
});
