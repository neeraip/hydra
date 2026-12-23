# Urban Drainage — Simulation Specification

This document holds §9–§12 of the urban drainage specification: operational
control, time integration and coupling, conservation, and the session
interface.

---

## 9. Operational Control

### 9.1 Rules

A rule is a prioritised conditional — `IF` premises, `THEN` actions, optional
`ELSE` actions — evaluated against simulation state and acting on link
controls only: channel open/closed, pump on/off or speed, orifice, weir, and
outlet settings in $[0,\,1]$.

**Premises** take the form *object attribute relation value-or-reference*.
The observable vocabulary is model semantics and is adopted exactly: gage
current or past-$n$-hours precipitation (up to 48 h, summed over completed
hourly buckets, and always zero for a gage no parcel references); vertex
depth, maximum depth, head, volume, and *lateral* inflow (not total); link
flow, depth, velocity, status, setting, and time open or closed, with
channels adding full-flow, full-depth, length, and slope; and simulation
time, date, clock time, day, month, and day of year. Equality and
inequality on a duration or a clock time (simulation time, clock time, time
open or closed) carry a half-step tolerance window. An attribute
inapplicable to its object evaluates the premise false rather than raising
an error — file semantics, adopted — but validation warns on a premise that
can never hold, rather than leaving it silently inert.

The clock time is the time since midnight. The date, day, month, and day of
year are those of the calendar day containing the instant: whole numbers,
compared exactly and constant from one midnight to the next, so a premise
on a date is true all through that day and `DATE > 06/01` is first true at
midnight on 2 June. They hold for a run on any date, before the origin of
the clock's day count included: the day containing an instant is the
greatest whole day not after it.

Premise comparisons — and the constant values in actions — read in the
**file's unit system**, the same boundary rule as §14.6's expressions: the
observed quantity is presented in the units its author wrote the rule for,
which also keeps the last-compared value pair that curve lookups and PID
set-points consume in those units. Time-valued quantities compare in days,
matching the predecessor's clock.

**Boolean structure**: `AND` and `OR` combine premises with conventional
precedence — `A AND B OR C` means `(A AND B) OR C`.

> **CORRESPONDENCE:** the predecessor evaluates premises sequentially with
> short-circuiting through a running accumulator, so `A AND B OR C` binds as
> `A AND (B OR C)` — an artifact of the accumulator, not a documented
> grammar. This engine uses conventional precedence, consistent with its
> water-distribution sibling, where the identical artifact was ratified away.
> Rules mixing `AND` and `OR` without intent-revealing structure may fire
> differently; import (§14) flags them.
>
> *Source: `controls.c:517–535`.*

