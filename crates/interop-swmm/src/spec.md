# Urban Drainage — Interoperability Specification

This document holds §14 of the urban drainage specification: the predecessor
file formats, what importing them means, and what exporting to them promises.
It is the Tier 1 boundary of §1.4 — everything in it binds syntax and
interpretation, and nothing in it constrains how results are computed.

---

## 14. Interoperability

### 14.1 Stance

Import produces a §2 model from a predecessor input file; export writes
both the model (§14.13) and its results in forms the predecessor's readers
accept. The physics of §3–§12 is defined without reference to any of them.
Where the predecessor's file semantics presuppose behaviours this engine
does not have — reduced routing forms, approximation switches — import maps
them onto the model this engine does solve and **says so**: every
substitution, mutation, and interpretation decision surfaces as a named,
per-element notice, never a silent rewrite.

### 14.2 Input Grammar

The lexical layer is reproduced exactly. A line is at most 1024 characters,
the length re-measured up to the first `;` so overflow entirely within a
comment is legal; everything from `;` to end of line is cut before
tokenising; at most 40 tokens per line are read, separated by spaces, tabs,
carriage returns and newlines — tokens beyond the fortieth are ignored as
the predecessor ignores them, with a warning where it says nothing; a token
opening with a double quote runs to the next quote or newline — the only
way to carry a separator inside a value. Section
headers are tokens beginning `[`, matched case-insensitively. `[TITLE]`
accumulates up to three lines.

**A leading byte-order mark is not content.** Text editors on some
platforms open a UTF-8 file with the mark `EF BB BF` (U+FEFF). One such
mark at the very start of a model file, or of an external mesh file
(§14.15), is dropped before the first line is read, so the file means
exactly what it means without it. The mark is dropped nowhere else, and
files this engine writes never carry one.

An **unrecognised section header** leaves the reader sectionless: the
header is reported, and every subsequent line is discarded until the next
recognised header — the predecessor's accept-set, reproduced. The report
carries the count of lines discarded, which the predecessor never states.

The file is read in two passes: the first registers identifiers and counts
objects, the second parses data. **Forward references are legal** — every
identifier exists before any parameter is read — and duplicate identifiers
within a type are rejected. **Identifier matching is case-insensitive**, as
the predecessor's hash table is: `Node1` and `NODE1` are one identifier,
references resolve regardless of case, and a case-only re-declaration is
the duplicate it is everywhere else in the ecosystem. Objects keep their
as-written spelling for output. `[TITLE]` retains its first three lines; further
title lines are ignored, as the predecessor ignores them.

**A file may reopen any section.** All occurrences of a section are read as
one, their lines joined in file order at the place of the first occurrence,
so a file that splits a section and one that states it whole are the same
model. This settles the order of the objects several sections define
between them: vertices (`[JUNCTIONS]`, `[OUTFALLS]`, `[STORAGE]`,
`[DIVIDERS]`) and links (`[CONDUITS]`, `[PUMPS]`, `[ORIFICES]`, `[WEIRS]`,
`[OUTLETS]`) are each numbered section by section, in the order the
sections first appear, and by line within a section. A file that repeats no
section is therefore numbered in file order. Every reference to an object
resolves to that same number.

> **CORRESPONDENCE:** the predecessor numbers every vertex and every link in
> file order, whichever section its line is in. The two orders agree unless
> a file reopens a vertex section after another vertex section, or a link
> section after another link section: `[JUNCTIONS]` J1, `[STORAGE]` S1,
> `[JUNCTIONS]` J2 is numbered J1, J2, S1 here and J1, S1, J2 there. The number
> carries no physical meaning, but two things follow it. Results are listed
> in that order, so elements may appear in a different order in the two tools'
> output. And a file that identifies vertices or links by position alone, a
> hotstart file (§14.8) or a binary RDII file (§14.8.1), assigns its values to
> different elements when one tool wrote it and the other reads it.
>
> *Source: `input.c:300–361` (each such section registers its object at the
> running `Nobjects[NODE]` or `Nobjects[LINK]`) and `:728–748` (the data pass
> counts the same way).*

A numeric token must parse to a **finite** value: the spellings `nan` and
`inf` (any casing or sign) and magnitudes overflowing the double range are
refused as bad values, never admitted. This is a deviation from the
predecessor, whose `strtod`-based reader can accept them: a non-finite
parameter poisons every downstream computation while the continuity
statistics — NaN-blind by construction — still report zero error, which is
a confident wrong answer of exactly the kind this engine refuses to
produce.

### 14.3 Keyword Matching

One rule performs every keyword lookup — section names, option names, and
enumerated option values: the first table entry that is a **prefix** of the
token matches. Trailing characters are ignored; truncations are not
accepted. Two orderings are load-bearing and normative: `[INLET_USAGE]`
precedes `[INLET]`, so the longer name wins; `NODE` precedes `NODESTATS` in
`[REPORT]`, so the shorter wins. The `ALL` and `NONE` values of `[REPORT]`
lists compare by full string, so `ALLNODES` is an identifier there while a
keyword with trailing garbage matches elsewhere.

**Every token matched by prefix rather than equality raises a warning** —
the accept-set is the predecessor's, but a typo it would swallow is visible
here.

`NODESTATS` is honoured in its intended meaning: recognised, ignored, and
warned as deprecated.

> **CORRESPONDENCE:** the predecessor's own tolerate-and-ignore branch for
> `NODESTATS` is unreachable — the prefix rule parses the line as `NODES`, so
> `NODESTATS YES` aborts its run on an undefined node and `NODESTATS ALL`
> silently enlarges its output file. The intended branch is present in its
> source and cannot execute; this engine executes it. No working predecessor
> file is affected: the `YES` form never ran there at all.
>
> *Source: `input.c:798`; `keywords.c:111–113`; `report.c:106–123`.*

> **DEVIATION from SWMM:** the predecessor's grate-type table lists
> `P_BAR-50` before `P_BAR-50x100`, so its prefix matching resolves the
> token `P_BAR-50x100` to the *wrong* grate family. The token names a
> grate; this reader resolves it to the grate it names.

### 14.4 Options

The full option vocabulary is accepted; every default of the predecessor is
a default here, because an omitted keyword is part of what a file means.
Options fall into four classes:

**Mapped.** Time steps, dates (month/day/year with `-` or `/` separators,
three-letter month names, decimal-hour or h:m:s times), reporting controls,
process switches (`IGNORE_*`, with an object-free subsystem ignored
automatically), quality and infiltration selections, and the numerical
options that survive as this engine's own (`MIN_SURFAREA`,
`MAX_TRIALS`, `HEAD_TOLERANCE`, `VARIABLE_STEP` — whose value is the Courant
factor of §6.5 — `MINIMUM_STEP`, `MIN_SLOPE`, …) convert units and
carry over. `THREADS` maps to
the shared width of §6.4's ∥ iteration phases: an upper bound, honoured where the
execution environment offers concurrency and reduced to one where it does
not. §6.4 fixes the accumulation order, so every width computes identical
results; the option spends cores, never accuracy. Time-step interlocks
apply at validation as the predecessor's do: a report step below the routing
step is fatal, the dry hydrology step is raised to the wet, the routing step
is clamped to the wet.

**Substituted, with notice.** `FLOW_ROUTING STEADY` and `KINWAVE` (and the
legacy aliases `NF`, `KW`, `EKW`) select the one solver of §6; the run
notice names the requested form. `FLOW_ROUTING NONE` means ignore-routing,
as it does in the predecessor. `SURCHARGE_METHOD` in either value maps to
the §6.2 closure. `INERTIAL_DAMPING` in any value maps to the §6.3 taper.
`LENGTHENING_STEP` is accepted and ignored with a warning naming §6.5's
retirement. `NORMAL_FLOW_LIMITED` maps directly (§6.6 keeps its semantics).
`VARIABLE_STEP 0` sets the Courant factor to zero as it says, and carries a
notice, because in the predecessor that keyword is the whole of the
stepping and zero means a step that never moves. Here §6.5's error test is
a separate mechanism with a separate control, and it goes on sizing the
step underneath a model that asked for a fixed one — severalfold below it
on a network that is working. Two mechanisms, so two controls, and the
notice says which of them is about to bind and how to reach it. Setting
the session's `routing_err_tol` to zero gives the step the model alone
decides, which is the predecessor's stepping exactly.

**Accepted and inert, as in the predecessor.** `SLOPE_WEIGHTING` and
`COMPATIBILITY` parse and do nothing there and here.

**Timestamp convention.** Reported timestamps are exact.

> **CORRESPONDENCE:** the predecessor adds one millisecond to every
> conversion of elapsed time to a calendar date, so each reporting timestamp
> and date-driven lookup sits 1 ms past nominal. The offset is an epoch-
> arithmetic guard, not a semantic; timestamps here are exact, and a reader
> comparing timestamps across engines sees the millisecond.
>
> *Source: `swmm5.c:1591` — `datetime_addSeconds(StartDateTime, (elapsedMsec+1)/1000.0)`.*

### 14.5 Sections

The recognised section vocabulary is the predecessor's, each mapping to the
owning specification section for its semantics. The nine display-metadata
sections (`[MAP]`, `[COORDINATES]`, `[VERTICES]`, `[POLYGONS]`, `[SYMBOLS]`,
`[LABELS]`, `[BACKDROP]`, `[TAGS]`, `[PROFILES]`) carry no engine semantics:
they are parsed for well-formedness only and preserved verbatim for writers,
so applications may consume them and a load-and-save cycle keeps them. One
recorded exception: when a model carries an overland mesh, `[SYMBOLS]`
supplies the rain-gauge positions §15.7's interpolation reads — the
predecessor's convention, adopted with it (§14.15).

Within the per-object property sections — external inflows, sanitary
inflows, sewer inflows, treatment, land cover, and initial loadings — a
later line for the same object and slot **replaces** the earlier one, as it
does throughout the predecessor's ecosystem, and each override is reported.
Accumulating them would silently change what a legal file means.

**A storage unit's seepage tail.** After a storage unit's geometry,
surcharge depth and evaporation fraction, its line may carry Green-Ampt
seepage parameters: suction head, saturated conductivity, initial moisture
deficit. A *single* trailing value is the conductivity alone, with the
other two zero. That is the predecessor's own shorthand, and it is the
form real files use to say "no seepage" by writing a conductivity of zero.
Two trailing values are not a form, and a line carrying two is refused.
Seepage is proportional to conductivity, so a zero conductivity is no
seepage whatever the other two parameters say.

**An outfall's two optional tails** are a flap gate and the parcel its
outflow is routed to, in that order, and either may be given without the
other. Both are read here whenever they are present. A `FREE` or `NORMAL`
outfall carries no stage-data column, but the predecessor's interface
still emits one as a `*` placeholder (`OUT1 98.0 FREE * NO`), and the
successor's reader skips it; this reader skips it likewise, so the tails
stay aligned in both layouts. A routed-to parcel of `*` is no routing,
the same null the divider's link column already admits.

> **DEVIATION from SWMM:** the predecessor tests the two tails with
> `ntoks == n` and `ntoks == n+1` rather than by length, so a line
> carrying *both* satisfies only the second: the parcel is read and the
> flap gate is silently discarded, leaving the outfall ungated. Its own
> documented format for the section lists `(flapGate) (routeTo)` as
> independently optional, so the gate is read here. A file giving only one
> of the two behaves identically in both.
>
> *Source: `node.c:outfall_readParams`, `:1392` and `:1399`.*

