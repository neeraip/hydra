# Improvement pass: ranked backlog

**State (2026-12-22):** items 1 to 17 and the follow-ups under "Added during the
pass" are done, and so are items 18 to 29, 31, 32, 35, 37 and 38. Their pull
requests are under "Pull requests". Items 30, 33, 34, 36 and 39 are not
approved, and the open questions need an owner's answer.

**Surveyed at:** `c2de029d` (library 17.0.2, GUI 4.0.1).

**Revisit trigger:** delete this file once every item is landed, declined, or
moved to an issue. If it is picked up long after the commit above, re-run an
item's evidence before working on it.

## How to read this

Six read-only agents surveyed the two engines, the interop crates, the GUI,
performance, and the public surface. They returned 51 findings. Two of those
were the same defect found independently, and one more turned up while the rest
were being reproduced, so there are 51 distinct findings.

The **Evidence** marks say who has seen the failure:

- **R**: reproduced a second time, outside the agent that found it.
- **C**: the contradicting code and spec were read, but nothing was run a
  second time.
- **A**: rests on the surveying agent's own evidence.

The **Changes** column names what a fix alters that users could notice. The
owner must approve each of these: `numbers` (simulation results), `report`
(values in a report or summary), `SDK`, `export` (text of a saved `.inp`),
`refuses` (input accepted today and refused after), `bundle` (GUI private
files). A dash means none of them.

Ids are the survey's own (`uds3` is the third finding in the uds area) and are
used in branch names and commits. The raw survey reports and test models are in
`~/.claude/jobs/98e58b7d/tmp` while that job exists. This file does not depend
on them.

## Top 15

| # | Items | What is wrong | Size | Evidence | Changes | State |
|---|---|---|---|---|---|---|
| 1 | wds1 | Demand Reliability reports the wrong delivered volume in every unit except CFS | S | R | report | done |
| 2 | surface2 | An output path that names the input overwrites the model, and exits 0 | S | R | refuses | done |
| 3 | interop2, interop3 | Saving a SWMM model drops settings and corrupts others, more on each save | S | R | export | done |
| 4 | interop4, interop5 | Saving an EPANET model rounds to four decimals, and can write a file Hydra cannot open | M | R | export | done |
| 5 | gui1 | Two rain gages with same-named files in different folders share one record | M | R | bundle | done |
| 6 | gui3, gui4 | Out-of-date results are shown as current | M | R, C | bundle | done |
| 7 | wds4 | A lower-priority rule can override a higher-priority one | S | R | numbers | done |
| 8 | uds1, uds11 | Groundwater creates water from bad parameters, and takes more from a node than it holds | M | R | numbers, SDK, refuses | done |
| 9 | uds2, uds4 | Runoff is lost at 0% or 100% impervious; storage does not evaporate without subcatchments | S | R | numbers | done |
| 10 | wds2, wds3 | Two-compartment tanks create mass; tracing from a junction or tank fades to zero | S | R | numbers | done |
| 11 | surface3 | An external 2D mesh makes the model lose its climate and rain files | S | R | SDK (added) | done |
| 12 | perf1, perf2, perf3, perf5 | Four linear scans dominate long or large drainage runs | S | R | - | done |
| 13 | interop1, interop8, interop10 | Repeated sections miswire the network; stray characters panic the readers | S | R | numbers (affected files) | done |
| 14 | gui2, gui9 | A model that fails to load looks empty; a run that saved nothing says "done" | S | R, C | - | done |
| 15 | uds3 | Evaporation and infiltration both take the same water | M | R | numbers | done |

### 1. wds1: Demand Reliability

`crates/interop-epanet/src/dialect/out_reader.rs:223` reads the pressure-unit
code (header bytes 40 to 44) as the flow-unit code (36 to 40). Found twice, by
the wds agent and the public-surface agent.

A GPM model with real shortfalls reported 802 ft³ required, 305,831 ft³
delivered, and 100% reliability.

Fix: read the right field, once, in the shared metadata reader. Test every flow
unit through the writer and reader, and one pressure-driven model with partial
delivery.

### 2. surface2: output path naming the input

`crates/cli/src/main.rs:441`, `crates/cli/src/report_cmd.rs:259`. For example
`hydra run net.inp --summary net.inp` replaces the model with a report.

