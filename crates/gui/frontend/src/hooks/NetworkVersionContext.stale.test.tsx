/**
 * @vitest-environment jsdom
 *
 * Which edits a finished run answers, through the provider that keeps them.
 *
 * `runSupersedesEdit` compares two times and has its own test. What it cannot
 * see is which edit's time it was handed. The provider kept the first edit
 * since the last run, so an edit before a run hid one made during it: the run
 * cleared the marker, and the results looked current while describing a model
 * that had since changed.
 */
import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./network", async (original) => ({
  ...(await original<typeof import("./network")>()),
  listenNetworkChangedPayload: () => Promise.resolve(() => {}),
}));

import {
  NetworkVersionProvider,
  useNetworkVersion,
} from "./NetworkVersionContext";

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
});

/** Whether the target is still marked after `edits` (epoch seconds) and a run
 * that started at `runStart` and finished. */
function markedAfterRun(edits: number[], runStart: number): boolean {
  const { result } = renderHook(() => useNetworkVersion(), {
    wrapper: NetworkVersionProvider,
  });
  for (const t of edits) {
    vi.setSystemTime(t * 1000);
    act(() => result.current.markEdited("p1", null));
  }
  expect(result.current.isEdited("p1", null)).toBe(edits.length > 0);
  act(() => result.current.clearEdited("p1", null, runStart));
  return result.current.isEdited("p1", null);
}

describe("the edited marker after a run", () => {
  it("goes when every edit came before the run", () => {
    expect(markedAfterRun([5, 10], 20)).toBe(false);
  });

  it("stays when the only edit came during the run", () => {
    expect(markedAfterRun([30], 20)).toBe(true);
  });

  it("stays when the model was edited before the run and again during it", () => {
    expect(markedAfterRun([10, 30], 20)).toBe(true);
  });
});