`[REPORT]`'s dual grammar is reproduced: six yes/no directives (a seventh,
`NODESTATS`, is the deprecated form §14.3 honours) and three list-valued
ones (`SUBCATCHMENTS`, `NODES`, `LINKS`) whose `ALL`/`NONE`/
identifier lists select which objects a **predecessor-format export**
carries. They do not restrict this engine's own results access (§12.2).

### 14.6 Unit-Dependent Relations

Seven relations are defined by the predecessor in the *user's* unit system,
so their file coefficients change meaning with the flow-units selection.
This list is authoritative — it is longer than the predecessor's manual
acknowledges — and each entry names its conversion treatment:

| Relation | Treatment at import |
|---|---|
| Control-measure underdrain equation (§3) | coefficient converted to SI-dimensional form; the optional multiplier curve stays raw and is looked up with the offset-relative head expressed in the file's rain-depth unit — the same boundary-moves-to-the-edges rule as user-written expressions |
| Groundwater lateral-flow power function (§3) | coefficients converted per their exponents |
| Weir discharge coefficients, including coefficient curves (§7.3) | converted to the SI dimension of their relation; the embankment weir's published-chart coefficient likewise — the predecessor's $1/0.552$ SI rescale *is* this conversion |
| Outlet power-function coefficient and rating curves (§7.4) | converted per the exponent; ratings pointwise |
| Storage area/volume/depth relations (§2.6) | functional coefficients converted per their exponents; tabular curves pointwise |
| Divider rules (§7.5) | reduced-form semantics; not evaluated by this engine |
| User-written expressions: groundwater flow, deep percolation, treatment (§9.3) | **evaluated in the file's unit system**: inputs are presented to the expression in the units its author wrote it for, and the result is converted — a formula cannot be dimensionally converted, so the boundary moves to its edges |

### 14.7 Validation and Mutation

A behaviourally faithful reading of a predecessor file is the
**post-validation** model. Validation both refuses and rewrites, and both
halves are part of what a file means.

**Fatal rules** — the predecessor's cross-object refusals, adopted:
ambiguous parcel outlet; ground elevation below the initial water table;
aquifer parameters outside their physical range; initial depth above maximum; negative integrated storage volume; ambiguous
gage station; inconsistent co-gage formats; a gage series shared with
another consumer; a recording interval coarser than its series; a flat
transect; a negative unit-hydrograph time-to-peak or monthly $R$ sum above
1.01; cyclic treatment dependencies; non-increasing curve abscissae or
series timestamps. Diagnostics are reported exhaustively — the
predecessor's 100-error reporting cap is not carried.

An aquifer is refused, by name, unless all of these hold, whether or not a
parcel subscribes to it:

- porosity is greater than zero;
- wilting point is below field capacity, and field capacity below porosity;
- saturated conductivity is greater than zero;
- conductivity slope and tension slope are not negative;
- the upper evaporation fraction and the lower evaporation depth are not
  negative;
- the upper evaporation pattern, where one is named, is monthly;
- the initial water table is not below the aquifer bottom;
- the initial upper-zone moisture lies between the wilting point and the
  porosity, both included.

A parcel's groundwater line may override the bottom elevation, the initial
water table and the initial moisture. The water-table and moisture rules
then apply again to the values the parcel ends up with, its own where given
and the aquifer's otherwise, and a failure is reported against the parcel.
The ground-elevation rule reads the water table the same way: a parcel's
ground is compared with its own water table where it gives one.

> **CORRESPONDENCE:** the aquifer rules are the predecessor's own, with the
> same strictness at each limit, and every rule it has is here. One thing
> differs. The predecessor never checks a parcel's overrides against these
> rules: a moisture override above porosity is silently clamped, one below
> the wilting point creates water where the zone is brought back to it, and a
> water table under the bottom starts the run with a negative saturated
> depth. None of those is a state an aquifer can hold, so all three are
> refused here.
>
> *Source: `gwater.c` — `gwater_validateAquifer`, called for every aquifer,
> and `gwater_validate`, which fills a parcel's missing values and checks
> only its ground elevation.*

**Mutations** — each applied as the predecessor applies it, and each
**warning with the element's name**, because a silent rewrite is a model the
user did not author:

- a vertex's maximum depth raised to the crown of its highest connecting
  link, with the predecessor's exemptions (pumps and bottom orifices
  exempt; downstream vertices raised only by channels; storage vertices
  skipped unless carrying a surcharge allowance);
- a regulator crest below its downstream vertex's invert raised to that
  invert — **unconditionally**, where the predecessor applies it under
  dynamic wave only, since this engine has no other mode; a file whose
  meaning depended on the reduced-form escape differs, with the notice
  naming each regulator;
- channel slope floored at the minimum-slope option, and the degenerate
  drop-exceeds-length geometry falling back to $\Delta z / L$;
- an adverse-slope channel reversed internally, all reported flows carrying
  the direction multiplier so output keeps the user's orientation;
- a negative invert offset zeroed; offsets converted between the height and
  elevation conventions per the option;
- parcel imperviousness above 100 % capped at 100 %; the five parcel
  geometry parameters rejected only for being negative;
- infeasible cross-section radii enlarged to their geometric minimum;
- street sections compiled to transects (§5.6), inlet placements
  shape-checked, invalid placements removed;
- equivalent lengths and surface areas computed for orifices and weirs
  (§7.2–§7.3);
- a sanitary inflow's pattern slots **sorted by the patterns' declared
  types**, monthly, daily, hourly then weekend, whatever order the line
  listed them in. Where two patterns share a type only the later one
  survives, and the discarded one is named.

**Advisories.** Import additionally flags, without mutating: stub channels
short enough to Courant-limit the run (§6.5); rules mixing `AND` and `OR`
whose firing depends on the precedence correction (§9.1); a user-dimensioned
ellipse cross-section, which the predecessor evaluated at fixed proportions
regardless of the entered width (§5.4); a storage vertex draining through a
zero-geometry channel, which conveys nothing (§7.9) — the vessel fills,
seeps, and floods, and the notice names it so the author knows the
connector is a plug rather than a pipe.

> **CORRESPONDENCE:** the slot a pattern is written in carries no meaning in
> either engine, and neither is the position wrong: every pattern applies
> its own declared type's multiplier, so listing an hourly pattern first —
> which is what almost every model does, having only one — is ordinary and
> is not flagged. What the sort decides is what happens to a *second*
> pattern of the same type. There the predecessor keeps the later one and
> drops the earlier silently, where multiplying the two would compound
> factors the author wrote as alternatives. That case is reproduced and
> named, because a discarded pattern is a line of the model that did
> nothing.
>
> *Source: `inflow.c:402` — `inflow_initDwfInflow`, filling
> `tmpPattern[Pattern[p].type]` so a repeated type overwrites; evaluated by
> `inflow.c:432` and `getPatternFactor`, which dispatch on the pattern's own
> type and never on its slot.*

**Tidal boundary curves** are indexed by clock time.

> **CORRESPONDENCE:** the predecessor indexes a tidal stage curve by elapsed
> routing time from the curve's first hour, coinciding with clock time only
> for midnight starts — a 06:00 start applies the tide six hours out of
> phase. Nothing about a tide is relative to when a simulation began; this
> engine indexes by clock time, and import notices any non-midnight start
> whose tidal results differ accordingly.
>
> *Source: `node.c:1446–1452` against `:1454–1458`.*

### 14.8 Interface Files

Rainfall, runoff, and RDII interface files are declared per the
predecessor's syntax, the hotstart type alone holding `USE` and `SAVE`
separately so one run may both load and save. The RDII
(§14.8.1), runoff (§14.8.2) and rainfall (§14.8.3) formats are all served,
each read and written. Routing interface files:
inflow files are read-only boundary inflows, outflow files written from
outlet vertices, one file never serving both roles in a run; values
interpolate between bracketing periods, unmatched pollutants read as zero,
and flows convert from the *file's* declared units. A file's span is served
inclusive of both its end instants, and an instant within a millisecond of
either end is inside it; beyond that the file contributes nothing rather than
its nearest record held flat, which would invent hours of inflow. That
tolerance is part of the definition and not a rounding convenience: the
instants being compared are absolute epoch seconds, whose representable
values are already spaced a fraction of a microsecond apart, so a tolerance
finer than that is no tolerance at all — and a run whose clock reaches the
file's last instant by accumulating steps rather than by the same arithmetic
would lose that period's inflow entirely. Declared counts are
bounded (100 constituents, 100 000 nodes) — each period allocates their
product, so an unbounded declaration would let a kilobyte-scale file
demand gigabytes. A run resumed from a
runoff interface file starts with cold antecedent state, the file replaying
results rather than state, and the engine says so at start-up (§14.8.2).

**Predecessor hotstart files** (`SWMM5-HOTSTART` versions 3 and 4; the
1–2 layouts are refused with a typed error, their node-record tails and
groundwater prefixes being formats this engine does not read) are an import
and export format for the checkpoint contract of §12.3. The version-4
storage residence time is read only from version-4 files. Import recovers
what the format carries and names what it cannot: control-measure layer
state is absent from the format entirely. Surface buildup is read in the
layout the predecessor's writer actually emits — $P$ doubles per land-use ×
pollutant slot, of which the leading one is the value — so multi-pollutant
files restore completely and the stream stays aligned; this engine's export
emits the identical layout. Export writes version 4, complete but for the
named control-measure omission; this engine's own checkpoints (§12.3) are
the lossless form.

The format names no object. State is written and restored by position, and
the only check it allows is that the object counts and the flow units match
the model's. A file is therefore meaningful only for a model whose objects
are numbered as the writer's were. A file the predecessor wrote for a model
that reopens a vertex or link section may not meet that condition (§14.2):
the counts match, and the state is restored to the wrong elements. The same
holds for a file this engine writes from such a model and the predecessor
reads.

> **CORRESPONDENCE:** the predecessor's hotstart writer emits
> `Nobjects[POLLUT]` doubles per buildup slot while its reader consumes
> one, so its own reader misreads every multi-pollutant file it writes —
> the stream misaligns at the first land-use block and everything after
> restores as garbage. This engine reads the writer's true layout instead:
> multi-pollutant hotstart files restore correctly here and cannot restore
> correctly in the tool that wrote them.
>
> *Source: `hotstart.c:414–423` (writer, `fwrite(x, sizeof(double),
> Nobjects[POLLUT], f)` inside the per-pollutant loop) against `:483–491`
> (reader, one `readDouble` per slot).*

#### 14.8.1 RDII interface files

An RDII interface file replays a hydrograph of rainfall-derived infiltration
and inflow per vertex, so a model whose unit hydrographs and rainfall have
not changed need not recompute them. It is read (`USE`) in either of the
predecessor's two encodings, chosen by the first ten bytes: `SWMM5-RDII`
begins the binary form, and anything else is parsed as the text form. It is
written (`SAVE`) in the text form. The two usages are exclusive, as the
predecessor's single slot makes them: a file is read or written, never both
in one run.

