import type { Link, Node } from "./types";
import type { Region } from "./types/network";

/** The model a project or scenario holds, as the network store takes it. */
export interface ProjectNetwork {
  nodes: Node[];
  links: Link[];
  regions: Region[];
}

/**
 * What asking for a model came back with.
 *
 * `absent` and `failed` are separate answers. A project created and never
 * imported into has no model, and that is not a fault. A model that is on
 * disk and cannot be read is one, and showing it as an empty network with
 * nothing said looks like the model was lost.
 */
export type NetworkLoad =
  | { status: "loaded"; network: ProjectNetwork }
  | { status: "absent" }
  | { status: "failed"; reason: string };

/** What the app shows once a load is over. */
export interface SettledNetwork {
  network: ProjectNetwork;
  /** The persistent failure to leave standing, or null for none. */
  failure: string | null;
  /** The base model is standing in for the scenario that was asked for. */
  showBase: boolean;
}

/**
 * Decide what a finished load shows and what failure outlives it.
 *
 * `base` is the attempt at the base model made when a scenario did not
 * load; leave it out when the target was the base itself. `carried` is the
 * failure of the scenario this load replaces: making the base the active
 * target loads it again, and that success must not clear the reason the
 * base is on screen.
 *
 * A load always settles on some network, empty when there is none, because
 * the store stays in its loading state until it is given one.
 */
export function settleNetworkLoad({
  target,
  base,
  carried = null,
}: {
  target: NetworkLoad;
  base?: NetworkLoad;
  carried?: string | null;
}): SettledNetwork {
  if (target.status === "loaded") {
    return { network: target.network, failure: carried, showBase: false };
  }
  if (base?.status === "loaded") {
    return {
      network: base.network,
      failure:
        target.status === "failed"
          ? `The scenario could not be loaded, so the base model is shown: ${target.reason}`
          : null,
      showBase: true,
    };
  }
  const failed = [target, base].find((load) => load?.status === "failed");
  return {
    network: { nodes: [], links: [], regions: [] },
    failure: failed?.status === "failed" ? failed.reason : null,
    showBase: false,
  };
}
