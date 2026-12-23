// @vitest-environment jsdom
/**
 * Which record the canvas asks for as the timeline moves, and what it
 * shows where the run wrote no surface. The rule itself is
 * `surfaceRecordAt`, tested beside its other decisions; this holds the
 * hook to using it, for the request, the picture and the legend alike.
 */

import { renderHook, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";

import type { GenericVariable } from "../../../hooks/results";
import type * as Surface from "../../../hooks/surface";
import type {
  SurfaceGeometry,
  SurfaceMeta,
  SurfacePeriod,
} from "../../../hooks/surface";
import { useSurfaceResults } from "./useSurfaceResults";

const { getSurfaceMeta, getSurfacePeriod } = vi.hoisted(() => ({
  getSurfaceMeta: vi.fn(),
  getSurfacePeriod: vi.fn(),
}));

const variable = (id: string): GenericVariable => ({
  id,
  label: id,
  ramp: { type: "sequential" },
  min: 0,
  max: 2,
});

const GEOMETRY: SurfaceGeometry = {
  nVertices: 3,
  nCells: 1,
  positions: Float64Array.from([0, 0, 10, 1, 0, 10, 0, 1, 10]),
  triangles: Uint32Array.from([0, 1, 2]),
};

vi.mock("../../../hooks/surface", async (original) => ({
  ...(await original<typeof Surface>()),
  getMeshInfo: () =>
    Promise.resolve({
      nVertices: 3,
      nCells: 1,
      properties: [variable("ground")],
    }),
  getMeshGeometry: () => Promise.resolve(GEOMETRY),
  getSurfaceMeta,
  getSurfacePeriod,
}));

const META: SurfaceMeta = {
  nVertices: 3,
  nCells: 1,
  periods: 4,
  reportStepS: 300,
  firstReportTS: 300,
  leadingPeriods: 0,
  variables: [variable("depth")],
};

/** Record `i` is `i + 1` metres deep, so the picture says which it is. */
const record = (i: number): SurfacePeriod => ({
  t: 300 * (i + 1),
  columns: [Float32Array.of(i + 1)],
});

beforeEach(() => {
  getSurfaceMeta.mockReset();
  getSurfacePeriod.mockReset();
  getSurfacePeriod.mockImplementation((_project: string, i: number) =>
    Promise.resolve(record(i)),
  );
});

function show(meta: SurfaceMeta, period: number) {
  getSurfaceMeta.mockResolvedValue(meta);
  return renderHook(
    (props: { period: number }) =>
      useSurfaceResults({
        projectId: "p",
        scenarioId: null,
        resultMetaKey: "run",
        period: props.period,
        sourceCrs: "EPSG:4326",
        reprojToken: 0,
        enabled: true,
        variableId: "depth",
        networkToken: 0,
      }),
    { initialProps: { period } },
  );
}

it("shows a resumed run's surface at the times it was written for", async () => {
  const { result, rerender } = show({ ...META, leadingPeriods: 6 }, 7);
  await waitFor(() =>
    expect(result.current.surface?.values).toEqual(Float32Array.of(2)),
  );
  expect(result.current.surface?.variable?.id).toBe("depth");

  // Before the resume there is no surface: the mesh shows its ground, and
  // the legend, drawn from the same list, does not offer the depth.
  getSurfacePeriod.mockClear();
  rerender({ period: 5 });
  await waitFor(() =>
    expect(result.current.surface?.variable?.id).toBe("ground"),
  );
  expect(result.current.surfaceVariables.map((v) => v.id)).toEqual(["ground"]);
  expect(getSurfacePeriod).not.toHaveBeenCalled();

  rerender({ period: 6 });
  await waitFor(() =>
    expect(result.current.surface?.values).toEqual(Float32Array.of(1)),
  );
  expect(result.current.surfaceVariables.map((v) => v.id)).toEqual([
    "depth",
    "ground",
  ]);
});

it("asks for the period itself on a run that was never resumed", async () => {
  const { result, rerender } = show(META, 0);
  await waitFor(() =>
    expect(result.current.surface?.values).toEqual(Float32Array.of(1)),
  );
  rerender({ period: 2 });
  await waitFor(() =>
    expect(result.current.surface?.values).toEqual(Float32Array.of(3)),
  );
});

it("shows the ground for a run whose surface holds no records", async () => {
  const { result } = show({ ...META, periods: 0 }, 9);
  await waitFor(() =>
    expect(result.current.surface?.variable?.id).toBe("ground"),
  );
  await waitFor(() => expect(result.current.surfaceMeta).not.toBeNull());
  expect(result.current.surfaceVariables.map((v) => v.id)).toEqual(["ground"]);
  expect(getSurfacePeriod).not.toHaveBeenCalled();
});