**Binary.** The stamp, then a signed 32-bit step in seconds, a signed 32-bit
vertex count, and that many signed 32-bit values, followed by one record per
period: a date as the predecessor's decimal day, then one 32-bit float of
flow per vertex in declaration order. A non-positive step or count is
refused. Flows are in the units of the model that wrote the file, which the
format does not record.

**Text.** A first line whose first token is `SWMM5`, a title line, the step
in seconds, a constituent count (always 1), a line whose second token names
the flow units, a vertex count, that many lines each naming a vertex, and a
column-heading line. Then one line per vertex per period: the vertex's name,
year, month, day, hour, minute, second, and flow. Unlike the binary form the
text form declares its units, and flows convert from them.

> **DEVIATION from SWMM:** the binary form identifies its vertices by
> *position in the writing model's vertex array*, not by name, so a file is
> readable only against a model whose vertices are ordered exactly as the
> writer's were. The predecessor checks only that the vertex at each stored
> position happens to have RDII defined, which a reordered or edited model
> can satisfy while every hydrograph lands on the wrong vertex. This engine
> applies the same check and adds the one the format allows: a stored
> position outside the model's range, or one naming a vertex without RDII,
> is a refusal naming the file rather than a silent misassignment. What
> remains is inherent to the format: a position that lands on a different
> vertex which also has RDII cannot be told from a right one. A model that
> reopens a vertex section is one way to arrive there, because the two tools
> then number its vertices differently (§14.2).
>
> *Source: `rdii.c:1156` (writer stores `j`, the array index) against
> `:583–587` (reader indexes `Node[j]` and tests `rdiiInflow` alone).*

> **DEVIATION from SWMM:** the text form carries the vertex's name on every
> data row and the predecessor reads it into a variable its own comment marks
> "not used", matching rows to vertices by position instead. A file whose
> rows are ordered differently from its header is therefore read without
> complaint and every hydrograph is misassigned. This engine matches each row
> by the name the row carries, so such a file reads correctly; a row naming a
> vertex absent from the header is a refusal.
>
> *Source: `rdii.c:698` (`char s[MAXLINE+1]; // node ID label (not used)`)
> and `:705–708` (parsed, then discarded in favour of the loop index).*

**In time.** A record's flows apply from its own instant until the next
record's, and the file is read forward once rather than searched: before the
first record and after the last, the hydrograph is zero. Routing interface
files interpolate between bracketing periods and these do not, which is the
predecessor's behaviour and the right one for this file — an RDII hydrograph
is a volume already apportioned to a step, and interpolating it would move
water between steps that the unit hydrographs put where they did.

**Writing.** Export emits the text form. It is the encoding that survives a
model whose vertices have been reordered, it declares its own units, and it
is the one a modeller can read; the binary form's only advantage is size,
which the format's inability to identify its own vertices does not earn.
Both forms are read.

A record is written at each hydrology step, carrying the flow that step
convolved, and the declared step is the longer of the model's two hydrology
steps. That value bounds every gap between records, since a hydrology step is
one of the two and may only be shortened by a gage boundary, so the written
hydrograph is continuous: no instant of the run falls outside some record's
window. Where the run took the shorter step the windows overlap, which
costs nothing, because a reader takes the last record at or before the
instant it wants.

> **DEVIATION from SWMM:** the predecessor writes on a uniform grid, its
> RDII step being its wet step, because its convolution runs on that grid.
> This engine convolves on the hydrology clock, which alternates between the
> wet and dry steps, and writes what it computed rather than resampling it.
> A file written here therefore reproduces the run that wrote it exactly,
> where a uniform grid would have to interpolate the dry-weather recession
> or carry it at the wet step's density.
>
> *Source: `rdii.c:733` — `RdiiStep = WetStep`.*

#### 14.8.2 Runoff interface files

A runoff interface file replays a hydrology run so its routing can be redone
without recomputing the surface. It is the heavier of the two savings an
interface file offers, and the narrower: it replays *results*, not state.

Reading (`USE`) and writing (`SAVE`) are both served, and a model declares one
or the other, never both: a run either replays a hydrology or records the one
it computes. Supplying a file to replay to a run that is recording one is
refused for the same reason, rather than silently producing a file that merely
copies its input.

**Layout.** The stamp `SWMM5-RUNOFF`, then four signed 32-bit values: the
parcel count, the constituent count, the writing model's flow unit as the
predecessor's own enumeration, and the number of steps. Then one record per
step: a 32-bit float of the step's length in seconds, followed per parcel by
`8 + c` 32-bit floats, where `c` is the constituent count — rainfall
intensity, snow depth, evaporation loss, infiltration loss, runoff flow,
groundwater flow, groundwater elevation, soil moisture, and then one washoff
concentration per constituent, in that order.

**What it drives.** Everything the surface would have produced: runoff flow
and its washoff concentrations reach the network, groundwater flow, elevation
and soil moisture reach the aquifer, and snow depth and the evaporation and
infiltration losses stand in for what the compartment would have computed.
The hydrology is not run at all, which is the point.

**Units.** Values are in the units of the model that wrote the file, which is
why the flow unit is recorded. That word also fixes the unit *system*, since
each of the six belongs to one, so a file written by a US model cannot be
read into an SI one without the mismatch being seen.

**Identity.** The format holds no names. A file is matched to a model by
parcel count, constituent count and flow unit alone, and those three
agreeing is the whole of the check available.

> **DEVIATION from SWMM:** the counts agreeing is a weak test — two models
> with the same number of parcels and constituents accept each other's files
> and every hydrograph lands on the wrong parcel — and the format offers
> nothing better, since it stores no identity at all. The predecessor makes
> that check and says nothing further. This engine makes the same check,
> because there is no other, and additionally reports at start-up that the
> parcels were matched by position: a modeller who has reordered a parcel
> list since writing the file is told what the run assumed rather than left
> to discover it in the results. The check cannot be strengthened; what is
> removed is its silence.
>
> *Source: `runoff.c:379–383` — `nSubcatch`, `nPollut` and `flowUnits`
> compared, and nothing else.*

**Writing.** A record is written at the end of every hydrology step, from the
start of the run rather than from the reporting start, and each carries that
step's own length in seconds. Both follow from what the file is for: a run
replays it step by step in place of the surface, so a file written at the
reporting cadence, or beginning where reporting begins, could not replay the
run that produced it. Under a wet/dry split the step lengths differ from record
to record, which is why the length is stored per record and not once in the
header.

The values written are the same nine per parcel that the results file reports
for that parcel (§14.9), converted from the engine's own units to the writing
model's, which is the exact inverse of the conversion a reader applies. The
step count in the header is the number of records the run actually produced,
so a run that stops early still leaves a file that describes itself correctly.

> **DEVIATION from SWMM:** the predecessor's rainfall column holds whatever the
> gage last reported to the *results* file, not the intensity that drove the
> step being saved. In a three-hour run at a fifteen-minute step this leaves the
> column zero in eleven records of twelve, while the parcel is visibly producing
> runoff from rain throughout. This engine writes the intensity that drove each
> step, so the column means what its name says and a replayed run reports the
> rainfall that produced its flows.
>
> *Source: `subcatch.c:876` reads `Gage[k].reportRainfall`, which `gage.c:573`
> sets only when a reporting instant falls due; `runoff.c:290` saves at every
> runoff step.*

> **DEVIATION from SWMM:** the predecessor does not read its own file back
> faithfully. Its writer records evaporation as a depth per day and its reader
> divides by a depth per hour, so the value is recovered twenty-four times too
> large; its writer multiplies groundwater flow by the parcel's area and its
> reader does not divide by it, so that flow is recovered scaled by an area;
> and its writer stores the water-table elevation while its reader subtracts it
> from the aquifer bottom instead of the bottom from it, inverting the depth.
> This engine writes and reads one convention, the writer's, so a file it
> writes replays as the run that wrote it. The consequence is worth stating
> plainly: the predecessor reading a file this engine wrote will misread those
> three fields, and it misreads its own files the same way.
>
> *Source: writer at `subcatch.c:885` (evaporation), `:905` (groundwater flow,
> area-multiplied) and `:907` (water-table elevation); reader at `runoff.c:452`,
> `:461` and `:462–463`.*

**Balances.** A replayed run reports no surface or subsurface balance
(§11.1). The file carries the flows those compartments produced, not the
rainfall, storage and losses a balance is made of, and a balance built from
untouched accumulators would read as a compartment conserving perfectly
while never having run. The network balance is unaffected, since the
replayed flows reach it as any other lateral would.

**Running past the file.** A file covering less of the clock than the run
asks for is not an error: it is said once, and the surface contributes
nothing from there on. Refusing at that point would discard a run already
mostly done, and continuing in silence would lose the surface part way
through without saying so.

**Antecedent state.** A run reading one begins with cold antecedent state:
the file carries what the surface produced, not the moisture, depression
storage and buildup it produced them from. The engine says so at start-up
rather than presenting the run as a continuation.

#### 14.8.3 Rainfall interface files

A rainfall interface file is a cache of parsed external rain records
(§14.12). Reading archival records is the slow part of starting a run that
uses them, so the predecessor parses once, normalises what it read, and
keeps the result; a later run reads the cache instead of the records.
Reading (`USE`) and writing (`SAVE`) are both served. The scratch mode
builds the same file and discards it, so it is not written and the results
are identical either way.

**Layout.** The stamp `SWMM5-RAIN`, ten bytes with no terminator, then a
signed 32-bit gage count. Then one header per gage, each 1037 bytes: the
recording station's identifier in 1025 bytes, padded with zero bytes, then
three signed 32-bit values — the recording interval in seconds, the first
byte of that gage's readings, and the byte one past their last. The
readings follow, each a 64-bit decimal day (§14.1) and a 32-bit depth.

The offsets are absolute positions in the file, so a gage's readings can be
found without reading any other gage's. They are also signed 32-bit, which
is the format's own limit: it cannot describe a file of two gigabytes or
more, and this engine refuses to write one rather than emit an offset that
has wrapped.

**Identity.** A gage is matched to the file by its recording *station*
identifier, not by the gage's own name — one station's record may feed
gages named differently in different models, which is the point of caching
it. A gage whose station does not appear, or whose byte range is empty, is
refused by name: the file is an input its results depend on, and a gage
silently reading nothing is a dry model.

> This is the opposite of the runoff format (§14.8.2), which stores no
> identity at all and can only count. The difference is the formats', not a
> choice available here.

**Units and meaning.** Every reading is a depth in inches, accumulated over
the gage's recording interval, whatever the gage declared. The predecessor
normalises on the way in: a record read as an intensity is multiplied by
the interval, a cumulative record is differenced against the running total,
and a record in millimetres is divided by 25.4. A gage's declared form
therefore describes its *record*, not this file, and a run reading one
reads interval depths whichever form it declares. This engine writes and
reads the same normalisation, so a model's own unit system converts on the
way out of the file and never appears in it.

> *Source: `rain.c:1028–1043` normalises by `RainType` and then by
> `UnitsFactor`; `gage.c:293` converts back for metric models, its comment
> stating that depths on the interface file are in inches; `rain.c:407`
> reads every gage as interval depths regardless of its declared form.*

**Zero readings.** A reading of zero is written like any other and skipped
when read: a gage advances to its next non-zero depth, so the periods
between are dry rather than absent. Writing them costs twelve bytes each
and keeps a record's own spacing visible in the file it was cached from.