**Actions and conflicts**: a setting may be a constant, a curve lookup
(evaluated at the last-compared premise's left-hand value), a time-series
lookup, or a PID controller. Conflicts resolve through a per-link pending
slot: a strictly higher priority replaces, ties keep the earlier rule; an
action fires only if it changes the link's target, and modulated actions are
excluded from the action log. Rules evaluate every routing step, or on the
fixed clock of the rule-step option, whose boundaries the time stepper lands
on (§10); pump startup and shutoff depths apply every step regardless.

### 9.2 PID Controllers

The PID action interprets its parameters as gain $K_p$, integral time $K_i$
(minutes), and derivative time $K_d$ (minutes), applying the velocity-form
update on the normalised error $e = (x_{sp} - x)/x_{sp}$ (normalised by the
controlled value when the set-point is zero; integral term dropped when
$K_i = 0$):

$$\Delta u = K_p\left[(e_0 - e_1) + \frac{e_0\,\Delta t}{K_i}
  + K_d\,\frac{e_0 - 2e_1 + e_2}{\Delta t}\right]$$

added to the link's target setting each step, floored at 0, capped at 1 for
non-pumps, with small-error dead-banding and an error-history reset when
successive errors differ by less than $10^{-4}$. The set-point is the rule's
last-compared premise — the premise both triggers the rule and defines what
the controller regulates toward. Adopted exactly; these are file semantics a
calibrated model depends on.

### 9.3 The Expression Language

Named variables and expressions, treatment relations (§8), and custom
groundwater relations (§3) share one expression language: three-level
precedence (addition, multiplication, exponentiation binding tightest and
associating rightward, so `a^b^c` is `a^(b^c)`), unary minus where no
operand precedes — negating the whole multiplicative term it opens, so
`-a·b^2` is `-(a·b^2)` — scientific-notation literals, case-insensitive
names resolved through the consumer's vocabulary, and nineteen functions
(`sin cos tan cot asin acos atan acot sinh cosh tanh coth abs sgn sqrt log
log10 exp step`).

Evaluation is **total**: roots and logarithms of non-positive arguments,
powers of non-positive bases, division by zero, and any NaN result evaluate
to zero. This is file semantics — calibrated models lean on it — and is
adopted; but because it makes an ill-posed relation read as "no flux" rather
than an error, the engine reports the first domain-guarded evaluation of
each expression as a warning, once, so a mistyped relation announces itself
without changing any result.

## 10. Time Integration and Coupling

### 10.1 The Cascade and Its Clocks

Per §1.1 the coupling is a cascade, one step at a time: the surface balance
supplies the network as a source term; the network supplies transport as a
velocity field; the two backward influences — subsurface discharge reading a
routed stage, inlet backflow — are lagged one step, so within a step the
influence graph is loop-free. This is what permits three clocks:

- the **hydrology clock**, split into a *wet* step (while precipitation, snow
  cover, surface runoff, or a draining control measure exists anywhere) and a
  longer *dry* step otherwise;
- the **routing clock**, governed by §6.5's error-controlled stepping,
  typically far shorter; and
- the **reporting clock**, at which results are recorded. Its first
  boundary is one report step after the simulation start, or the report
  start date where that falls later: a reporting instant closes an interval,
  and at the start no interval has elapsed. The earliest record therefore
  describes the state one step in, and no record describes the initial
  condition.

> **CORRESPONDENCE:** this matches the predecessor, and differs from the
> water-distribution engine, whose quasi-steady solution *is* defined at the
> start instant and is reported there. A reader comparing the two sees a
> drainage run's first record at $t = \Delta t_r$ and a distribution run's
> at $t = 0$; both are the earliest instant at which their engine has an
> answer.

The run's **duration** is the difference of two instants, each of them a
whole number of seconds: a day count times 86 400 plus the seconds past
midnight. It is therefore exact, and a run started at one minute past the
hour and ended at five past lasts 240 seconds.

> **DEVIATION from SWMM:** the predecessor holds both instants as decimal
> days and recovers the duration by subtracting them and multiplying by
> 86 400, then takes the floor. Neither instant is representable, and for
> many ordinary pairs the product lands a hair below the whole second:
> 00:01 to 00:05 gives 239.99999999999997, floored to 239. The run is then
> a second short, and its last reporting instant never arrives, so the
> results file holds one fewer period than the reporting clock calls for.
> The published Bellinge model is such a pair, 00:01 on one day to 23:59
> on the next: 172 679 seconds there against 172 680 here.
>
> Both engines agree wherever the arithmetic happens to land clean, which
> is why this shows up as an occasional missing final period rather than a
> systematic offset. Reproducing it would mean shortening a run to match a
> rounding artefact.
>
> *Source: `project.c:172` and `toolkit.c:254`, `floor((EndDateTime -
> StartDateTime) * SECperDAY)`; the run loop's `NewRoutingTime <
> RoutingDuration` in `swmm5.c:473`.*


A control measure is **draining** when, over one dry step with nothing
arriving and nothing evaporating, any flux within it or out of it would
reach the minimum-runoff rate of 0.001 in/hr ($7.0556\times10^{-9}$ m/s):
surface outflow, intake, pavement or soil percolation, exfiltration, or
drain flow. It is judged from the measure's present state, so a run resumed
from a checkpoint steps as an unbroken one does, a drain that will open
within the coming dry step counts already, and a measure holding water that
no longer moves does not hold the clock to its wet step.

> **CORRESPONDENCE:** the predecessor asks the same question of the step
> just taken, its inflow and its total evaporation included, and calls a
> measure with initial saturation draining at the start. Evaporation is left
> out here: it is a rate held constant over the step and is limited to the
> water present, so a longer step loses little by it, where counting it
> would hold the whole surface to the wet step for as long as any measure's
> soil stayed moist. The predecessor also looks only at what crosses the
> unit's boundary (inflow, surface outflow, drain flow, exfiltration), so
> water moving between a measure's layers alone holds this engine's clock to
> the wet step and not the predecessor's.
>
> *Source: `lidproc.c:432–441` (`HasWetLids`), `lid.c:1277`, and
> `runoff.c:322`.*

Every calendar quantity a forcing reads from these clocks, the hour of the
day behind an interpolated daily temperature (§3.1) and the day of the year
behind the sweeping season (§8.2) among them, is taken as §9.1 takes a
rule's: it is right on any date, before the origin of the day count or
after it.

Per routing period: hydrology advances by whole hydrology steps until it
covers the routing period's end; routing advances one trial step under §6.5's
transaction rules, taking hydrology's per-parcel outputs — **linearly
interpolated** to routing times — as lateral vertex inflows; every reporting
boundary passed is then serviced.

Hydrology steps truncate to end exactly at any gage's recording-interval
boundary and at evaporation-change dates, so forcing is constant within a
step; a wet step longer than a series-fed gage's recording interval is
reduced to it, with a warning. The evaporation-change dates are each midnight
for the daily sources of §3.1, each entry of a supplied series that alters the
rate, and each month boundary across which a monthly average or adjustment
alters it. Interpolation of hydrology outputs admits the
predecessor's stated exceptions, adopted as the reporting contract:
infiltration and evaporation rates hold piecewise-constant within a
hydrology step; subsurface elevation and moisture report end-of-step values.

**Reported precipitation is the precipitation that drove the computation.**

> **CORRESPONDENCE:** the predecessor re-derives reported rainfall at each
> report time by a one-second-advanced comparison against the gage's interval
> boundaries, so a report time in a recording gap reports zero and one at an
> interval boundary reports the *next* interval's intensity — a value the
> runoff computation has not yet seen. A reported rainfall series can thus be
> offset by an interval from the series that produced the reported runoff.
> This engine reports the forcing actually applied.
>
> *Source: `gage.c:31` (`OneSecond`) and `:561`.*

**Series extension** — delivering §2.9's per-consumer contract: outfall
stage, temperature, and rule-driven series actions **hold** their first or
last value outside the series' range; external inflows and external
accumulation loads read **zero** beyond it. An inflow series that ends
before the simulation therefore falls silently to nothing in the
predecessor; here the engine warns, once per series, when a consumed series
is exhausted before the run ends — a modelling error that produces a
plausible result should announce itself.

**Lateral inflows** are assembled at each routing step's start — hydrology
terms interpolated to the step time; external, sanitary, and RDII inflows
evaluated at the step-start date — with near-zero inflows truncated, and a
negative external inflow legal, booked as an outflow removing mass at the
vertex's concentration.

**Partial models** (§2.1) re-time the loop rather than emptying it: with no
conveyance compartment the clock advances on the smaller of the wet
hydrology and reporting steps; with no surface compartment, climate state
still advances so evaporation continues to apply. A surface replayed from a
runoff interface file (§14.8.2) computes nothing either, and its climate
state advances the same way.

### 10.2 Transactions

Every routing trial step of §6.5 is a **transaction**: a rejected step leaves
vertex, channel, structure, rule, and accounting state exactly as it was, per
§1.5. A trial is computed forward into its own result and committed only once
accepted, so nothing is ever rolled back and no snapshot of the accepted state
is taken.

That is a stronger guarantee than restoring a snapshot would be, and it is
why it carries none of the checkpoint's work: the checkpoint of §12.3 must
capture the accepted state in full, and this mechanism never has to name it.

### 10.3 Event Windows

An event list restricts routing to date windows: between events the routing
step stretches to the next hydrology or reporting time, no lateral inflows
apply, and no flow or constituent routing occurs — hydrology continues,
network state freezes. Rules, however, are **operator forcing, not routed
state**: they evaluate on their §9.1 clock through the gap, their actions
landing on the frozen settings, so the network resumes in the operating
state the schedule demands — a time-triggered pump command inside a gap
fires at its appointed time, never late. Overlapping events clip to the
next event's start.
These are user-declared semantics ("only route when it matters") and are
adopted.

The predecessor's **steady-state skip** — bypassing flow routing when no
control fired, the previous step's flow error was within 5 %, and no lateral
inflow moved by more than 5 % — is not carried.

> **CORRESPONDENCE:** the skip freezes the network state through periods it
> judges quiet by fixed tolerances, producing accepted states that are
> approximations by fiat — the class of result §6.4 exists to eliminate. Its
> purpose is wall-clock economy on long dry-weather stretches; this engine's
> sanctioned mechanism for the same economy is step growth under quiescence,
> where the §6.5 error estimate is what certifies the quiet. Continuous-run
> wall-clock differs; if dry-weather cost proves material on real corpora,
> the remedy is revisiting the growth policy, not reintroducing frozen state.
>
> *Source: `routing.c:383–386` (`isInSteadyState`), reached from `:240`.*

## 11. Conservation

### 11.1 The Ledgers

Five balances are tallied over the run, each reporting the error statistic

$$\varepsilon = 100\left(1 - \frac{\mathcal{O}}{\mathcal{I}}\right)$$

(sign-mirrored when a ledger has outflow but no inflow, and zero within an
agreement threshold: 0.0283 m³ — the predecessor's 1 ft³ — for the
volumetric ledgers, 0.001 mass units for the constituent pair), with $\mathcal{I}$ the accumulated inflow side and
$\mathcal{O}$ the outflow side:

- **Surface**: precipitation, run-on, and initial ponded and snow storage,
  against evaporation, infiltration, runoff, underdrain discharge, ploughed
  snow, and final ponded and snow storage.
- **Subsurface**: infiltration and initial storage against upper- and
  lower-zone evapotranspiration, deep percolation, lateral flow, and final
  storage.
- **Network flow** — the one signed ledger: wet-weather and RDII inflow and
  initial storage always on the inflow side; final storage, flooding,
  evaporation, and seepage always on the outflow side; sanitary,
  subsurface, and external inflows and the system outflow each placed by
  their sign. There is no reaction term: constituent decay is mass, not
  volume, and appears in the constituent ledger alone.
- **Constituent**, per pollutant, worst error reported: initial mass and all
  inflow loads (surface drainage from a served mesh among them, §15.11)
  against flooding, outflow, reaction, seepage, surface spill onto a served
  mesh, and final mass — signed cases handled at accumulation, count-unit
  pollutants reported as $\log_{10}$.
- **Surface loading**: initial buildup, accumulation, and deposition against
  sweeping, infiltration, BMP removal, wash-off, and final buildup.

These ledgers are definitions, not diagnostics: they state what the engine
means by conservation, and the implementation is judged against them — never
the reverse. The predecessor's unaccumulated flow-balance reaction slot and
its steady-flow initial/final storage asymmetry are bookkeeping defects of
its implementation and have no counterpart here.

### 11.2 Statistics

The engine accumulates per-object and numerical-performance statistics on
every accepted step. The catalogue is adopted from the predecessor and
enumerated here, because §14.9's report is defined against it: a statistic
absent from this list is a column that cannot be printed.

**The two families keep different windows.** Per-object statistics begin at
the **report start**, so a summary column and the results file describe the
same span of the run. Numerical-performance statistics span the whole run:
they describe the solver rather than the network, and steps taken before
reporting begins are still steps the run took. A report start earlier than
the simulation start is the simulation start. Every recorded instant is a
run time; §14.9 fixes the origin it prints against.

Time-weighted means are accumulated as $\sum x\,\Delta t$ against
$\sum \Delta t$ over the same steps, never as unweighted step means — the
step size varies, so the two differ.

**∥ Accumulation across objects.** Each object's statistics row is a
function of the accepted state and that row alone: no row reads another,
and the shared quantities the rows consume — the accepted state, each
vertex's assembled in- and outflows, each channel's classification — are
derived from the accepted state before any row updates. Deriving those
quantities and updating the rows may therefore run across objects in any
order, or concurrently, without changing a value; any whole-run scalar
accumulated alongside the rows is folded in a fixed object order
regardless of parallelism, so the statistics are bit-reproducible at any
width. The width is §6.4's.

**Surface.** Per parcel: precipitation, run-on, evaporation, infiltration
and runoff depths over the run; runoff separated into its impervious and
pervious shares; peak runoff rate; and the runoff coefficient, the ratio of
total runoff to total supply (precipitation plus run-on), zero when supply
is zero. Wash-off load per parcel and constituent. The parcel's
evaporation and infiltration each include its control measures' share —
evapotranspiration and native exfiltration respectively — exactly as the
reported instantaneous rates do (§3.4): a summary column and the rate it
summarises must mean the same thing, and the predecessor's summary books
both the same way.

**Control measures.** Per deployed unit: total inflow (captured runoff
plus direct rainfall), evapotranspiration, native infiltration, surface
outflow, drain outflow, and initial and final stored water, each a depth
over the unit's own footprint. §14.9's performance table is defined
against these seven and prints the unit's own balance error from them —
the initial storage and inflow against everything else — so a unit that
leaks is visible on its own row rather than diluted into the parcel.

**Subsurface.** Per aquifer: infiltration, evapotranspiration, deep
percolation and lateral-flow volumes, and time-weighted mean zone moisture
and water-table elevation.

**Vertices.** Time-weighted mean depth; maximum depth and its instant;
maximum hydraulic grade, the maximum depth referred to the invert; and the
maximum depth observed *at reporting instants*, which is not the maximum
over computational steps and is reported separately because a reader
comparing the report against the results file sees the latter.

Flooding: total flooded time, peak flooding rate and its instant, flooded
volume, and maximum ponded volume.

Surcharge, defined as depth above the highest connecting crown: total
surcharged time, the maximum height above that crown, and the minimum depth
below the rim reached while surcharged — zero when the vertex floods.

Inflow: maximum lateral inflow; maximum total inflow and its instant;
lateral and total inflow volumes; and the vertex flow-balance error, the
§11.1 error statistic applied to that vertex alone, with its inflow volume
against its outflow volume and storage change.

Storage vertices additionally: time-weighted mean volume, mean and maximum
percent full, maximum volume and its instant, evaporation and exfiltration
losses as percentages of the mean volume, and maximum outflow.

Outfalls additionally: the fraction of observed time discharging, the
time-weighted mean and maximum discharge, discharge volume, and discharged
load per constituent.

**Links.** Maximum $|flow|$ and its instant; maximum $|velocity|$; maximum
depth; the maximum flow as a fraction of the section's full-flow capacity
and the maximum depth as a fraction of its full depth; and time flowing
full.

Time-in-class, as fractions of observed time, over the §6.3 classification:
dry, dry at the upstream end, dry at the downstream end, subcritical,
supercritical, critical at the upstream end, critical at the downstream
end — subcritical and supercritical separated by the Froude number, which
the classification already forms. Two further fractions are tallied
independently, because a step is in exactly one flow class but may be in
neither, either, or both of these: the time the §6.3 normal-flow limiter
bound the flow, and the time §7.6 culvert inlet control capped it.

Conduit surcharge times: full at both ends, full at the upstream end alone,
full at the downstream end alone, above normal flow, and capacity-limited.

The **flow instability index**: the count of accepted steps at which a
link's flow reversed the sign of its change while both neighbouring changes
exceeded the flow tolerance — a step-to-step oscillation that a converged
solution should not show — as a fraction of accepted steps.

Pumps additionally: utilisation time, startups, minimum, time-weighted mean
and maximum flow, pumped volume, energy, and time off each end of the
characteristic.

**Constituents.** The §11.1 constituent ledger's inflow side is
accumulated *by origin* — dry weather, wet weather, subsurface, sewer, and
external — summing exactly to the total admitted load, so the constituent
balance is reportable by source in the same partition the volumetric ledger
uses. The total and its parts are booked in one place, from the same
per-origin quantities, so no rounding or clamp can open a gap between them.
Apportioning a single total by the volumetric shares would not do:
concentrations differ by origin, so a small high-concentration inflow would
be booked as though it carried the system average — a closed balance that
misattributes, which §1.8's stance forbids as firmly for reported
quantities as for solved ones.

Routing-interface inflow (§14.8) is external: it crosses the model
boundary, whatever produced it upstream.

An inlet transfer (§7.8) moves admitted load between vertices without
changing where it entered. The moved mass therefore leaves the origins in
the proportions standing at the bypass vertex and rejoins them at the
capture vertex. Backflow returning from a surcharged sewer is not a new
entry: it carries the composition of the vertex it returns from, or — with
nothing standing there to imitate — counts as wet weather, the only origin
a flooded street surface has.

Per-link cumulative transported load is tallied alongside.

**Numerical performance.** Accepted steps; rejected trials; the
degraded-accuracy tally of §6.5; minimum, maximum, and time-weighted mean
step size; mean iterations per step; the fraction of accepted steps that
reached the trial limit without converging; and the distribution of step
size over five bands spanning the step floor to the routing step, spaced
logarithmically. The top-five diagnostic lists — governing vertices,
least-stable links, most frequently non-converging vertices — accompany
them.

Three changes from the predecessor:

- **Off-curve time is booked to the correct end for every pump type.** The
  predecessor's summary prints low-end and high-end columns for all pumps,
  but only its Type 4 sets distinguishable markers; the other types set a
  flag colliding with the low-end marker, so their off-curve time all books
  high. The evident two-column intent is implemented.
- Steady-skip time vanishes with the skip (§10.3); step-rejection counts and
  the degraded-accuracy tallies of §6.5 take its place among the
  numerical-performance statistics.
- Per-object statistics are gated on the report start date; numerical-
  performance statistics span the whole run — the predecessor's split,
  adopted and stated rather than discovered.

Energy is tallied as $\rho g\,Q\,\Delta H$ per §7.1.

## 12. Session Interface

### 12.1 Lifecycle

The session is phased: **open** (parse, validate — §5's mutations applied
here) → **run**, stepwise or to completion → **results**.
The load also accepts the contents of the auxiliary records a model may
declare — daily climate records (§3.1) and external rain records (§14.12)
— supplied by the caller, which owns all file I/O; a model declaring an
auxiliary record the caller did not supply refuses the load with the
record named.
No entry point may fault for being called out of order. This engine meets
that by making the disallowed states unrepresentable rather than by
guarding against them: opening **is** the constructor, so an unopened
session cannot be held, and stepping past the end reports completion
rather than erroring. A phase enum and a phase error are one way to honour
the rule, not the rule itself; an engine whose type system already refuses
the ordering owes nothing further.

Between opening and the run the whole validated model is readable and
design parameters writable; during the run, current-time results, running
statistics, and to-date balances are readable, while writes are confined to
**boundary forcing and control state** (§12.4). After the run, results and
run-total balances are readable and nothing is writable.

The asymmetry is the contract, inherited from the predecessor because it is
right: **geometry is frozen once the run starts; forcing is not.**

### 12.2 Results Access

Results are served for every object at every reporting time, interpolated
per §10.1's contract, and identified by object identity — never by position
in an output artifact. What the predecessor's report-selection section does
to its binary file layout is a property of that file, handled at export
(§14); it does not shape this interface.

**Results streams fail apart.** A mesh run writes two results streams, the
network results (§14.9) and the surface results (§14.16), and neither
depends on the other. A write failure stops neither the run nor the other
stream: the first failure of each is held until the caller finishes the
results, and finishing seals every stream that met no failure. A stream
that failed is left without its epilog, so its reader refuses it as
unfinished.

Finishing reports the outcome of each stream separately, so a caller can
tell a failure of the surface results alone, where the network results are
complete and usable, from a failure of the network results. A caller that
asks only whether finishing succeeded is told of either failure, the
network's first: a surface failure is never reported as success.

### 12.3 Checkpointing

A checkpoint captures the **complete** state of §2.10 such that a run
restored from it continues bit-identically to one never interrupted. It is
the transaction snapshot of §10.2, persisted; one mechanism serves both.

Continuing bit-identically takes more than the physical state, because the
engine's own position in the run is not derivable from it. A checkpoint
therefore also carries:

| Kind | What |
|---|---|
| Clocks | The hydrology clock, and the instants the next report and the next rule evaluation fall due |
| Interpolation | The bracketing pair of lateral inflows and constituent masses the routing interpolates between, since a step resumed without them would ramp from zero |
| Accounting | The volume accumulators every §11 balance is built from |
| Position in supplied records | How far each supplied interface file has been read, and the day of the climate record in force |
| Latches | Every warning issued at most once per run, so a restored run neither repeats one nor swallows one |
| Output so far | The reporting snapshots and runtime notices already produced, and the interface-file records already collected |
| Overland surface | For a §15 mesh run: cell volumes, prognostic face and boundary discharges, the pending face accumulators, the active set and tier assignment (hysteresis and cadence are history, not derivable from depths), the lazy-source clock, each cell's remaining initial-loss capacity, the §15.8 ledger and march counters, and the §15.6 exchange bookkeeping — pending deliveries, banked outfall injection, delivered totals, per-point report accumulation, and the batch time accrued toward `COUPLING_SYNC` |

The last of those is what makes a checkpoint large: a restored run must be
able to write the whole run's results, not the part after the checkpoint.

**A run states whether it may be checkpointed**, because that guarantee is
the largest thing a run holds and most runs never use it. A session that
may be asked keeps every reporting instant, as above. One that will not be
asked keeps none: its results are written to the results file as they are
produced, and asking it for a checkpoint afterwards is refused rather than
answered with a checkpoint missing everything before the request. The
results file is identical either way — the choice decides what is held in
memory, never what is written. A model that saves a routing outflow file
keeps them regardless, since that file is built from the same instants
when the run ends (§14.8).

**Format.** The stamp `HYDRA-UDS-CHECKPOINT`, a 32-bit version, then a
fingerprint of the model the checkpoint came from, then the state. Every
quantity is a 64-bit float, in the engine's own units: a checkpoint that
narrowed one to single precision could not continue bit-identically, which
is the whole of what it promises, and a checkpoint converted to a model's
display units would restore something subtly other than what it saved.

The fingerprint is the counts of parcels, vertices, channels, constituents
and land uses, and a hash of every element identifier in model order. A
mesh run's overland section carries its own fingerprint besides — the
mesh's vertex coordinates and cell definitions hashed in model order —
because the model fingerprint does not see the mesh, and a checkpoint
restored onto a different terrain would put every volume on the wrong
cell. Counts
alone let a checkpoint load into a model with the same shape and different
elements, and let a reordered model load a checkpoint whose every value then
belongs to the wrong element. Hashing the identifiers costs one pass and
refuses both.

> **DEVIATION from SWMM:** the predecessor checks the counts and the unit
> system, and its own documentation states the rest of the risk plainly:
> "no test is made to insure that these components are of the same sub-type
> and maintain the same order as when the hot start file was created". A
> reordered model therefore restores every value onto the wrong element and
> runs. This engine refuses.
>
> *Source: `hotstart.c:20–25`, and `openHotstartFile2` which compares five
> counts and `UnitSystem`.*

**The §14.16 sidecar is a stream, not held state.** The reporting
snapshots a checkpoint carries rebuild the whole §14.9 results file, but
overland records are written to their sidecar as produced and never
retained — at mesh scale, holding them would multiply the checkpoint's
size by the surface. A resumed run's sidecar therefore begins at the
resume instant, and says so itself: its header's first-instant field is
the resume's first reporting instant. A reader wanting the whole run
reads both files.

The §14.9 results of the same resumed run do hold every instant, so the
two files number their records differently: a reader pairs them by time,
never by index, and an instant before the sidecar's first has no surface
record. A run resumed after its last reporting instant leaves a finished
sidecar holding no records at all.

**Supplied files are not in the checkpoint, and are checked against it.**
An interface file's contents belong to the caller, who read them and handed
them in; a checkpoint holds neither the bytes nor a copy of them, and a
restored run must be given the same files again. What it does hold is a
fingerprint of each, and how far into one the run had read where reading is
sequential at all. Two of the three formats are read by looking up an
instant rather than by advancing through the file, so for those there is no
position to carry and the fingerprint is the whole of the check.

Restoring against a file that differs is refused, and so is restoring
against no file where the run had one, or a file where it had none. Either
would continue a run on inflows that are not the ones it was receiving,
which is indistinguishable from a correct run until the results are
compared with something.

**No capability is refused.** Every state this engine holds is carried. Were
one added and not carried, a checkpoint of a model using it would restore it
from a default and continue plausibly and wrongly, so the rule that applies
is the ordinary one (§1.8): refuse with the capability named until its state
travels.

**Completeness is enforced where it can be, and checked where it cannot.**
Every type whose state a checkpoint carries is read field by field, with
the ones it does not carry named as such, so a field added to any of them
stops the engine building until it has been put in one group or the other.
That is a stronger guarantee than a test, because it does not depend on a
model exercising the field. What it cannot establish is that a field
written is the right value, or that the set of types is itself complete,
which is what the property below is for.

**The property is the contract, and is checked rather than asserted.** A
state omitted from a checkpoint does not fail; it continues from a default
and produces plausible results that differ from the uninterrupted run. The
test is therefore the property itself: run to an instant, checkpoint,
restore, continue, and compare against a run that was never interrupted.
That test is only meaningful where the state it covers is non-trivial at the
checkpoint instant, so a model exercising each kind above — mid-storm, with
snow on the ground, a control measure part full, a rule latched, an aquifer
charged — is part of the contract and not an implementation detail.

Checkpoints may be written at end of run or on demand mid-run, and loaded in
place of §6.7's initial-condition seeding. The persistence format is this
engine's own; the predecessor's hotstart files are an import and export
concern (§14), where their known omissions — control-measure layer state
lost entirely, surface buildup unreadable past one pollutant — are what the
import can and cannot recover, not limitations of this contract.

### 12.4 Mid-Run Forcing

During a run a caller may inject precipitation per gage (superseding the
gage's data source), lateral inflow per vertex, boundary stage per outfall,
and target settings per controllable link — the same vocabulary rules may
act on, under the same conflict resolution, logged in the action record.
Injection never mutates geometry, and no injection has undocumented side
effects on the stepping policy.

**An injection is an override, not a competing rule.** While one stands on
a link, vertex, outfall or gage, the model's own forcing for it does not
apply and no rule moves it; releasing it returns that element to the
model. This is the resolution the served lateral-inflow operation already
has, and it is the one a caller means: someone injecting a setting is
replacing the model's decision for that element, not entering a priority
contest with it. A caller who does want to compete writes a rule.

Every injection that changes a link's setting is logged in the action
record beside the rules', named as an injection, so a run driven partly
from outside can still be read afterwards.

**Every injection this section describes is served.** A control measure's
underdrain is addressed the way the model addresses its placement, by the
parcel hosting it and the design deployed there, and is set as a whole:
its six values describe one drain, and an opening head changed without a
closing head describes a drain that may never shut.

**A channel's loss coefficients and its flow limit are hydraulic
parameters, not geometry**, so injecting them is within the rule above: a
caller may raise a channel's entry, exit or average loss, or cap the flow
it carries, and release each back to the model's own. A flow limit of zero
is no limit, as it is in a model.

**A concentration is injected with the inflow it belongs to.** It applies
to the lateral inflow injected at that vertex and to nothing else: the
model's own inflows carry the concentrations the model gives them, and a
caller who wants to change those changes the inflow. An injected inflow
whose concentration is not given carries none, which is what an inflow of
clean water is.

**Precipitation is injected as an intensity** and supersedes the gage's
own record entirely, for every parcel the gage drives, until released. It
is not added to what the record holds: a caller who wanted the sum can
read the gage and inject it.
