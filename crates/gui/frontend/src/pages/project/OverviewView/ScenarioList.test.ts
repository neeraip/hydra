import { describe, expect, it } from "vitest";
import { scenarioRunStatus } from "./ScenarioList";

describe("scenarioRunStatus", () => {
  it("does not say a scenario with out-of-date results was never run", () => {
    expect(scenarioRunStatus("stale").label).toBe("edited");
  });

  it("gives each of the three states its own colour", () => {
    const colors = ["simulated", "stale", "not-run"].map(
      (s) => scenarioRunStatus(s).color,
    );
    expect(new Set(colors).size).toBe(3);
  });

  it("names the other states as it did", () => {
    expect(scenarioRunStatus("simulated").label).toBe("simulated");
    expect(scenarioRunStatus("not-run").label).toBe("not run");
  });
});