> **CORRESPONDENCE:** the predecessor's own description of this format says
> it stores each period with non-zero rain. Its writer stores every reading
> it parsed, zero or not, and its reader skips the zeros while advancing.
> The behaviour is consistent; only the description is wrong. This engine
> follows the behaviour, since that is what the files hold.
>
> *Source: `rain.c:27–38` (the description) against `rain.c:1044–1046`
> (the writer, which excludes only missing readings) and `gage.c:668–693`
> (the reader, which loops while the converted value is zero).*

> **DEVIATION from SWMM:** the predecessor writes the station field from an
> uninitialised buffer, so the bytes after the identifier's terminator are
> whatever was on its stack — two files it writes from the same record
> differ, and neither is reproducible. This engine writes zeros there. Both
> readers stop at the terminator, so nothing reads differently; what
> changes is that a file this engine writes can be compared with another.
>
> *Source: `rain.c:216` declares `char staID[MAXMSG+1]` as a local,
> `:255–257` copies the identifier into it and writes all 1025 bytes.*

**Precision.** Depths are stored at single precision, so a run reading a
cache is not bit-identical to the run that wrote it: a depth of 0.4 inches
returns as 0.40000000596, and the runoff it drives differs in its last bit.
The cache is a cache of a record, not of a result, and this is the record's
own resolution being rounded rather than a result being approximated.

**Which gages appear.** Only those sourcing an external record. A gage
reading an inline series has nothing to cache and is absent, so a model
whose gages all read series writes a file declaring no gages. Reading such
a file back is not an error in itself; a gage looking for a station in it
is the thing that fails.

**Writing.** The predecessor writes the file in two passes, laying down
placeholder headers and returning to overwrite each with the byte range its
gage's readings turned out to occupy. This engine knows every reading
before it writes anything, so it computes the ranges first and writes the
file once. The bytes are the same.

#### 14.8.4 Control-measure report files

A deployment line (`[LID_USAGE]`) may name a report file, and each
declaring unit gets one: a tab-separated text file recording the unit's
internal water movement at every hydrology step, the one view of a
control measure finer than the §14.9 performance table's totals. The
engine gathers the records and writes the file's bytes on request; the
caller supplies the destination, as for every §14.8 file. The gathered
records are collected output and ride the checkpoint (§12.3).

**Layout** is the predecessor's exactly, tab-separated: the stamp line
`SWMM5 LID Report File`, the project title, the unit's identity, two
header rows, a units row, and a rule; then one row per hydrology step —
a `month/day/year hour:minute:second` stamp, elapsed hours, eight flux
columns in the file's rain-rate unit (total inflow, total
evapotranspiration, surface infiltration, pavement percolation, soil
percolation, storage exfiltration, surface outflow, drain outflow), and
four state columns (surface, pavement and storage levels in the
rain-depth unit; soil moisture as a content fraction).

**Dry compression**, the predecessor's: a row is dry when inflow,
surface outflow, drain outflow, storage exfiltration and
evapotranspiration are all below the 0.001 in/hr minimum-runoff
threshold. The first dry row after a wet one is written, later dry rows
are withheld, and the last withheld row is written when the unit rewets,
so a dry spell appears as its two end rows.

**Column semantics** follow the §3.4 template. A pavement layer holds no
water, so its level prints zero and its percolation prints the surface
intake it passes through. A swale's ground loss is its surface
infiltration and its storage exfiltration is zero. A barrel has storage
alone: its fluxes beyond inflow and drain print zero.

### 14.9 Output

**The binary results file** is written to the predecessor's layout: magic
number 516114522, version 52004 (the pinned predecessor's 5.2.4 encoded as
major·10⁴ + minor·10³ + patch), flow-units code, object counts, identifier
tables, pollutant unit codes, static property tables, result-variable code
lists, the reporting clock, fixed-size per-period records (subcatchment,
node, link, and the fifteen system series, in user units), and the six-int
epilog readers locate by seeking back from end of file. Per-object records
appear only for objects the `[REPORT]` selection flagged, and the stored
start date is backdated one period when reporting starts after the
simulation, both as the predecessor's readers expect. Node and link values
are period-interpolated; the period-averaged variant is served as the
predecessor defines it, settings exempted.

**A reported precipitation is a lookup, not a leftover.** The subcatchment
record's precipitation is the gage's rate for the recording interval that
contains the reporting instant, carrying the monthly adjustment in force
there. It is not the rate the last completed hydrology step ran on: the
hydrology and reporting clocks are independent (§10.1), so a step's rate
belongs to a window that need not contain the instant being stamped, and on
a run where the two happen to align it lands one interval early. Every other
field of the record is live state read at the instant. The runoff interface
file of §14.8.2 keeps the step's own rate instead, because its rows are
steps rather than reporting instants.

> **CORRESPONDENCE:** the predecessor keeps two rainfall values per gage for
> exactly this reason: the one its runoff step consumes, and a separate
> reported one re-evaluated at every reporting instant.
>
> *Source: `gage.c:535` — `gage_setReportRainfall`, called from
> `output.c:593` before each period's subcatchment records are written.*

> **CORRESPONDENCE:** the surface *loss* rates are stamped the other way
> round, and this engine does not follow. The predecessor's runoff clock
> runs ahead of its routing clock, so when a period is written the
> hydrology step *opening* at that instant has already been taken, and the
> infiltration and evaporation rates written are that step's. Here the
> surface stands exactly at the instant, and the rates written are those of
> the step that closed there. On a run whose hydrology and reporting clocks
> align, the two series are the same values one period apart; the §11.1
> volumes are identical either way, because nothing about the accounting
> depends on which period carries a rate. Matching the predecessor would
> mean stamping an instant with a step not yet taken, which is a property
> of its loop order rather than a definition of the format.
>
> *Source: `swmm5.c:589` — `while (NewRunoffTime < nextRoutingTime)
> runoff_execute();` before `routing_execute`; `subcatch.c:885` takes
> `infilLoss` and `evapLoss` unweighted while runoff is interpolated.*