Fix: before running, compare every path to be read with every path to be
written, and refuse a match with exit 1 naming both flags. One helper for all
three commands. `/dev/stdout` and `/dev/null` stay allowed.

### 3. interop2 and interop3: SWMM export

`crates/interop-swmm/src/dialect/inp_writer.rs:436`, `:1249`, `:1306`.

- `FORCE_MAIN_EQUATION`, `NORMAL_FLOW_LIMITED`, and the `N-PERV`, `DSTORE` and
  `INFIL` adjustment rows are not written. A force-main model's average depth
  at one node went from 8.32 to 38.61 after a save.
- Snowmelt longitude and the temperature and evaporation adjustments are
  written in internal units. Longitude -75 becomes -4500 on the first save, and
  a temperature adjustment of 1 becomes 0.5556. Each save applies the error again.

Fix: write them, in file units. The lasting part is a test that compares the
whole parsed model before and after a save, over every uds fixture. It would
have caught both. Projects already saved with wrong values cannot be repaired.

### 4. interop4 and interop5: EPANET export

`crates/interop-epanet/src/dialect/inp_writer.rs:209`, `:218`.

- Every value is rounded to four decimals. A demand of 0.00004 becomes 0, and
  0.000158 becomes 0.0002.
- A pump with no curve or power yet is saved as a line the reader refuses, so
  the project no longer opens.

Fix: print the shortest text that reads back to the same value, and keep
conversion noise such as `99.99999999999999` out. Write `SPEED 1` for the
unfinished pump, and let the tolerant reader open files already saved that way.
The text of saved EPANET files changes wherever four decimals was not enough.

### 5. gui1: rain files that share a name

`crates/gui/src/commands/aux_files.rs:59`. Two gages using `site1/rain.dat` and
`site2/rain.dat` are both stored as `rain.dat`, and one is lost without a
message. Subcatchment S1's runoff was 3.95 in through the GUI path and 0.15 in
from the CLI.

Fix: give colliding references distinct stored names through one function used
by all five call sites. Names without a collision stay as they are. Bundles that
already lost a file report it at run time.

### 6. gui3 and gui4: stale results

- `crates/gui/frontend/src/NetworkVersionContext.tsx:163`: an edit made during a
  run loses its marker if the model had also been edited before the run.
- `crates/gui/src/commands/projects.rs:1439`, `:1675`: staleness lives only in
  memory. The frontend handles a `stale` state in a dozen places, but the
  backend never sends it, so a restart clears every marker.

Fix: record the latest edit time, and store a hash of the model that was run in
the private `run.json`. An old `run.json` without the hash means "unknown" and
is not marked stale.

### 7. wds4: rule priority

`crates/engine-wds/src/simulation/controls/rules.rs:79`. Conflicts are keyed by
link and by status or setting separately, so a low-priority setting and a
high-priority status both apply. `ELSE` actions are considered only when no
`THEN` changed anything. In the test model Hydra's pump runs at 88.05 where
EPANET holds it at 0.

Fix: say in simulation spec 4.2.3 that conflicts are per link, resolve all
pending actions together by priority, then drop the ones that change nothing.

### 8. uds1 and uds11: groundwater

- **uds1**, `crates/engine-uds/src/model/validate.rs:542`: aquifer parameters
  are never checked. Initial moisture below the wilting point gives a -49.4%
  groundwater continuity error with exit 0. Zero porosity panics the CLI. SWMM
  refuses both.
- **uds11**, `crates/engine-uds/src/hydrology/groundwater.rs:251`: spec 4.1
  bounds the lateral flux by "aquifer storage, unsaturated-zone acceptance, and
  vertex supply". The last bound is missing, so the aquifer can take water its
  node does not have. The test model's flow routing continuity error is -55.4%
  in Hydra and 0.0% in SWMM.

Fix: add the aquifer rules to interop spec 14.7 and refuse invalid values,
including per-parcel overrides. Pass the node's supply into the groundwater
step (decision D2). The fixture `groundwater_lateral_flow.inp` breaks
the new rule. Its wilting point is above its field capacity, and SWMM
refuses it. It would need valid parameters, and any expectation pinned to it
would move, so that needs explicit approval.

