import { describe, expect, it } from "vitest";
import {
  type NetworkLoad,
  type ProjectNetwork,
  settleNetworkLoad,
} from "./networkLoad";

const network = (id: string): ProjectNetwork =>
  ({ nodes: [{ id }], links: [], regions: [] }) as unknown as ProjectNetwork;
const scenarioNet = network("scenario");
const baseNet = network("base");
const empty: ProjectNetwork = { nodes: [], links: [], regions: [] };

const loaded = (net: ProjectNetwork): NetworkLoad => ({
  status: "loaded",
  network: net,
});
const absent: NetworkLoad = { status: "absent" };
const failed = (reason: string): NetworkLoad => ({ status: "failed", reason });

describe("settleNetworkLoad", () => {
  // The defect: a model that could not be read settled exactly as a project
  // with no model yet, an empty network and nothing said about it.
  it("tells a base model that failed from one that is not there yet", () => {
    expect(settleNetworkLoad({ target: absent })).toEqual({
      network: empty,
      failure: null,
      showBase: false,
    });
    expect(
      settleNetworkLoad({ target: failed("line 12: bad number") }),
    ).toEqual({
      network: empty,
      failure: "line 12: bad number",
      showBase: false,
    });
  });

  it("clears the failure once the model loads", () => {
    expect(settleNetworkLoad({ target: loaded(baseNet) })).toEqual({
      network: baseNet,
      failure: null,
      showBase: false,
    });
  });

  // Falling back to the base makes the base the active target, and that
  // loads it a second time. The second load succeeds, and used to clear
  // the reason the user is looking at the base at all.
  it("keeps the scenario's failure when the base loads in its place", () => {
    const fallback = settleNetworkLoad({
      target: failed("line 12: bad number"),
      base: loaded(baseNet),
    });
    expect(fallback).toEqual({
      network: baseNet,
      failure:
        "The scenario could not be loaded, so the base model is shown: line 12: bad number",
      showBase: true,
    });
    expect(
      settleNetworkLoad({ target: loaded(baseNet), carried: fallback.failure })
        .failure,
    ).toBe(fallback.failure);
  });

  it("falls back without a failure when the scenario has no model", () => {
    expect(
      settleNetworkLoad({ target: absent, base: loaded(baseNet) }),
    ).toEqual({ network: baseNet, failure: null, showBase: true });
  });

  it("stays on the scenario when the base cannot be shown either", () => {
    expect(
      settleNetworkLoad({
        target: failed("scenario reason"),
        base: failed("base reason"),
      }),
    ).toEqual({ network: empty, failure: "scenario reason", showBase: false });
    expect(
      settleNetworkLoad({ target: absent, base: failed("base reason") }),
    ).toEqual({ network: empty, failure: "base reason", showBase: false });
    expect(
      settleNetworkLoad({ target: failed("scenario reason"), base: absent }),
    ).toEqual({ network: empty, failure: "scenario reason", showBase: false });
    expect(settleNetworkLoad({ target: absent, base: absent })).toEqual({
      network: empty,
      failure: null,
      showBase: false,
    });
  });

  it("prefers this load's own failure to a carried one", () => {
    expect(
      settleNetworkLoad({ target: failed("base reason"), carried: "earlier" })
        .failure,
    ).toBe("base reason");
  });

  it("is given the scenario's own network when it loads", () => {
    expect(settleNetworkLoad({ target: loaded(scenarioNet) }).network).toBe(
      scenarioNet,
    );
  });
});