**Reading binary results** is the same format's other half, and the one
filesystem carve-out inside this engine: results files can dwarf the model
that produced them, so the reader operates on an explicitly supplied path
and seeks — metadata, one period, one element's series, or a sequential
scan visiting every period once — rather than requiring the whole file in
memory (the same carve-out, for the same
reason, as the water-distribution engine's results reader). Opening
validates before serving: the leading and trailing magic numbers, the
version, the epilog's section positions against the actual file length
(header, identifier tables, property tables, and the fixed-size period
records must tile the file exactly), and the stored error code — a file
whose writer recorded an error, or whose geometry does not reconcile, is
refused with a message naming what failed rather than misread. Values are
served as stored — in the file's declared unit system, per-object records
gated by the `[REPORT]` selection — with the metadata carrying everything
a consumer needs to interpret them: unit codes, object identifiers in
record order, pollutant names and concentration units, and the reporting
clock (including undoing the backdated start, so served times are true
record instants). Reading the metadata costs a number of file reads that
follows its size in bytes, not the number of fields in it: a large model
has tens of thousands of identifiers, and every open and every resume
reads them all.

**The text report** reproduces the predecessor's layout, not merely its
content. The report is a compatibility surface: it is read by people
diffing this engine against the predecessor and by tools that parse the
predecessor's reports, and both fail on a report that carries the right
numbers in a different shape. So block order, block titles and their
asterisk rules, column headings and their unit rows, dashed table rules,
field widths, and decimal places are the predecessor's, and a block with
nothing to report prints the predecessor's sentence saying so rather than
an empty table.

The blocks, in order: the banner and title; the analysis-options summary,
including the process-model checklist; the control-actions log; the runoff
quantity and quality continuity balances; the flow routing and quality
routing continuity balances; the highest continuity errors, time-step
critical elements, flow instability indexes, and non-converging vertices;
the routing time-step summary; for a run serving an overland mesh
(§15), the overland flow continuity balance and the overland time-step
summary, in that order, between the routing continuity balances and the
highest-continuity-errors list — blocks the predecessor never prints
because it cannot run a mesh model, laid out in the house style of
their neighbours; then the per-object summary tables —
subcatchment runoff, control-measure performance, subcatchment washoff,
node depth, node inflow, node
surcharge, node flooding, storage volume, outfall loading, link flow, flow
classification, conduit surcharge, pumping, and link pollutant load — each
drawn from the §11.2 catalogue. The control-measure performance table
prints one row per deployed unit — the §11.2 balance as depths over the
unit's footprint in the report's depth unit, and the unit's own balance
error, 100 when the unit never saw water, the predecessor's convention —
and prints only when a control measure is deployed. Continuity blocks whose subject is absent
from the model do not print; the runoff blocks require a surface, the
quality blocks require a constituent.

The runoff quantity block prints the predecessor's rows and the
predecessor's meaning: water a parcel sheds onto another parcel is a
transfer inside the surface compartment, so it appears in no system row —
the Surface Runoff row is net of run-on, water the surface delivered to
the drainage network. The internal §11.1 surface ledger stays gross (a
transfer is an arrival on one side and a departure on the other, and the
two cancel in the error), and the per-parcel summary keeps each parcel's
own books, run-on included. A reader diffing this report against the
predecessor's must never mistake bookkeeping for physics.

**`[REPORT]` gates the body**, as it does in the predecessor. `DISABLED`
suppresses everything the run produced, leaving the banner. `CONTINUITY`
gates the four continuity balances (and the overland one with them),
`FLOWSTATS` the diagnostics and the routing time-step summary together
(and the overland time-step summary with them), and `CONTROLS` the
control-actions log. The overland flow continuity balance prints the
§15.8 ledger as volume rows — initial storage, rainfall, evaporation,
infiltration, junction drainage, junction spill, outfall injection,
outfall withdrawal, boundary inflow, boundary outflow, final storage —
and its closure as the continuity error, in the report's volume units. The
flow routing continuity balance of a coupled run additionally carries
the §15.8 named pair, surface drainage among its inflows and surface
spill among its outflows, and its error term accounts for both. The
overland time-step summary prints the march's whole-run counts: base
substeps, macro cycles, active-set rebuilds, the minimum and average
base step, and the peak active-cell count (§15.4.4). The highest continuity errors list names the vertices whose own §11.1
balance closes worst, skipping terminal vertices — with nothing leaving by
a link the balance says nothing about the solver — and vertices that barely
saw water, below the predecessor's threshold of a tenth of a cubic foot,
where a percentage of almost nothing is noise.

**Not carried: the input echo.** The predecessor's `INPUT` flag prints an
element count and summaries of the gages, parcels, vertices, links, cross
sections and shapes before the results. This engine parses the flag and
prints none of it. The echo restates the model file rather than the run, so
a reader holding the report also holds its source; a reader who needs it
reads the model. This is a stated gap, not an oversight, and it is the one
place the report is not section-for-section with the predecessor's.

Volumes print in acre-feet and 10⁶ gallons under US flow units,
hectare-metres and 10⁶ litres under SI; depths in inches or millimetres.
Pollutant loads — the quality continuity balances, the subcatchment washoff
summary, the outfall loading summary, and the link pollutant load summary —
print in the predecessor's load units: pounds under US flow units,
kilograms under SI, and log₁₀ of the count (zero when the count is zero)
for count-type constituents, each column labelled with its unit word.
Instants print as the predecessor's elapsed `days hr:min`, measured from
the **report start** and never negative; control actions print as absolute
dates.

> **CORRESPONDENCE:** the origin is the report start in both engines, and
> the choice is easy to get wrong. Per-object statistics begin at the report
> start (§11.2), so measuring their instants from the simulation start
> would print an origin the numbers themselves never see. A model that
> reports four hours into a two-day run has every instant column shifted by
> those four hours between the two conventions, with nothing on the page to
> say which is meant.
>
> *Source: `swmm5.c:1567` — `x = aDate - ReportStart`, and
> `project.c:151` — `ReportStart = MAX(ReportStart, StartDateTime)`.*

Four content differences are inherent and carried openly: the
flow-classification table's adjusted/actual length ratio is identically 1
(§6.5 retired the transform, the column stays for layout); the pumping
table's off-curve columns are both live for every pump type (§11.2); the
step statistics report rejections and degraded-accuracy tallies in place of
steady-state-skip time (§10.3), so the predecessor's steady-state row is
absent rather than zero; and the banner names this engine and its version,
never the predecessor's — a report is evidence of what produced it, and a
reader who cannot tell the two apart cannot use it as evidence.

### 14.10 Diagnostics

Import, validation, and export diagnostics are this engine's own, typed and
exhaustive. The predecessor's numeric error catalogue is a property of its
API, not of its files, and is not an interoperability surface — nothing in a
model file names an error code.

**Repair by omission.** A refusal is additionally marked *repairable by
omission* when neutralising its line — commenting it out — leaves a model
the predecessor accepts with identical meaning. Exactly one refusal
qualifies today: the unknown-`[OPTIONS]`-keyword refusal. Every option has
a default, and the predecessor refuses the keyword too, so omission is the
only reading the two implementations share; vendor dialects that write
extra option keywords become importable without admitting anything the
predecessor would run differently. The marking is advisory: a consumer may
comment the named line and re-read, and must surface the repair rather
than apply it silently. No other refusal qualifies — values, identifiers,
and structure all carry meaning that omission would change.

### 14.11 Recognition

This engine answers the foundation layer's recognition question
(foundation contract §2.5) — "are these bytes yours?" — so an application
holding a model of unknown provenance can route it without guessing. The
verdict is derived from section names alone, requiring no field parsing. A
leading byte-order mark is dropped first, as §14.2 drops it when reading:

| Condition | Verdict |
|---|---|
| The first non-whitespace byte is neither `[` nor `;` (not INP-shaped) | `no` |
| Any **EPANET-exclusive** section is present | `no`, with a reason naming the tool and the giveaway section |
| At least one **SWMM-exclusive** section is present | `definite` |
| Otherwise (INP-shaped, nothing foreign, nothing exclusive) | `plausible` |

The SWMM-exclusive sections are those §14.5 defines that EPANET's input
format does not also define:

`[ADJUSTMENTS]`, `[AQUIFERS]`, `[CONDUITS]`, `[COVERAGES]`, `[DIVIDERS]`,
`[DWF]`, `[EVAPORATION]`, `[GWF]`, `[HYDROGRAPHS]`, `[INFILTRATION]`,
`[INFLOWS]`, `[LANDUSES]`, `[LID_CONTROLS]`, `[LID_USAGE]`, `[LOADINGS]`,
`[LOSSES]`, `[ORIFICES]`, `[OUTFALLS]`, `[OUTLETS]`, `[POLLUTANTS]`,
`[POLYGONS]`, `[PROFILES]`, `[RAINGAGES]`, `[SNOWPACKS]`, `[STORAGE]`,
`[SUBAREAS]`, `[SUBCATCHMENTS]`, `[TEMPERATURE]`, `[TRANSECTS]`,
`[TREATMENT]`, `[WEIRS]`, `[XSECTIONS]`.

The EPANET-exclusive sections — foreign markers that settle the question
against this engine, outranking any shared section — are:

`[DEMANDS]`, `[EMITTERS]`, `[ENERGY]`, `[LEAKAGE]`, `[MIXING]`, `[PIPES]`,
`[QUALITY]`, `[REACTIONS]`, `[RESERVOIRS]`, `[ROUGHNESS]`, `[SOURCES]`,
`[STATUS]`, `[TANKS]`, `[TIMES]`, `[VALVES]`.

Sections both formats declare — `[TITLE]`, `[OPTIONS]`, `[JUNCTIONS]`,
`[PUMPS]`, `[CURVES]`, `[PATTERNS]`, `[CONTROLS]`, `[REPORT]`, `[TAGS]`,
`[COORDINATES]`, `[VERTICES]`, `[LABELS]`, `[BACKDROP]` — carry no evidence
either way. A model built only from these is genuinely indistinguishable
from a water-distribution model by section vocabulary, and `plausible` is
the honest answer.

These two marker lists are the mirror image of the water-distribution
engine's (its model spec §4.1.3): each engine names the other's exclusive
sections as its own foreign markers, so any INP file both engines see gets
complementary verdicts and routing never has to break a tie between them.

**Recognition is stricter than parsing, deliberately.** §14.2's grammar
discards unrecognised sections rather than rejecting the file, and that
remains true when this engine is asked to parse by name. Recognition
governs only *automatic routing*, where a wrong guess silently produces a
confident wrong answer. Naming the engine explicitly supplies the evidence
recognition lacked.

### 14.12 External Rain Records

A precipitation gage may source its record from an external file (§2.4 of
the model specification): the gage declares a file name, a station
identifier, and the record's depth unit. The engine performs no file I/O —
the caller reads the file and supplies its text at load (§12.1); this
section defines what that text means.

The served format is the predecessor's **user-prepared** station format:
one reading per line,

```text
station  year  month  day  hour  minute  value
```

seven whitespace-separated fields, with blank lines and lines opening `;`
ignored. Readings for stations other than the gage's are skipped — one file
may interleave many stations — and intervals with no reading are dry, so a
record lists wet minutes only. Values are read in the record's own declared
unit (`IN` or `MM`, defaulting to the model unit system's depth unit) and
converted to the model's; their meaning — intensity, volume, or cumulative
volume over the gage's recording interval, stamped at interval start — is
the gage's declaration, exactly as for a supplied series (§3.1 of the
hydrology specification). A malformed line is a parse error naming its line
number, never skipped.

**Hour 24 is the following midnight.** A reading stamped hour 24 and minute
0 is the midnight that *ends* the named day, which is 00:00 of the day
after it. The convention comes from the published station records, whose
days run 01:00 through 24:00 rather than 00:00 through 23:00, and files
exported from them carry it into user-prepared records. Seventeen of the
predecessor's own regression models are unreadable without it.

No other hour above 23 is accepted. The predecessor encodes any hour as a
fraction of a day and adds it, so it reads 25 or 99 as silently as it reads
24, rolling into whatever day the arithmetic lands on. That is not a
convention and there is no record layout in which it means anything, so
here it stays a parse error naming its line: a seven-field line with an
hour of 99 is a file whose columns are not what the reader thinks, and
reading it as four days later hides that.

#### 14.12.1 Archival station records

The predecessor also reads the layouts national weather services publish.
All of them are served here: the US National Weather Service's fixed-field
tape layout, its space- and comma-delimited DSI exports, its online
retrieval exports, and the Environment-Canada hourly and quarter-hourly
layouts.

An archival record parses into exactly what a rainfall interface file
holds (§14.8.3): depths in inches over a recording interval the file
itself declares. That is not a convenience — it is what the archives are,
and it is why the interface file has that shape at all. A caller therefore
reads an archive and a cache of one through the same path.

**A gage declares nothing.** Which layout a file is written in is
recognised from the file, not from the model: a modeller who swaps a
station export for an archive of the same weather changes the file and
nothing else. A file that is neither is refused naming both reasons, since
either could be the one the reader meant.

**Which layout, and at what interval.** The layout is recognised from the
first five lines, and the recording interval from the element code the
line carries: `HPCP` is hourly, `QPCP` and `QGAG` are quarter-hourly. A
file whose element code is none of those is not one of these layouts, and
is refused rather than read at a guessed interval.

**The stamp is the end of its interval.** A reading marked 01:00 in an
hourly record is the hour that *ended* at 01:00, so every reading is
shifted back one interval to the instant it began. Reading them as
starting instants shifts a whole record forward by an hour, which no
single value reveals.

**Values are hundredths of an inch.** A reading of 9999 or more is
missing, as is one flagged `M`, and so is every reading inside a deleted
or missing period. A missing reading is not a dry one: it is absent from
the record this parse produces, and the gage's own treatment of a gap
applies.

**Accumulation periods.** A flag `a` opens a period whose readings were
not measured separately, and a later `A` closes it carrying the total that
fell across the whole of it. That total is divided evenly among the
intervals from the opening instant to the closing one inclusive, and each
receives its share. An accumulation whose total is missing contributes
nothing but is still counted as that many missing periods.

> **DEVIATION from SWMM:** the predecessor divides an accumulated total
> evenly and says nothing about having done so. A modeller reading the
> results sees a uniform hour of rain where the record only ever claimed a
> total. This engine divides it the same way, because any other division
> would be invented, and reports each accumulation period it spread, with
> its span and total, so the uniformity is known to be an artefact of the
> record rather than a measurement.
>
> *Source: `rain.c:saveAccumRainfall`, which spreads `v/n` and writes each
> interval.*

**The Environment-Canada layouts.** One line per station per day, its
readings in fixed seven-character groups: twenty-four of them for an
hourly record, ninety-six for a quarter-hourly one. Values are tenths of a
millimetre, and −99999 is missing. The stamp is the end of its interval
here too, so the first group of a day is the interval that ended at that
day's midnight and belongs to the day before.

A line declares which quantity it carries, and a line that is not rainfall
is skipped rather than read as though it were: 123 is rainfall in the
hourly layouts, 159 in the quarter-hourly one.

> **DEVIATION from SWMM:** the hourly Environment-Canada layout writes its
> year in three digits as the year less 1900, so 120 is 2020. The
> predecessor adds 1000 to any such value and 2000 to a value below 100,
> putting a 2020 record in the year 1120 and a 1995 one in 2095. Neither
> is a year a weather record refers to, and the effect is silent: the
> readings land nine centuries from the simulation and the gage receives
> nothing at all, with no message. This engine reads the field as the
> convention defines it.
>
> *Source: `rain.c:937–938`, and a record whose year field is 120 lands in
> 1120 when the reference implementation reads it.*

**The online retrieval exports.** One reading per line, and neither the
date nor the value is at a column the layout fixes. The quantity's own
name in the header line marks the column its values are written in, and
the date's column is eleven characters before the last colon of the first
line that names a station, which is the colon inside that line's clock.
Both are read from the file rather than assumed, because a file that
carries an extra column moves them.

Midnight belongs to the day before: a reading marked 00:00 is the interval
that ended at that midnight. Values are decimal inches where the field
carries a decimal point and hundredths where it does not, which is how a
newer export and an older one are told apart.

**Condition codes.** `{` and `}` mark a deleted period, `[` and `]` a
missing one, and a reading carrying any of the four is absent. They mark
their own readings and no others: an unflagged reading between an opening
bracket and its closing one is an ordinary measurement.

> **CORRESPONDENCE:** the brackets read as though they opened and closed a
> span, and the predecessor's own variable is named for a period. It
> recomputes that variable from each reading's flag, so the span never
> outlives the reading that opened it, and an unflagged reading inside one
> is kept. This engine keeps it too: these records are written by the
> agency that publishes them, and what matters is reading the file the way
> its writer's tool does.
>
> *Source: `rain.c:828–833`, where `setCondition` runs on every reading
> and an unflagged one sets the condition back to none. A record bracketed
> at 02:00 and 04:00 keeps its 03:00 reading when the reference
> implementation reads it.*

### 14.13 Model Export

Export writes a §2 model as predecessor input text. It is the other half of
§14.2's grammar and §14.5's section vocabulary: the columns export writes
are the columns import reads, so this section defines only what the
direction itself decides, never the layouts again.

#### 14.13.1 What Is Written

**The exported model is the post-validation model (§14.7), not the file as
authored.** Import refuses, rewrites, and derives; a model in memory has
already been through all three. Export therefore writes maximum depths
raised to their crowns, regulator crests lifted to their downstream
inverts, slopes floored, capped imperviousness, and enlarged infeasible
radii — each as a plain value, with nothing marking it as a rewrite.

This is the honest reading and it has a consequence worth stating plainly:
**export is not a round trip through the original file.** A file that
imports with mutation warnings, exported and compared against its source,
differs everywhere a warning was raised. The engine holds a model, not a
document; a consumer wanting the author's text must keep the author's text.

Two mutations are *presentation* rather than substance, and export undoes
them so the written file reads as its author wrote it:

- an adverse-slope channel, reversed internally, is written in the user's
  orientation with its original end order and sign conventions;
- invert offsets are written in the convention the model's own option
  declares, height or elevation, not the internal one. §14.7 resolves
  every offset to a height above its vertex's invert; under the elevation
  convention export adds that invert back, for each end of the link. A
  height written into an elevation column would re-import far below the
  invert and be zeroed.

Quantities import *derives* are not written: the equivalent lengths and
surface areas computed for orifices and weirs (§7.2–§7.3), and the
transects compiled from street sections (§5.6). A street is written as a
street, because that is what its author wrote and what its inlet placements
name; writing its compiled transect instead would re-import as a model with
no streets in it.

#### 14.13.2 The Round-Trip Contract

Three properties define correctness, in ascending strength:

1. **Semantic round trip.** Import, export, and import again yields a model
   identical to the first — every value, every identifier, every
   relationship. This is the property that matters, and it is the one the
   corpus is tested against.

   *Identical* is exact wherever a quantity's conversion is a
   multiplication, which is almost everywhere. It is exact **to
   floating-point rounding** where export must invert a relation that
   import compiled, because such an inversion passes through a root:
   §14.13.5's storage shapes are the case that exists today. The
   distinction is worth drawing rather than blurring into a general
   tolerance — a value that comes back differing in its last digit is
   reporting the arithmetic it travelled through, and a value that comes
   back differing in its third is reporting a defect.
2. **Writer idempotence.** The second export is byte-identical to the
   first. A writer that is semantically correct but not idempotent hides a
   value that survives one cycle and drifts on the next.
3. **Mutation quiescence.** Re-importing an exported file raises none of
   §14.7's mutation warnings. The mutations were applied before the file
   was written, so a second import finds nothing left to rewrite; a warning
   on re-import means export wrote something import did not mean. The
   reversal of an adverse-slope channel is the one that recurs, because
   §14.13.1 undoes it in the file.

> **OPEN DEFECT:** a sediment-filled circular conduit breaks the first
> property once validated. §14.7's pass raises both of its offsets by the
> depth of the fill, raises no warning, and leaves nothing in the model to
> say that it has. A validated model is therefore exported with the raised
> offsets, and validating it again after re-import raises them by the fill
> a second time, once more on every such cycle. Export cannot correct this,
> because it cannot tell a raised offset from an authored one. A model
> exported as parsed, before that pass, is not affected. Whether the fill
> belongs in the stored offset at all is undecided.

These are properties of the writer, so they are established against
models rather than argued: a fixture exercising one feature at a time
proves each in isolation, and a body of real models proves that nothing
was assumed about a column whose meaning differs from its neighbours'.
Both are needed, and neither substitutes for the other — a fixture
contains only what its author thought to include, while a real model
exercises a hundred sections and localises nothing.

The fixture half compares the **whole** model, every field, in US and SI
units, both as parsed and after §14.7. A comparison that names the fields
it checks says nothing about the field nobody named, which is how a value
import accepts comes to be dropped or written in internal units. Where the
comparison has to allow a difference, the allowance states its reason.

The third is the sharpest test of the first. A depth already at its crown
cannot be raised again, a floored slope cannot be floored further — so any
mutation warning on re-import localises the defect to the section that
raised it.

Advisories (§14.7) are exempt: they flag properties of the model itself — a
stub channel, an ambiguous pattern slot — and survive export because they
describe something export faithfully preserved.

#### 14.13.3 Units and Numeric Form

Every stored quantity is written in the unit system the model's own
flow-units selection declares, by the **exact inverse** of the conversion
import applied (§14.6). The seven unit-dependent relations invert by their
own entries in that table: coefficients converted per their exponents,
curves pointwise, and user-written expressions written unchanged — an
expression was never converted, only its inputs and result were, so there
is nothing to invert.

Numbers are written in **shortest round-trip decimal form**: the fewest
digits that re-read as the same value. Fixed precision is not sufficient
and the failure is not hypothetical — a tolerance or a decay constant set
programmatically can sit below any fixed decimal precision, serialise as
zero, and re-read as a value no test can satisfy. Where the predecessor's
own readers require a fixed form for a field, that field's entry in §14.5
governs and the constraint is noted there.

Undoing a conversion of more than one step is not always its exact
inverse: each step rounds, and the result can land a unit in the last place
away from the number that reproduces the stored value. The property is the
re-read value, so where the computed number does not re-import exactly and
a neighbouring number does, the neighbour is written.

The conversions a reader applies to climate values are inverted like any
other. The longitude correction of `[TEMPERATURE]`'s `SNOWMELT` line is
stated in minutes and held in seconds. `[ADJUSTMENTS]` states a temperature
adjustment as a *difference* on the file's scale, so it inverts by the
scale's factor alone with no 32° shift, and an evaporation adjustment as
the file's depth per day.

Time-valued fields are written in the clock forms §14.4 defines, never as
bare numbers. A bare number re-reads as decimal hours, so a duration
written plainly would multiply by 3600 on every save-and-load cycle.

The one exception is a time-series time that no clock form can state. The
reader keeps a decimal-hours series time as given but rounds a clock string
to the whole second (§14.4), so a time between whole seconds, or before
zero, is written as the decimal hours that re-read to it. That is a bare
number in the unit the reader assigns a bare number, so nothing compounds.

Identifiers are written quoted when they contain any separator §14.2's
lexer would split on, and unquoted otherwise, so that an identifier
survives a cycle whatever it contains.

#### 14.13.4 Defaults and Omission

A field is written when it differs from the value import would assume in
its absence, and omitted when it matches. The exception is a field whose
import default is *derived* from another field rather than fixed: those are
always written, because omitting them makes the re-read value depend on a
neighbour that may itself have changed.

Omission is never used to express meaning. A value that is absent because
it is the default and a value that is absent because it is unset must not
be the same file, so any model state with no defaulted spelling is written
explicitly.

Most sections are read by position, so an omitted value that has a written
value after it needs the placeholder its reader skips. Leaving it out
moves every later column one place left: a temperature file with no start
date, or a weir with a coefficient curve and no road surface, writes `*`
there.

A parcel whose infiltration relation is not the one the `INFILTRATION`
option selects names its own at the end of its `[INFILTRATION]` row, since
the numbers alone would be read as the option's relation.

#### 14.13.5 Sections and Ordering

Sections are written in a fixed order — the predecessor's own, so a reader
comparing an exported file against a hand-authored one finds them where it
expects — and a section with nothing to write is omitted entirely rather
than written empty.

**Objects are therefore grouped by kind, and a file that interleaved them
does not come back interleaved.** Each kind has one section, so a model
whose author wrote weirs above conduits returns with the same links
registered in a different order. Every reference between objects resolves
by identifier, so nothing in the model changes meaning — but registration
order is the order §14.9's results file lists elements in, so a
save-and-reload can renumber the records a consumer reads positionally.
That is a property of grouping the sections, which the format requires;
it is stated here because it is invisible in the model and visible in the
results.

A list spanning kinds — cross-section assignments are the case today —
follows that same grouping rather than registration order. Following
registration order would make the first export and the second disagree,
since the first is what reordered the objects: the model would be right
both times and neither file would be canonical.

**Analytical relations are written as some member of the family that
reproduces them, not as the parameters their author wrote.** Import
compiles the analytical storage shapes to $A = a_0 + a_1y + a_2y^2$,
keeping the shape's name and discarding its axes. The engine solves
$A(y)$ and re-import recompiles whatever is written, so export solves for
parameters reproducing the stored coefficients. Where that system is
underdetermined — a cone's coefficients satisfy $a_1^2 = 4a_0a_2$
identically, leaving two independent equations in three unknowns — export
takes the symmetric member, the circular cone. A pyramid's parameters are
uniquely recoverable and come back as written. Every member of such a
family is the same storage unit as far as the engine is concerned, which
is what makes the choice free rather than lossy.

The nine display-metadata sections (§14.5) are written from what import
preserved, verbatim, in their original order. They carry no engine
semantics, so export neither validates nor normalises them; a consumer that
put them there gets them back.

`[REPORT]`'s selection lists round-trip as authored, including the
`ALL`/`NONE` spellings, because they select what a results export carries
(§14.9) and rewriting `ALL` as an enumeration would silently freeze a
selection that was meant to follow the model. A list too long for §14.2's
line limits continues on further lines under the same directive, which the
reader accumulates. The limit applies to the line as written, padding
included, so a wide name in one list shortens the rows of the others.

Auxiliary files are written **by name only**: the declarations naming
climate records, rain records, hotstart state, and interface files are
preserved, and their contents are not written. The engine performs no file
I/O (§12.1), and a declaration is part of the model while the file it names
is not.

#### 14.13.6 What Export Loses, and What It Refuses

Three things do not survive, all of them document rather than model, and
all of them stated here so no consumer discovers them by comparison:

- **Comments.** Every `;` comment, including the descriptive ones the
  predecessor's own interface writes above object definitions.
- **Original section order and whitespace.** §14.13.5's fixed order and
  column layout replace whatever the source used.
- **Unrecognised sections.** §14.2 discards them at import for forward
  compatibility, so there is nothing left to write.

> **OPEN DEFECT:** one piece of the model is lost as well, at import rather
> than export. Horton and Green-Ampt each have a plain and a modified form,
> and a parcel's `[INFILTRATION]` row may name either. The model keeps the
> relation's family and parameters but not which form the row named, so the
> parcel runs the modified form exactly when the `INFILTRATION` option names
> it, and the plain form otherwise. A row that asked for the other form has
> lost its word before export begins. Whether the model should keep it is
> undecided.

> **CORRESPONDENCE:** the predecessor's interface preserves a file's
> comments and its own object-description comments across a save. It can,
> because it holds the document; this engine holds the model. An
> application that must keep a user's comments has to keep the source text
> alongside the model, and the interface layer is where that belongs.

Export **refuses**, rather than writing something that will not re-read,
when the model holds state with no spelling in the format: an identifier
containing a line break, a quantity that is not finite, or a construct
built programmatically that the grammar has no form for. A refusal names
the element and what about it cannot be written. Silently dropping such
state would produce a file that imports cleanly and means something else,
which is the one outcome worse than failing to write at all.

### 14.14 External Climate Records

A model may source daily temperature, evaporation and wind from a climate
file rather than from the input (§3.1 of the hydrology specification). The
engine performs no file I/O — the caller reads the file and supplies its
text at load (§12.1); this section defines what that text means.

The served format is the predecessor's **user-prepared** climate format:
one record per line,

```text
station  year  month  day  tmax  tmin  (evap)  (wind)
```

whitespace-separated, with `*` in any value position meaning the day has
no reading for that quantity and the trailing two optional. Blank lines
and lines opening `;` are ignored. A day absent from the file, or absent a
quantity, inherits the most recent recorded value rather than a default,
so a file may list only the days on which something changed.

**Column units.** Temperatures are in the model's own temperature unit,
°F for a model in US units and °C for one in SI. Evaporation is the
model's depth unit per day, inches or millimetres. Wind is **miles per
hour in both unit systems**, which is not the model's speed unit and not
what the same quantity means when declared as monthly averages.

> **CORRESPONDENCE:** the predecessor converts a monthly wind declaration
> out of the user's unit system and reads the climate file's wind column
> without converting it, so the two ways of declaring the same quantity
> disagree about units for a model in SI: `120` means 120 km/h as a
> monthly average and 120 mph read from a file. This engine reproduces the
> file semantics, because the column's meaning is part of the format and a
> file must read here as it reads there.
>
> *Source: `climate.c:setTemp`, `Wind.ws = Wind.aws[mon-1] /
> UCF(WINDSPEED);` against `Wind.ws = FileValue[WIND];`.*

#### 14.14.1 Archival climate records

The predecessor also reads the layouts national climate services publish,
alongside the user-prepared climate file of §14.12. Three are served here:
the US National Climatic Data Center's TD-3200 fixed-field layout, the
Environment-Canada DLY02 and DLY04 daily layouts, and the NCDC Global
Historical Climatology Network Daily exports.

A climate record carries four daily quantities, any subset of which a file
may hold: maximum air temperature, minimum air temperature, pan
evaporation, and wind speed. Everything a climate file supplies is daily,
and the engine's own sub-daily temperature curve (§3.1) is built from the
day's two extremes rather than read.

**A declaration names a file, not a format.** As with rain (§14.12.1),
which layout a file is written in is recognised from the file itself. A
file matching none of them is refused naming every layout it was tested
against, since any of them could be the one the modeller meant.

**Which layout.** The first line decides, and the tests are applied in a
fixed order because they are not mutually exclusive by construction:

1. **TD-3200** if the line begins `DLY` and carries `9999` at columns
   23–27.
2. **DLY02/DLY04** if the line is at least 233 characters and the element
   code at columns 13–16 is 1, 2 or 151.
3. **User-prepared** (§14.12) if the line reads as a station name followed
   by a year, a month, a day and at least one value.
4. **GHCN-Daily** if the line is a header naming a `DATE` field and at
   least one of `TMIN`, `TMAX`, `EVAP`, `WDMV` or `AWND`.

**A file is read a month at a time.** The reader positions itself at the
first line whose year and month are the ones wanted, then consumes lines
until it meets one belonging to a later month. That line is kept rather
than discarded: it is the first line of the next month's read. A day
absent from the file holds the last value read for that quantity rather
than reverting to a default, which is what makes a file of monthly
extremes usable at all.

> **DEVIATION from SWMM:** the predecessor decides a line belongs to a
> later month with `year > current || month > current`, which is not a
> date comparison. A line dated an earlier year but a later month — which
> is every January-to-December wrap in a file whose months run backwards,
> and any out-of-order line — ends the month's read early, and the days
> after it silently hold the previous month's values. This engine compares
> the year and month as one date.
>
> *Source: `climate.c:readFileValues`, `if ( y > FileYear || m >
> FileMonth ) return;`.*

**The TD-3200 layout.** One line per station per quantity per month. The
year is at columns 17–21 and the month at 21–23. The quantity is a
four-character element name at columns 11–15: `TMAX`, `TMIN`, `EVAP` or
`WDMV`. A count of days present is at columns 27–30, and that many
twelve-character groups follow from column 30. Within a group the day of
the month is at offset 0, a sign at offset 4, a five-character value at
offset 5, and a flag at offset 11. A value of `99999` is missing, as is
any reading whose flag is neither `0` nor `1`. Evaporation is hundredths
of an inch; wind is miles per day; temperatures are degrees Fahrenheit.

**The Environment-Canada daily layouts.** One line per station per
quantity per month, at least 233 characters. The year is at columns 7–11
and the month at 11–13. The element code at columns 13–16 is 1 for
maximum temperature, 2 for minimum, and 151 for evaporation. Thirty-one
seven-character groups follow from column 16, one per day of the month
whether or not the month has that many: a sign at offset 0, a
five-character value at offset 1, and a condition code at offset 6. A
value of `99999` or of five blanks is missing. Temperatures are tenths of
a degree Celsius; evaporation is tenths of a millimetre.

> **CORRESPONDENCE:** the predecessor reads each day's condition code and
> discards it, so an estimated or accumulated reading is used as though it
> were measured. This engine reads these layouts the same way. The codes
> distinguish estimates from measurements rather than marking absence, the
> archive documents no code as meaning "do not use", and refusing them
> would drop readings the predecessor keeps and the record intends.
>
> *Source: `climate.c:parseDLY0204FileLine`, which fills `code` and never
> reads it, against `setTD3200FileValues`, which tests its flag.*

**The GHCN-Daily exports.** The first line is a header naming its columns.
Each quantity's data is read from the column at which its name begins in
that header, and the date from the column at which `DATE` begins, as
`YYYYMMDD`. Wind is `WDMV` (daily movement) if the header names it and
`AWND` (average speed) otherwise. A value of 9999 or more in magnitude,
in either direction, is missing.

This is the fixed-column form. The delimited exports the same service
publishes are a different format that this layout's column arithmetic
cannot read, and a file recognised as GHCN-Daily whose fields do not sit
at their header's columns is refused rather than read at the wrong
offsets.

**Declared units.** A file declaration may carry a units word, `C10`, `C`
or `F`, defaulting to `F` for a model in US units and `C` for one in SI.
It governs the GHCN-Daily exports alone, where it selects the unit family
for all three of temperature, evaporation and wind together: `C10` reads
tenths of a degree Celsius, tenths of a millimetre, and either kilometres
per day or tenths of a metre per second; `C` reads degrees Celsius,
millimetres, and kilometres per day or metres per second; `F` reads
degrees Fahrenheit, inches, and miles per day or miles per hour. TD-3200
and the Canadian layouts carry their own units, stated above, and a units
word declared beside one of them is reported as having no effect rather
than silently ignored.

> **DEVIATION from SWMM:** a climate file that is *recognised* but whose
> values do not sit where its layout puts them yields no readings at all,
> and the predecessor reports nothing. Every day is missing, so every day
> holds what the run began with: a flat 70 °F, no evaporation and no wind,
> for the whole simulation. A misaligned file is therefore indistinguishable
> from a working one by looking at the results, which is the same class of
> defect as a rain file read as dry. This engine refuses a climate file
> that is recognised as a layout and yields no readings at all, naming the
> layout it was read as.
>
> *Source: `climate.c:climate_openFile` seeding `FileValue[TMIN]` and
> `[TMAX]` from `Temp.ta`, `project.c:915` setting that to 70.0, and
> `updateFileValues`, `if ( FileData[i][FileDay] == MISSING ) continue;`.*

### 14.15 Two-Dimensional Sections

The overland-flow input vocabulary (§15) is the successor format's — the
community continuation whose 6.x line grows two-dimensional simulation on
this same file format — adopted section for section. A mesh activates §15;
`IGNORE_2D YES` in `[OPTIONS]` keeps the sections parsed and preserved but
runs the model one-dimensional, with notice. Until §15 is served (§1.8),
every section below receives §14.2's unrecognised-section treatment.

**Sections.** Whitespace-tokenised per §14.2. Vertices and cells are
implicitly indexed from zero in file order.

- `[2D_VERTICES]` — `X Y Z [TAG]`: position and ground elevation in the
  model's length units, optional tag.
- `[2D_TRIANGLES]` — `V1 V2 V3 MANNINGS_N [INIT_DEPTH] [TAG]`: three
  vertex indices, Manning roughness (> 0), optional initial depth
  (default 0). The fifth column is initial depth when numeric and a tag
  otherwise (the historical four-column-plus-tag form); a written file
  always carries the depth when a tag is present, so round-trips are
  unambiguous. Winding order is free.
- `[2D_INITIAL_VELOCITY]` — `TRI U V`: an initial velocity (m/s) for a
  cell, seeding face discharges by projection. Follows `[2D_TRIANGLES]`.
- `[2D_VERTEX_NODE_MAP]` / `[2D_TRIANGLE_NODE_MAP]` — `INDEX_OR_TAG NODE
  [CD] [AREA]`: a coupling point (§15.6) joining a mesh vertex or cell to
  a node; discharge coefficient default 0.65, exchange area default
  1.0 m² in the model's units (an unauthored area is eligible for
  `COUPLING_AREA AUTO`). The first token is an index where numeric and in
  range, else a tag. One coupling per vertex (a later row replaces);
  repeated triangle rows accumulate, several nodes to one cell.