### 9. uds2 and uds4: surface water balance

- **uds2**, `crates/engine-uds/src/hydrology/runoff.rs:770`: when runoff is
  re-routed to a plane with no area, the routed share vanishes. A fully
  impervious parcel routing 50% to pervious loses half its runoff (49.99%
  continuity error). At 99.9% impervious there is no error.
- **uds4**, `crates/engine-uds/src/simulation/engine.rs:1335`: with no
  subcatchments the climate day never advances, so storage evaporation is
  0.000 acre-ft where SWMM gives 0.478 and 0.502. Spec 10.1 already says it must
  advance. The replay path at `:1204` looks the same by reading.

Fix: treat a zero-area receiving plane as routing to the outlet, with a sentence
in hydrology spec 3.2. Advance the climate in both paths.

### 10. wds2 and wds3: water quality

- **wds2**, `crates/engine-wds/src/quality/mixing.rs:113`: a 2COMP tank that
  drains below its mixing zone creates mass. The mass balance ratio was 1.478
  against 1.000 for the same tank fully mixed. The spec has the error too
  (quality 6.7.2, Emptying, step 3), so it is corrected first.
- **wds3**, `crates/engine-wds/src/quality/transport.rs:332`: tracing from a
  junction reads 100, 100, 0, 0 where spec 6.1 and EPANET hold it at 100.

### 11. surface3: external mesh drops other files

`crates/cli/src/uds_cmd.rs:219`, `crates/interop-swmm/src/session.rs:115`. When
the mesh is a separate file, the opener used takes no climate, rain or rain
interface records. Fix with one additive opener that takes all of them.

### 12. perf1, perf2, perf3, perf5: linear scans

Prototyped. `.out` and `.rpt` were byte-identical in every case. Instruction
counts are firm. The machine was busy, so times are to be measured again.

| Item | Where | Before | After |
|---|---|---|---|
| perf1: time-series lookup starts from the first point | `simulation/engine.rs:4468`, `:5023`, `simulation/records.rs:93` | 331.95 G instr, 18.0 s | 11.08 G, 0.5 s |
| perf2 with perf3: channel list rebuilt per link, pollutant and report | `transport/quality.rs:790` | 104.59 G | 27.08 G |
| perf3 alone: outfall finds its channel by scan | `hydraulics/routing.rs:4286`, `:4306` | 39.33 G | 18.58 G |
| perf5: groundwater state found by scan per subcatchment | `simulation/engine.rs:2343`, `:2719`, `:2923` | 96.97 G | 43.20 G |

These models were built to show each scan. perf1 grows with the square of the
simulated duration, so long continuous runs gain most. On the bench models
perf3 is worth about 0.5%. Any item within noise on real models is dropped.

### 13. interop1, interop8, interop10: hard-to-read input

- **interop1**, `crates/interop-swmm/src/dialect/objects.rs:242`: a file that
  opens `[JUNCTIONS]`, then `[STORAGE]`, then `[JUNCTIONS]` again reads with
  links attached to the wrong nodes, or panics.
- **interop8**: an EPANET control with a missing value panics
  (`crates/interop-epanet/src/dialect/inp_reader.rs:2098`). Rain and climate
  files with one accented character are reported to panic too (`rain.rs:316`,
  `climate.rs:708`; not reproduced a second time).
- **interop10**, `survey.rs:658` and the EPANET reader: a UTF-8 byte-order mark
  makes a file unreadable, or makes the drainage reader skip its first section.

### 14. gui2 and gui9: failures shown as success

- **gui2**, `crates/gui/frontend/src/AppContext.tsx:571`: when the base model
  fails to load, the app shows an empty network and clears the error.
- **gui9**, `crates/gui/src/commands/simulation.rs:521`: if the results file
  cannot be created, a warning goes to the log, the run finishes as "done", and
  the previous results are shown as current. Read, not run.

### 15. uds3: evaporation and infiltration

`crates/engine-uds/src/hydrology/runoff.rs:752`. Each is limited by the ponded
water on its own, so together they can take it twice. The test model received
12.0 mm, infiltrated 12.0 and evaporated 2.5, for a -20.8% continuity error. LID
storage does the same (`hydrology/lid.rs:777`, about -1.5%). This affects any
model with evaporation. The spec says the two compete but not how they share, so
it waited for D1, now decided.