- `[2D_INLETS]` — `VERTEX|TRIANGLE INDEX_OR_TAG DESIGN [COUNT]
  [%CLOGGED] [QMAX] [ALOCAL] [WLOCAL]`: an inlet at a coupling point
  (§15.6). This section is this engine's own: the successor format has
  no two-dimensional inlet, and a separate section leaves the map rows
  as it spells them, so a file carrying one still opens there under
  §14.2's unrecognised-section treatment, minus the inlet. The first
  two tokens name a map row **as that row wrote them** — the same
  section and the same first token, index or tag — and the inlet
  attaches to the last such row; a row naming no map row is an
  unresolved reference. `DESIGN` is an `[INLETS]` design, resolved when
  the model opens; the modifiers are `[INLET_USAGE]`'s, with its
  defaults (one replicate, nothing clogged, no cap, no local
  depression). `QMAX` is in the model's flow units; `ALOCAL` and
  `WLOCAL` are lengths in the model's length units, metres under the
  SI header like every length here.
- `[2D_RUNOFF_MAP]` — `SUBCATCH VERTEX|TRIANGLE INDEX_OR_TAG`: where a
  surface-outlet subcatchment's runoff lands (§15.7). This section is
  this engine's own, like `[2D_INLETS]`. The subcatchment **names
  itself** as its outlet in `[SUBCATCHMENTS]`: that is the predecessor's
  own spelling for runoff that leaves the subcatchment system and
  reaches no node, so the same file opens there and runs with that
  runoff dropped rather than sent somewhere else. A row for a
  subcatchment whose outlet names a node or another subcatchment is
  refused: the file would route the runoff two ways. A row naming no
  subcatchment is an unresolved reference; a later row for the same
  subcatchment replaces the earlier; the address resolves as coupling
  rows do, at build.

> **CORRESPONDENCE:** the predecessor's source resolves a
> subcatchment's outlet as a node first and a subcatchment second, so a
> self-name resolves; its run-on step skips the case where the outlet
> subcatchment is the subcatchment itself, and its node inflow reads
> only node outlets — the runoff is counted in the runoff continuity and
> enters nothing. That is exactly this engine's §3 self-outlet rule. The
> successor's run-on step has **no** such guard: a self-outlet there
> feeds its own run-on, the geometric loop §3 describes. A file written
> here is therefore faithful in the predecessor and undefined in the
> successor, which is the successor's defect to fix.
- `[2D_BOUNDARY_CONDITIONS]` — `TRI EDGE TYPE [PARAM_1 [PARAM_2
  [GROUP]]]`: attaches a §15.5 condition to a boundary edge; local edge
  `e` is the edge opposite vertex `e`. Types `WALL`, `NORMAL_FLOW`
  (parameter: slope), `SPECIFIED_STAGE` (stage) and `TS_STAGE` (series
  name), `SPECIFIED_FLOW` (per-metre discharge in the model's flow units
  per metre) and `TS_FLOW` (series name), `RATING_CURVE` (curve of stage
  above the edge bed against per-metre discharge). `PARAM_2` is reserved
  and written `*`. Unaddressed boundary edges are walls.