### 16 and 17. interop6 and interop7: unreadable EPANET input

Approved later, under D6. Hydra accepts every line form EPANET 2.3 accepts in
`[STATUS]`, `[CONTROLS]`, `[RULES]`, `[OPTIONS]`, `[TIMES]` and `[REPORT]`, and
refuses the rest with a line number, apart from the cases in open question 19.
NaN and infinity are refused.

## Next in line

| # | Item | What is wrong | Where | Size | Evidence | Changes | State |
|---|---|---|---|---|---|---|---|
| 18 | interop9 | SWMM export leaves LID report paths and 2D names unquoted, so names with spaces break the saved file | `inp_writer.rs:1574`, `:2684`, `:2741` | S | R (LID) | export | #217 |
| 19 | surface4 | CI skips the frontend decoder tests when their Rust-written fixtures change | `scripts/ci_changes.py:76` | S | R | - | #218 |
| 20 | surface6 | `hydra report` accepts results from a different model and exits 0 | `report_cmd.rs:147` | S | R | refuses | #219 |
| 21 | wds7 | The quality mass balance ignores reservoir inflow (Net1 reads 1.76, should be about 1) | `quality/transport.rs:320` | S | R | report | #225 |
| 22 | wds6 | The water balance uses different flows from the tank update (ratios of 0.968 to 1.044) | `simulation/lifecycle.rs:722` | M | R | report, numbers (D4) | #225 |
| 23 | perf4 | Drainage results metadata is read unbuffered (62.0 ms to 2.1 ms per call) | `interop-swmm` `out_reader.rs:151` | S | R | - | #217 |
| 24 | uds7 | RDII initial abstraction always uses January, a factor of two in the test model | `hydrology/rdii.rs:51` | S | R | numbers | #222 |
| 25 | uds6 | Runs before 1970 get wrong air temperature, sweeping day and rule times | `engine.rs:1772`, `:1434`; `controls.rs:605` | S | R | numbers | #222 |
| 26 | uds9 | `SIMULATION DATE =` is true only for an instant at midnight | `controls.rs:608` | S | R | numbers | #222 |
| 27 | wds8 | Rule tolerance is 0.001 m³/s, so `FLOW BELOW 10` fires at 22 GPM | `controls/premises.rs:170` | S | R | numbers (D5) | #224 |
| 28 | wds9 | `CLOCKTIME =` fires only if a rule step lands on that time | `controls/premises.rs:183` | M | R | numbers (D5) | #224 |
| 29 | uds5 | The dry step is used while LIDs still drain, so outflow is 13 to 18% low | `hydrology/runoff.rs:553` | S | C | numbers | #223 |
| 30 | uds8 | Releasing an injected link setting never restores the model's own | `engine.rs:1171` | S | R | SDK (D3) | not approved |
| 31 | wds5 | Quality is scrambled when a pipe stops before reversing. EPANET does the same | `quality/mod.rs:220` | S | R | numbers (D7) | #225 |
| 32 | gui5 | Row menus cannot be used by keyboard inside dialogs | `RowMenu.tsx:222` | S | R | - | #221 |
| 33 | surface5 | Three of six SDK doc examples do not compile, and nothing checks them | `docs/src/sdk/examples.md:79`, `:118`, `:150` | M | A | - | not approved |
| 34 | surface7 | `hydra report` panics on a closed pipe, and its errors use two formats | `report_cmd.rs:270` | S | R | stderr text | not approved |
| 35 | gui7 | Archive review says a file is missing when the import will carry it | `archive.rs:581` | S | R | - | #220 |
| 36 | wds10 | A pump at zero speed is counted as running (100% against EPANET's 66.7%) | `accounting/energy.rs:70` | S | R | report | not approved |
| 37 | gui8 | Deleting a project while its queued run opens leaves results behind | `run_queue.rs:820` | S | A | - | #220 |
| 38 | gui6 | A colour marked "decorative only" is used for text, at 2.1:1 to 3.2:1 contrast | `app.css:100` | M | A | look (needs a visual check) | #221 |
| 39 | perf6 | The GUI rebuilds its view and id maps for each period request. Only after perf4 | `commands/results.rs:426` | M | A | - | not approved |

A docs fix can ride along with any library branch: AGENTS.md gives the SWMM
interop spec as `crates/engine-uds/src/interop/spec.md`, which does not exist.
It is `crates/interop-swmm/src/spec.md`.

## Decisions needed

| | Question | Recommendation |
|---|---|---|
| D1 | uds3: how do evaporation and infiltration share ponded water? | Evaporation first, infiltration limited to what is left. For LID storage, scale the competing fluxes down together to the stored volume |
| D2 | uds11: what is "vertex supply"? | SWMM's definition: the node's inflow rate plus its stored volume over the step |
| D3 | uds8: what does a released link return to? | The last rule or control target, or the initial setting if there is none. Likely needs a checkpoint version bump |
| D4 | wds6: fix the summary only, or quality too? | Both, in two commits. The summary half does not touch concentrations |
| D5 | wds8 and wds9: what counts as equal in a rule? | Compare in the model's own units, as EPANET does. A time matches if it falls within the interval since the last check |
| D6 | interop6: refuse unreadable controls, or warn? | Accept every form EPANET accepts and refuse the rest with a line number |
| D7 | wds5: move away from EPANET here? | Yes, labelled as a deviation. EPANET's result is wrong |

## Pull requests

| PR | Items |
|---|---|
| #191 | uds1, uds11 |
| #192 | uds2, uds4, uds3 |
| #193 | perf1, perf2, perf3, perf5 |
| #194 | wds4 |
| #195 | wds2, wds3 |
| #196 | interop1, interop8, interop10 |
| #197 | interop2, interop3 |
| #198 | interop4, interop5 |
| #199 | surface3, library half |
| #200 | surface3, CLI half |
| #201 | surface2 |
| #202 | wds1 |
| #203 | gui1 |
| #204 | gui3, gui4, and input files |
| #205 | gui2, gui9, and lost 2D results |
| #206 | aquifer defaults in the GUI |
| #207 | drainage editor units |
| #208 | npm advisories |
| #210 | SWMM's other aquifer checks |
| #211 | 2D results: disk errors and resumed runs, engine and CLI |
| #214 | the same, GUI |
| #215 | interop6, interop7 |
| #217 | interop9, perf4 (items 18, 23) |
| #218 | surface4 (item 19) |
| #219 | surface6 (item 20) |
| #220 | gui7, gui8 (items 35, 37), and question 28 |
| #221 | gui5, gui6 (items 32, 38) |
| #222 | uds7, uds6, uds9 (items 24, 25, 26) |
| #223 | uds5 (item 29) and the LID drain limit |
| #224 | wds8, wds9 (items 27, 28), question 29, and `DISABLED` rules |
| #225 | wds7, wds6, wds5 (items 21, 22, 31) |

## Measurements

Best of 5, interleaved, before (`c2de029d`) against `perf/uds-lookups` and all
branches merged. The results files are byte-identical in every row.

| Model | Before | Branch | Merged |
|---|---|---|---|
| Long time series, small (`ser15`) | 0.84 s | 0.13 s | 0.13 s |
| Long time series, medium (`ser30`) | 3.16 s | 0.25 s | 0.25 s |
| Long time series, large (`ser60`) | 12.40 s | 0.49 s | 0.50 s |
| 400 outfalls | 2.15 s | 0.87 s | 0.90 s |
| Three pollutants | 6.30 s | 1.32 s | 1.35 s |
| 16,000 groundwater parcels | 6.59 s | 2.31 s | 2.32 s |

These models were built to show the slow scans. On the ordinary benchmarks
(`bench_s`, `bench_m`, `bench_l`) the merged build is 1 to 3% faster, which is
within noise, and runs about 2% fewer instructions.

`perf-check` finds no regression in either engine on any engine branch or the
merged build. The water distribution byte gate is identical on all 11 models.

## Added during the pass

- **Security advisories.** `just deny` failed on `main` for six new advisories.
  Fixed by #186. New npm advisories were fixed by #208.
- **Later, not in this pass: replace chrono with jiff** (owner's choice). chrono
  is unmaintained (RUSTSEC-2026-0543, ignored in `deny.toml` and
  `.cargo/audit.toml` until then). It is used by the wds engine,
  `hydra-interop-epanet`, the CLI and the GUI. The two library crates rely on
  its `wasmbind` feature for the browser clock, so run `just test-wasm`.

- **Aquifers in the GUI** (owner's choice). A new aquifer now starts with SWMM's
  own editor defaults instead of zeros: porosity 0.5, wilting point 0.15, field
  capacity 0.30, conductivity 5 in/hr, conductivity slope 10, tension slope
  15 ft, upper evaporation fraction 0.35, lower evaporation depth 14 ft, deep
  percolation 0.002 in/hr, initial moisture 0.30. The two elevations stay at 0.
  The same branch fixes conductivity and deep percolation, which were shown and
  stored in m/s under a mm/hr label.
- **Drainage editor units** (owner's choice). Storage surface area, and the area
  column of a storage curve, are shown and typed in m² or ft². They were shown
  in m² under a ha or ac label and stored as typed. A tidal curve's hours are
  hours, not seconds. #207.
- **Input files count for staleness** (owner's choice). Results show as out of
  date when a rain, climate or interface file the run read has changed since.
  #204. External `[TIMESERIES]` files do not count, because no GUI run
  reads them.
- **Lost 2D results** (owner's choice). A run whose 2D results file cannot be
  created or published finishes as Done with a warning. #205.
- **Disk errors and resumed 2D runs** (owner's choice). A disk error while 2D
  results are written no longer discards the network results, and a resumed
  run's surface lines up with its timeline. #211 and #214.
- **Aquifers match SWMM's refusals** (owner's choice). #210.
- **LID drains stop at their own outlet** (owner's choice). A drain takes only
  the water above its offset, and the step's percolation only when the storage
  layer is full, as in SWMM. A strong drain used to empty the layer in one step
  and run in pulses. Results change for LIDs with strong drains. #223.
- **`DISABLED` switches an EPANET rule off** (owner's choice). A new public field
  on `Rule`, marked as breaking. #224.
- **FIFO and LIFO tanks keep the water that fills them.** They used to lose the
  whole inflow of a step that reached the rim, and could then report zero. Found
  in review of item 22. #225.

## What a reviewer should know

Results or behaviour that change beyond the item's headline:

- **wds-rule-priority:** a non-zero setting now reopens a closed pipe even when
  its stored setting already matches. Results can move in models with no
  conflicting rules. The owner chose to keep this; say so in the release notes.
- **epanet-reliability-units:** the reader now validates the whole results
  header, so a damaged file is refused earlier. A shortfall within 32-bit
  rounding of the required demand no longer counts as a deficit, and the
  worst-junctions table lists only junctions with a deficit period.
- **uds-surface-balance:** LID evaporation is now taken before infiltration.
  Storage nodes can show about 4% continuity error on their own while the run
  as a whole balances.
- **uds-groundwater:** a new `ValidationKind` variant and a changed
  `GwState::step` parameter are marked as breaking, so the library gets a major
  release. Merge `fix/gui-aquifer-defaults` too, or a new aquifer in the GUI is
  refused until it is filled in.
- **cli-output-collision:** `--resume` and `--checkpoint` on the same file is
  now refused.

## Open questions

Found during the work and left alone, because the spec does not settle them or
they are outside the approved items.

**Reports and CLI**

1. Settled: see epanet-reliability-units above.
2. `run` can overwrite a rain record under a misspelt section
   header such as `[RAINGAGE]` with `USE RAINFALL`, the first of two files for a
   series declared twice, and a `[BACKDROP]` image. The CLI guide says all
   declared files are covered, so narrow the text or close these. A record that
   does not exist can also cause a needless refusal.
3. The CLI never reads a `[TIMESERIES] FILE`, and says nothing.
4. Using and saving the same hotstart file, or two LID reports to one file, is
   still allowed.

**Drainage**

5. Storage, channel and mesh evaporation is read up to one hydrology step early
   (0.113 against SWMM's 0.110 ML in one test).
6. Parcel evaporation is reported as the full potential rate.
7. A routing interface file whose records are out of order: refuse it?
8. Settled by #210. Hydra still refuses some things SWMM accepts: parcel
   overrides outside the moisture range, `inf` and `nan`, a `[GWF]` line for a
   parcel with no groundwater line, and abbreviated `[GWF]` types.
9. The SDK opener does not refuse a missing temperature record (uds spec §12.1).
10. `FILLED_CIRCULAR` fill is added again on each validate or save.
11. `MODIFIED_HORTON` and `GREEN_AMPT` given on a parcel lose that word at import.
12. A repeated SWMM section keeps joined order, while SWMM uses file order. This
    affects positions in hotstart and binary RDII files. Suggested: a warning.
13. A byte-order mark in a rain or climate file is not handled.
14. In a file already refused, a `[2D_RUNOFF_MAP]` row can add a second, wrong
    message.
15. A long `[REPORT]` list can put an object named ALL or NONE first on a line,
    where it reads as the keyword.

**Water distribution**

16. A rule setting `STATUS=OPEN` on an active valve, or `CLOSED` on a temporarily
    closed link, differs from EPANET.
17. LIFO tanks close at 0.998 to 0.999, not 1. A traced tank starts at 100% where
    EPANET starts at 0%. Reservoir supply is not counted in the mass added.
18. EPANET export: a rule with several actions repeats THEN (EPANET error 221),
    and pressure-driven options are dropped when the model is demand-driven.
19. EPANET import: settled by items 16 and 17, except:
    - EPANET refuses a pump `POWER` of 0 or less and a negative `SPEED`. Hydra
      accepts them, because the GUI can create them and a saved project would
      stop opening.
    - EPANET refuses controls on check valves and numeric controls on a GPV.
      Hydra accepts them for the same reason.
    - A time such as `1:2:3:4` is refused, though EPANET opens it.

**GUI**

20. Auxiliary file names that differ only by case, or one file serving two
    references when one is missing. Older affected projects cannot be detected.
21. Settled: see "Input files count for staleness" above.
22. Settled by #211 and #214.
23. A failed load keeps the previous network in memory behind the error.
24. The GUI and demo do not use the new `open_with_auxiliaries`.
25. Settled by #211 and #214. The surface from before a resume is lost, because
    the GUI discards a cancelled run's 2D file. The owner chose to leave this.
26. If an old `results.2d.out` cannot be deleted (a Windows file lock), the GUI
    can show it as the new run's surface.
27. Undoing a role change away from a weir is probably refused: the editor reads
    `WeirCoeff` and accepts only `WEIR` (`uds_attrs.rs:971`,
    `uds_create.rs:354`). By reading, not run.

**Found while reviewing the EPANET reader**
28. Settled by #220.
29. Settled by #224.
30. `[ENERGY] Global Effic 50`, the spelling EPANET itself saves, is ignored.
    So are `Glob Price`, `Pump PU1 Effi`, `Limiting Pot` and `Roughness Corr`.
31. `Viscosity -1` and `Specific Gravity 0` open, though EPANET refuses them. An
    unknown word in `[TIMES]`, `Statistic` or `Unbalanced` is ignored, though
    EPANET refuses it.
32. EPANET opens these and Hydra refuses them: a pipe line of three fields, a
    valve line of five, `*` as a source pattern, `Global Bulk Coeff -0.5`,
    `Units LPSX`, and `Viscosity` with no value.

**Found in the second batch**

33. Reports read EPANET results by position, so a results file that lists
    elements in another order than the model can be mislabelled.
34. Sunrise and sunset leave out SWMM's longitude correction, and a `DAYOFYEAR`
    rule does not accept `mm/dd`.
35. `--text-disabled` still colours some text meant to be read: the task tray,
    dates in the project switcher, the count of older history, and headings on
    the crash screen. Text dimmed by opacity was not measured.
36. A model title line such as `[JUNCTIONS]` may corrupt the saved file. Not run.
37. The Projects page row menu (`ContextMenu.tsx`) and three others (new
    project, units, canvas background) have no arrow keys.
38. Permeable pavement gives up to 12% more runoff than SWMM in small test
    models, mostly with a soil layer. The cause is not known.
39. Green roofs, all shown with a test: initial saturation never fills the
    drainage mat, though SWMM fills it. A roof given both a `STORAGE` and a
    `DRAINMAT` line loses the storage line's initial water in the first step. A
    `DRAIN` line replaces the mat's flow, though SWMM ignores that line.
40. Smaller water distribution gaps: emitter and leakage outflow is not charged
    to the mass balance, LIFO tanks leave a gap of about 0.3% in it, `DRAINTIME`
    rules differ from EPANET while a tank fills, and the GUI rule table does not
    show that a rule is disabled.

## Rejected

Looked at and left alone. Listed so they are not found again.

**uds engine**

- 98% continuity error on a dry network: real but a false alarm. The initial
  film sits just above the reporting tolerance fixed in spec 11.1, and only runs
  with no water at all show it.
- Hydrology clock not stopping at evaporation dates: visible only with dry steps
  that do not divide a day. Folded into uds4.
- System RDII series reported as zero when an interface file supplies the flows:
  read only, and the routed flows are right.
- Checkpoint counts trusted on restore: read only, and needs a corrupted file.
- Overland partial batch: looked odd, not verified.
- `EXPRESSION` prefix case: no failing input found.

**wds engine**

- Tank curve extrapolation, FIFO and LIFO overflow residual, extra-iteration
  status freeze, speed pattern replacing the setting: settled earlier.
- Infinite `FILLTIME`, and quality compliance counting time zero: the spec says so.
- LIFO merging: the error is bounded by the quality tolerance.
- `XFcv` and `XPressure` mapping, and stale quality at an unbalanced stop: read
  only, no wrong result shown.
- A `CLOSED` pump with a speed pattern: a design question, not a defect.
- Emitter flow hiding demand deficits: look again after wds1 lands.

**Interop**

- `PRESSURE KPA` ignored: documented.
- Latin-1 ids that collide: rare, and the reader refuses them with an error.
- SWMM writer panics on unresolved references: nearly all need an SDK caller that
  ignores the error diagnostics. The applications refuse or repair first.
- Bad routing interface values read as 0.0, stray quote in treatment, seconds
  lost in rule `CLOCKTIME`, titles containing `;`, `scan_ranges` with one sample:
  minor or rare.
- `[LABELS]` and `[BACKDROP]` not kept: settled.

**GUI**

- An empty climate record when the file is missing: the engine refuses the runs
  that need it.
- Edit commands that carry no project id: a known gap, covered at save.
- Loads or saves finishing out of order: plausible, not reproduced, and saves
  check the owner.
- No checkpoint when quitting during a run: a missing feature.
- Two dialogs without a focus trap and mouse-only table rows: read only. Best
  done with gui5.
- `custom_crs.json` written without the atomic helper: real but tiny. Fold into
  gui1 or gui4.
- Queue stuck after a parser panic: no such input found.
- Scenario comparison, SQLite, offline maps: ruled out earlier.

**Performance**

- Mesh coupling setup, duplicate-name checks, pending control search, LID usage
  scan, `patch_elements`, `generic_meta`, wds setters, reverse id lookups, and
  the `nodeSim` spread: too small to measure on real models, or run once.
- PGO, bisected interpolation, precomputed `sqrt(slope)`, scratch hoisting,
  rayon, `u32` indices, and a threaded GGA: tried before and lost.

**Public surface**

- `hydra report` refusing drainage models, and an unknown template block exiting
  0: documented and intended.
- A leftover `.2d.out` beside a later run: nothing in the CLI reads it, and
  deleting a user's file is the riskier choice.
- Exit-code wording in `cli.md`, exit 3 for a non-UTF-8 auxiliary file, an
  unnamed unwritable path, `.JSON` in capitals, pnpm version mismatch, formulas
  in CSV cells: minor.

## Not covered

The survey did not read these closely, so silence here is not a clean result.

- uds: `hydraulics/`, `overland/`, `report_blocks/`, `model/options.rs`, and
  `simulation/{coupled,expression,records,summary}.rs`.
- wds: `hydraulics/solve.rs`, `model/units.rs`, model mutation during a run,
  results, and the estimator.
- The demo and `hydra-common` were only skimmed.
- One unexplained difference: for a run dated 1975, Hydra's reported air
  temperature runs roughly an hour ahead of SWMM's. Check it with uds6.