- `[2D_INFILTRATION]` — `INDEX_OR_TAG IL CL`: the §15.7 losses for a
  cell — initial loss as a depth, continuing loss as a rate, both
  non-negative, in the model's rain conventions (millimetres and
  millimetres per hour under SI units, inches and inches per hour under
  US) — and always millimetres under the `;; UNITS: SI (m)` header,
  which governs this section as it governs the geometry, so an SI
  export re-imports into a US model unchanged. The first token is a
  cell index where numeric and in range, else a tag; a later row for
  the same cell replaces the earlier. Unlisted cells lose nothing.
- `[2D_EDGE_CONVEYANCE]` — `FROM_VERTEX TO_VERTEX FACTOR`: the §15.2
  conveyance ψ ∈ [0, 1] of the undirected interior edge between two
  vertices.
- `[2D_MESH_FILE]` — `FILE <path>`: an external file, resolved against
  the model's location and supplied in memory by the caller like every
  §14.8 auxiliary, carrying the same sections (nested mesh files
  excluded). Where the mesh is written changes nothing else about the
  load: the climate records, rain records, and rainfall interface file
  the model declares are supplied alongside the external mesh and are
  honoured as they are for the same model with its mesh inline. Only the
  first `FILE` line is honoured. The `.2dm`
  extension is conventional; the content is this grammar, not the SMS
  format of that name.

**Provisional vocabulary.** Two sections above are this engine's own:
`[2D_INLETS]` and `[2D_RUNOFF_MAP]`, for capabilities the successor does
not have at all. They are **provisional**, and this is the undertaking
that goes with inventing them. The successor is pre-release; if its 6.x
line later grows a two-dimensional inlet, or runoff routed onto the
mesh, and spells either concept differently, this specification adopts
the successor's spelling and demotes ours to a retired alias — read for
the files already written in it, warned as non-canonical, and no longer
written on export. That is the treatment retired keys already receive
below, applied to a section rather than a key, and it is why the two
were given sections of their own rather than columns on the node maps:
a section can be retired whole, where a column cannot.

Nothing else in this specification is invented. Every other 2D section
is the successor's, adopted as it spells it, and a Hydra file carrying
neither of these two is an ordinary file of that format.

**Units.** Mesh coordinates, elevations, depths and areas are authored in
the model's display units and convert at import — infiltration losses in
the rain conventions above, as every rate in the host format is — unless the mesh carries
the header comment `;; UNITS: SI (m)` (either in the model or the
external file), which declares it SI already. The header can only assert
SI: a US declaration is ignored, as the predecessor's is. Boundary stages
convert as elevations; boundary flows convert per the model's flow unit.

**`[2D_OPTIONS]`.** `PARAMETER VALUE` per line, case-insensitive:

| Key | Default | §15 meaning |
|---|---|---|
| `INTEGRATOR` | `EXPLICIT` | the only value; others are retired |
| `CFL_NUMBER` | 0.7 | §15.4.4 α |
| `MAX_TIMESTEP` | 10 s | §15.4.4 cap |
| `THETA` | 0.8 | §15.4.2 θ |
| `FROUDE_MAX` | 1.5 | §15.4.2 cap |
| `LTS_TIERS` | 4 | §15.4.4 tiers (1–8) |
| `H_MOVE` | 0.003 m | §15.4.4 activation threshold |
| `DRY_DEPTH` | 0.001 m | §15.4.2 dry gate |
| `CELL_CLOSURE` | `FLAT` | or `VFR` (§15.3) |
| `FACE_RECONSTRUCTION` | `MEAN` | or `VFR_FACE` (§15.3) |
| `VFR_MIN_WET_FRAC` | 0.01 | §15.3 ε, (0, 0.5] |
| `ADVECTION` | `NO` | §15.4.6 convective term |
| `RAINFALL_MODE` | `NATURAL_NEIGHBOUR` | or `SYSTEM`, `NONE` (§15.7) |
| `COUPLING_AREA` | `DEFAULT` | or `AUTO` (§15.6) |
| `COUPLING_CD` | 0.65 | default discharge coefficient for coupling rows without their own |
| `COUPLING_SYNC` | 0 s | §15.6 batching; 0 couples per routing step |
| `REPORT_2D` | `YES` | §15.10 results gap governs what this yields |
| `OUTPUT_FILE` | none | §15.10 results gap |

> **CORRESPONDENCE:** the predecessor parses `COUPLING_CD` and writes it
> back, but its solve path never reads it — per-point coefficients come
> only from the map rows or the hard-coded default. This engine honours
> the option as its name says. `LIMITER_EPSILON` and `FLUX_DH_EPS` are
> likewise accepted and inert here: both belong to the predecessor's
> retired flux machinery, and files that carry them mean nothing by them.

**Retired keys** — the predecessor's implicit-integrator vocabulary
(`MIN_TIMESTEP`, `REL_TOLERANCE`, `ABS_TOLERANCE`, `MAX_CVODE_STEPS`,
`MAX_KRYLOV_DIM`, `LINEAR_SOLVER`, `PRECONDITIONER`, `JACOBIAN`,
`ATOL_AREA_REF`, `COUPLING_INTERVAL`, `COUPLING_WINDOW`, `ACTIVE_SET`,
`ACTIVE_SET_HALO`, `MOMENTUM`, and non-`EXPLICIT` integrators) — warn
and are ignored, so files from any predecessor vintage open. The same
treatment absorbs keys this table does not carry: the predecessor is
pre-release and its option vocabulary churns; an unknown 2D option warns
and is ignored rather than refusing the file, and adopting a new key is
an amendment to this table.

**Import warnings.** A model with both parcels and mesh rainfall warns of
the §15.7 double count. A coupling area more than ten times the node's
largest connected conduit warns. A node whose rim sits outside the mesh's
elevation envelope by more than a sanity margin warns of a datum mismatch.

**Export.** A model carrying a mesh writes every 2D section it holds,
always in SI under a `;; UNITS: SI (m)` header — the one representation
that round-trips losslessly whatever units the model was authored in,
and one the predecessor reads. The header governs lengths, areas and
depths only: a flow (a specified boundary discharge, an inlet's cap)
is written in the model's flow units, the unit import reads it in, so
it re-imports unchanged too. Cells always write their initial depth
when they carry a tag, so the fifth column stays unambiguous
(§14.13's columns rule). An external mesh file is not re-created:
export inlines the mesh it holds, and the `[2D_MESH_FILE]` declaration
is not written.

### 14.16 The Overland Results Stream

The §14.9 binary results file is the predecessor's format, and the
predecessor's format has no vocabulary for a mesh: its object classes
are fixed, its readers are third parties, and nothing may be appended
to it. Overland results therefore stream to a **sidecar file** in this
engine's own format, written alongside the §14.9 file at the same
reporting instants. The predecessor writes CF/UGRID HDF5 instead; that
choice needs a native library this engine's browser constraint (§1.4)
refuses, and a reader for it is a foreign dependency either way, so
the sidecar is this engine's own framed layout, fully specified here.
One engine writes it and the same engine reads it back; nothing about
it is a compatibility surface with the predecessor.

Everything is little-endian. The clock, the geometry and the ledger
are eight-byte floats; per-cell record values are four-byte floats,
the resolution every reported result in §14.9 already has. All values
are SI (§14.15): metres, seconds, cubic metres per second. The file
has three parts:

**Header.** Leading magic `1214727218`, format version `3`, then the
counts — vertices, cells, coupling points, constituents — as four-byte
unsigned integers (versions 1 and 2 carried the first three, and a
reader of them takes no constituents); the reporting clock (start epoch seconds, report step
seconds, first instant's run time seconds) as floats; then the mesh
geometry a viewer renders without the model: each vertex's $x, y, z$,
then each cell's three vertex indices, then each coupling point's
cell index. The first instant is that of the first record in this file,
which on a resumed run is later than the §14.9 file's (§12.3); record $i$
holds the instant $i$ report steps after it.

**Records**, one per reporting instant, fixed size:

- the instant's run time (s, eight-byte float);
- per cell, in index order: depth (m), surface elevation (m), and the
  velocity components $u, v$ (m/s) from the §15.4.3 reconstruction,
  zero where the cell holds less than the drying depth;
- per coupling point, in point order: the exchange rate over the
  reporting period (m³/s, positive draining into the network);
- the §15.8 ledger, cumulative since the start of the run, as twelve
  eight-byte floats: surface storage now, rainfall in, evaporation
  out, infiltration out, junction drainage out, junction spill in,
  outfall injection in, outfall withdrawal out, boundary in, boundary
  out, the continuity error as a signed volume, and parcel runoff in
  (§15.7). Version `1` carried the first eleven; a reader serves a
  version-1 file with the twelfth read as zero, which is what every
  such run had, so results already on disk stay readable;
- per constituent, in the model's constituent order: per cell, the
  concentration (four-byte float, in the constituent's unit, zero below
  the drying depth), then that constituent's §15.11 mesh ledger as
  eleven eight-byte floats — initial mass, runoff in, junction spill
  in, outfall injection in, junction drainage out, outfall withdrawal
  out, boundary out, infiltration out, reacted, final mass, error.
  Versions 1 and 2 carry none of this, and read as a run with no
  constituents on the mesh.

**Epilog.** The record count as a four-byte signed integer, then the
closing magic. A file without its epilog is a run that did not finish,
and a reader says so rather than serving the torso as complete.

**Reading** follows §14.9's carve-out for the same reason: a mesh
run's results dwarf everything else the run owns, so the reader
operates on an explicitly supplied path and seeks — the header, one
record, one cell's series across all records, or a sequential scan —
rather than requiring the whole file in memory. Opening validates the
leading and closing magic, the version, and that header, fixed-size
records and epilog tile the file exactly, at the ledger width the
version declares.

