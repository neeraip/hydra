# Water Distribution — Model Specification

This document is the sub-specification for the WD network data model, unit system, and model file formats.

> **Note**: References to solver subsystems in this document cite sub-specifications: hydraulics in [hydraulics spec](../hydraulics/spec.md), quality in [quality spec](../quality/spec.md), and controls/time-step/accounting/session API in [simulation spec](../simulation/spec.md).

---

## 2. Data Model

The data model is the single shared representation of the network. It is populated by the input layer, read by all solver subsystems, and mutated only through well-defined state-update operations during simulation. All properties below are expressed in the **internal unit system** (§3): SI base units. Unit annotations in property tables indicate the physical dimension of each stored value (e.g., "m" for metres, "m³/s" for volumetric flow rate).

A clear mutability contract governs parallelism safety:

- **Static** — set at load time, never written during simulation. Safe to read from any concurrent context.
- **Per-step state** — updated once per hydraulic time step, before any solver work for that step begins. Written sequentially; read freely during the step.
- **Solver working state** — written and read within a single Newton-Raphson iteration. Must not be accessed concurrently unless the accessor owns an exclusive slice.

### 2.1 Scalar Parameters

Global simulation parameters. All are static after loading.

| Parameter | Description | Constraints |
|---|---|---|
| `duration` | Total simulation duration (s). **0 is legal and means a single-period (steady-state) analysis** — it is also EPANET's default when `[TIMES] Duration` is absent | ≥ 0 |
| `hyd_step` | Nominal hydraulic time step (s) | > 0 |
| `qual_step` | Quality time step (s); when 0 or unset, defaults to `hyd_step` / 10, then capped at `hyd_step` | > 0; ≤ `hyd_step` |
| `report_step` | Reporting interval (s). Not bounded by `duration`: a single-period run keeps the default 3600 s while `duration` is 0 | > 0 |
| `report_start` | Time at which reporting begins (s) | ≥ 0 |
| `pattern_step` | Global pattern time step (s) | > 0 |
| `pattern_start` | Clock offset applied to pattern indexing (s) | ≥ 0 |
| `start_clocktime` | Wall-clock time of simulation t=0 (s from midnight) | 0 – 86 400 |
| `head_loss_formula` | Head-loss model: `HAZEN_WILLIAMS`, `DARCY_WEISBACH`, or `CHEZY_MANNING` | — |
| `demand_model` | `DDA` or `PDA` | — |
| `flow_units` | Identifies the user-facing unit system for input and/or output (for I/O conversion only; does not affect internal representation) | — |
| `viscosity` | Kinematic viscosity of water (m²/s) | > 0 |
| `diffusivity` | Molecular diffusivity of quality constituent (m²/s) | > 0 |
| `specific_gravity` | Relative to water at 4 °C | > 0 |
| `demand_multiplier` | Global scale factor applied to all base demands | > 0 |
| `default_pattern` | Pattern ID applied to demand categories with no explicit pattern (nullable; if null, multiplier 1.0 is used) | nullable |
| `pda_min_pressure` | PDA: pressure below which demand = 0 (m) | — |
| `pda_required_pressure` | PDA: pressure at which full demand is delivered (m) | > `pda_min_pressure` |
| `pda_pressure_exponent` | PDA: pressure exponent $n_P$ | > 0 |
| `emitter_backflow` | Whether emitters may admit reverse flow | boolean |
| `quality_mode` | `NONE`, `CHEMICAL`, `AGE`, or `TRACE` | — |
| `trace_node` | Node ID for source tracing (when `quality_mode = TRACE`) | valid node ID or null |
| `max_iter` | Maximum Newton-Raphson iterations; default 200 | ≥ 1 |
| `extra_iter` | Extra frozen-status iterations on non-convergence (−1 = halt); default −1 | ≥ −1 |
| `head_tol` | Head tolerance $\varepsilon_H$ used in link status transitions (m); default 1.524×10⁻⁴ (= 0.0005 ft) | > 0 |
| `flow_change_tol` | Absolute flow tolerance $\varepsilon_Q$ used in link status transition tests (m³/s); default 2.832×10⁻⁶ (= 0.0001 ft³/s). **Distinct from `flow_tol`**: `flow_tol` governs solver convergence (relative criterion, [hydraulics spec](../hydraulics/spec.md) §3.8); `flow_change_tol` appears only in link status transition conditions (hydraulics spec §3.9). | > 0 |
| `flow_tol` | Relative flow accuracy for convergence ($\text{Hacc}$); default 0.001. Bounded differently by surface — see below | [10⁻⁸, 0.1] |
| `head_error_limit` | Optional absolute per-link head balance error limit (m); 0 = disabled; default 0 | ≥ 0 |
| `flow_change_limit` | Optional absolute maximum flow change per iteration (m³/s); 0 = disabled; default 0 | ≥ 0 |
| `damp_limit` | Relative flow accuracy threshold below which damping + valve checks activate; default 0 (disabled) | ≥ 0 |
| `rq_tol` | Minimum gradient clamp for emitter/pump coefficient linearisation; default $10^{-7}$ | > 0 |
| `level_err_tol` | Maximum permitted local error in any tank level per hydraulic step (m), governing the tank predictor–corrector and its step rejection ([simulation spec](../simulation/spec.md) §5.3); 0 = disable correction and error control (predecessor first-order behaviour); default 10⁻³ | ≥ 0 |
| `check_freq` | Status check interval (iterations); default 2 | ≥ 1 |
| `max_check` | Iteration count after which status checks stop; default 10. Independent of `check_freq` — EPANET imposes no relation between them, and `check_freq > max_check` is legal (it disables periodic status checks entirely) | ≥ 1 |
| `bulk_order` | Global bulk reaction order for pipe segments; default 1.0 | any real |
| `tank_order` | Tank bulk reaction order; default 1.0. Independent of `bulk_order` — allows different reaction kinetics in tanks vs pipes | any real |
| `wall_order` | Global wall reaction order (0 or 1) | 0 or 1 |
| `bulk_coeff` | Global bulk reaction rate coefficient | any real |
| `wall_coeff` | Global wall reaction rate coefficient | any real |
| `conc_limit` | Limiting concentration for bulk reactions | ≥ 0 |
| `energy_price` | Global unit energy cost ($/kWh); used when a pump has no per-pump price | ≥ 0 |
| `energy_price_pattern` | Optional pattern ID modulating the global energy price over time | nullable |
| `energy_efficiency` | Global default pump efficiency fraction; used when a pump has no efficiency curve and no per-pump `default_efficiency` | (0, 1] |
| `peak_demand_charge` | Global demand charge (cost per peak kW); 0 = disabled; default 0 | ≥ 0 |
| `roughness_reaction_factor` | Global roughness–reaction correlation factor $R_f$ for deriving wall coefficients from pipe roughness ([quality spec](../quality/spec.md) §6.5.4); 0 = disabled; default 0 | any real |
| `rule_timestep` | Rule evaluation sub-step duration (seconds); default = `hydraulic_timestep` / 10, clamped to `hydraulic_timestep` | > 0 |
| `quality_tolerance` | Segment merge tolerance $C_{\text{tol}}$ (same units as quality constituent); default 0.01 | ≥ 0 |

**Two bounds on `flow_tol`, one per surface.** EPANET bounds the convergence accuracy differently depending on how it is supplied, and Hydra mirrors that split rather than reconciling it:

| Surface | Bound | Out-of-range value |
|---|---|---|
| `[OPTIONS] ACCURACY` in an INP file | [10⁻⁵, 0.1] | silently clamped |
| Programmatic (`SimulationOptions`) | [10⁻⁸, 0.1] | caller's responsibility |

The split is deliberate. The file bound is a **compatibility surface**: EPANET has always clamped `ACCURACY` at parse time, so a value below 10⁻⁵ in an INP file has never once taken effect, and any file carrying one was authored against clamped behaviour. Honouring it would hand that model results it has never produced. The looser programmatic bound is EPANET's own figure for what its solver can reach (its API rejects outside [10⁻⁸, 0.1]), and applies to a caller setting the tolerance deliberately in code. Because the file path clamps before validation, a parsed model always satisfies the programmatic bound too.

The 0.1 ceiling is common to both and is not optional: accepting a looser convergence criterion than EPANET would make Hydra strictly less accurate than the predecessor on the same input.

> **DEVIATION from EPANET:** the programmatic path is not enforced. EPANET's API returns error 213 outside [10⁻⁸, 0.1]; Hydra treats `SimulationOptions` as a trusted in-process surface and leaves the bound documented rather than checked. A value below the floor risks the convergence ratio stalling in floating-point noise (the criterion is a relative sum over links in `f64`, which floors around 10⁻¹²) and reporting unbalanced.

**Parse-time substitution of non-positive time parameters.** EPANET does not reject a non-positive time setting; it substitutes a default after parsing, so such a file loads and runs. Hydra matches this at the input boundary, and the `> 0` constraints above are therefore invariants of the *loaded* model rather than restrictions on the file:

| `[TIMES]` setting | Supplied value | Substituted with |
|---|---|---|
| `Pattern Timestep` | ≤ 0 | 3600 s |
| `Hydraulic Timestep` | ≤ 0 | 3600 s |
| `Report Timestep` | 0 | the pattern timestep |
| `Report Start` | > `duration` | 0 — **not** the duration, so a run configured to begin reporting after it ends reports everything |

The hydraulic timestep is then lowered to the pattern timestep and to the report timestep if it exceeds either, and the quality and rule timesteps are lowered to the hydraulic timestep.

> **DEVIATION from EPANET:** EPANET computes the quality time step with integer arithmetic, so for very small hydraulic steps it can truncate to 0. Hydra keeps the quality time step as a real number and, when it is 0 or unset, defaults it to `hyd_step` / 10, so it never becomes zero. An explicitly set sub-second step is used as given (there is no 1-second floor).

### 2.2 Patterns

A pattern is a repeating sequence of dimensionless multipliers.

**Properties**:

| Property | Description | Constraints |
|---|---|---|
| `id` | Unique string identifier | non-empty |
| `factors` | Ordered list of multipliers $[F_0, F_1, \ldots, F_{L-1}]$ | length ≥ 1 |

**Indexing**: at simulation time $t$, the elapsed period count is $p = \lfloor (t + t_{\text{pattern\_start}}) / \Delta t_p \rfloor$. The active multiplier for this pattern is $F[p \bmod L]$.

**Mutability**: static.

### 2.3 Curves

A curve is a piecewise-linear mapping from an $x$-value to a $y$-value.

**Properties**:

| Property | Description | Constraints |
|---|---|---|
| `id` | Unique string identifier | non-empty |
| `kind` | `GENERIC`, `PUMP_HEAD`, `PUMP_EFFICIENCY`, `TANK_VOLUME`, `GPV_HEADLOSS`, `PCV_LOSS_RATIO` | — |
| `points` | Ordered list of $(x_i, y_i)$ pairs | length ≥ 2; $x$ strictly increasing |

A curve's kind is not declared in the model — it is inferred from what
references the curve (a pump's head or efficiency curve, a tank's volume
curve, a GPV's or PCV's setting curve). `GENERIC` is the kind of a curve
nothing references: its purpose is unknown, so the kind-specific
invariants below do not apply to it, and no unit interpretation is
imposed on its $x$ and $y$.

**Additional invariants by kind**:
- `PUMP_HEAD`: $y$ strictly decreasing (head must fall with increasing flow)
- `PUMP_EFFICIENCY`: $y \in (0, 100]$
- `TANK_VOLUME`: $y$ strictly increasing
- `GPV_HEADLOSS`: $y$ non-decreasing (head loss does not decrease with increasing flow)

**Evaluation**: for a query value $x$, find the unique segment $[x_{k-1}, x_k]$ that brackets $x$ (extrapolation linearly from the nearest endpoint segment when $x$ is outside the curve range). Return $y = y_{k-1} + (y_k - y_{k-1}) \cdot (x - x_{k-1}) / (x_k - x_{k-1})$.

> **DEVIATION from EPANET:** EPANET evaluates curves through two distinct paths. Its solver-side **segment evaluation** — used for custom pump head curves and GPV head-loss curves — extrapolates linearly along the end segments beyond the curve's $x$-range, exactly as Hydra does; for those curves Hydra **matches** EPANET. Its **general lookup** — used for tank volume and pump efficiency curves — instead *clamps* to the endpoint $y$-values outside the range. (The PCV loss-ratio curve is a further special case of the lookup path: below range EPANET interpolates between the origin and the first point, and above range between the last point and the literal coordinate pair $(1, 1)$ — on the curve's percent-scaled axes an evident $(100\%, 100\%)$ intent — so the computed ratio *decreases* beyond the last point before clamping.) Hydra deliberately extrapolates along the nearest segment for **all** curves, so it deviates only on the general-lookup path: a clamped tank volume curve would make volume insensitive to level beyond the last point — a physically absurd dead zone that also ill-conditions the level-from-volume inversion — and the cases where extrapolation could misbehave are already bounded downstream (pump efficiency clamped to [1%, 100%], PCV ratio to $[10^{-6}, 1]$). This is an intentional improvement, not an oversight; consumers should expect out-of-range results for tank volume, pump efficiency, and PCV loss-ratio curves to differ from EPANET's.

**Mutability**: static.

### 2.4 Nodes

All nodes share a common identity and base properties. There are three node types.

#### 2.4.1 Common Node Properties

| Property | Description | Constraints |
|---|---|---|
| `id` | Unique string identifier | non-empty |
| `index` | Unique integer index (1-based, assigned at load time) | — |
| `elevation` | Elevation above datum (m) | any real |
| `initial_quality` | Initial constituent concentration or age | ≥ 0 |
| `source` | Optional quality source (see §2.7) | nullable |

#### 2.4.2 Junction

A junction is an ordinary demand node. Its head is an **unknown** solved at every hydraulic step.

| Property | Description | Constraints |
|---|---|---|
| `demands` | List of demand categories (see §2.5) | may be empty |
| `emitter_coeff` | Emitter discharge coefficient $K_e$ (m³/s per m$^{n_e}$) | ≥ 0; 0 = no emitter |
| `emitter_exp` | Emitter pressure exponent $n_e$ | > 0; default 0.5 |

**Per-step state**: `head` (m), `demand_flow` (m³/s), `emitter_flow` (m³/s), `leakage_flow` (m³/s), `actual_quality`.

#### 2.4.3 Reservoir

A reservoir is a fixed-grade node. Its head is **known** at all times and does not appear as an unknown in the linear system.

| Property | Description | Constraints |
|---|---|---|
| `head_pattern` | Optional pattern ID modulating head | nullable |

**Head at time $t$**: if `head_pattern` is set, $H = \text{elevation} \times F_{\text{pattern}}(t)$; otherwise $H = \text{elevation}$.

**Per-step state**: `net_flow` (m³/s, the sum of all connected link flows, for accounting).

#### 2.4.4 Tank

A tank is a storage node whose head evolves over time.

| Property | Description | Constraints |
|---|---|---|
| `min_level` | Minimum water level above bottom (m) | ≥ 0 |
| `max_level` | Maximum water level above bottom (m) | > `min_level` |
| `init_level` | Initial water level above bottom (m) | `min_level` ≤ value ≤ `max_level` |
| `diameter` | Diameter for cylindrical tank (m) | > 0; used only if no `vol_curve` |
| `vol_curve` | Optional curve ID mapping level → volume (m³) | nullable; kind = `TANK_VOLUME` |
| `mix_model` | `CSTR`, `TWO_COMPARTMENT`, `FIFO`, or `LIFO` | — |
| `mix_fraction` | Inlet-zone volume fraction for `TWO_COMPARTMENT` | (0, 1); ignored for other models |
| `bulk_coeff` | Bulk reaction rate coefficient (overrides global) | any real |
| `overflow` | Whether overflow is permitted when full | boolean |

Tanks have **no** head pattern: their head is always derived from the simulated water level (EPANET's `[TANKS]` section has no pattern column). Head patterns exist only on reservoirs (§2.4.3), which are unaffected.

**Derived**: `bottom_elevation` = `elevation` − `min_level`. `Head` = `bottom_elevation` + current level. `Cross-section area` $A$ = $\pi d^2/4$ for cylindrical tanks; for `vol_curve` tanks, $A(h) = dV/dh$ evaluated from the curve.

**Invariant**: $\text{min\_level} \leq \text{init\_level} \leq \text{max\_level}$.

**Per-step state**: `level` (m), `volume` (m³), `head` (m), `net_flow` (m³/s), `quality` (or segment list for FIFO/LIFO).

### 2.5 Demand Categories

Each junction has zero or more demand categories. The total demand at each time step is their sum.

| Property | Description | Constraints |
|---|---|---|
| `base_demand` | Base withdrawal rate (m³/s) | any real (negative = inflow) |
| `pattern` | Pattern ID (nullable; falls back to default pattern, then 1.0) | — |
| `name` | Optional label | — |

**Instantaneous demand** at time $t$: $d_i(t) = \text{base\_demand} \times D_{\text{mult}} \times F_{\text{pattern}}(t)$.

### 2.6 Links

All links share common identity and base properties. There are three link types: pipe, pump, and valve.

#### 2.6.1 Common Link Properties

| Property | Description | Constraints |
|---|---|---|
| `id` | Unique string identifier | non-empty |
| `index` | Unique integer index (1-based) | — |
| `from_node` | Start node index (positive flow direction: from → to) | valid node index |
| `to_node` | End node index | valid node index; ≠ `from_node` |
| `init_status` | Initial status: `OPEN`, `CLOSED`, or `ACTIVE` | see per-type rules |
| `init_setting` | Initial speed (pump) or setting (valve) | see per-type rules |

**Per-step state**: `flow` (m³/s, signed), `status`, `setting`, `quality`.

#### 2.6.2 Pipe

| Property | Description | Constraints |
|---|---|---|
| `length` | Pipe length (m) | > 0 |
| `diameter` | Internal diameter (m) | > 0 |
| `roughness` | Hazen-Williams $C$, Darcy-Weisbach $\varepsilon$ (m), or Manning $n$ | > 0 |
| `minor_loss` | Minor loss coefficient $K_m$ | ≥ 0 |
| `check_valve` | Whether reverse flow is blocked | boolean |
| `bulk_coeff` | Bulk reaction rate coefficient (overrides global; `null` = use global) | nullable |
| `wall_coeff` | Wall reaction rate coefficient (overrides global; `null` = use global) | nullable |
| `leak_coeff_1` | FAVAD full-pipe fixed-area discharge coefficient $K_1$ (m³/s per m$^{0.5}$); split across end nodes at load time (§2.10) | ≥ 0 |
| `leak_coeff_2` | FAVAD full-pipe variable-area discharge coefficient $K_2$ (m³/s per m$^{1.5}$); split across end nodes at load time (§2.10) | ≥ 0 |

**Derived resistance coefficient** $R$: computed from the chosen head-loss formula, `length`, `diameter`, and `roughness`. Recomputed if any of those change.

#### 2.6.3 Pump

| Property | Description | Constraints |
|---|---|---|
| `curve_type` | `POWER_FUNCTION`, `CONST_HP`, or `CUSTOM` | — |
| `head_curve` | Curve ID for head vs. flow (kind = `PUMP_HEAD`) | required unless `CONST_HP` |
| `power` | Rated power (W) | > 0; only for `CONST_HP` |
| `efficiency_curve` | Optional curve ID for efficiency vs. flow | nullable; kind = `PUMP_EFFICIENCY` |
| `default_efficiency` | Fallback efficiency when no curve (fraction) | (0, 1] |
| `speed_pattern` | Optional pattern ID supplying the speed setting each period — its multipliers **are** the speeds and replace `init_setting` ([simulation spec](../simulation/spec.md) §5.4) | nullable |
| `energy_price` | Unit energy price ($/kWh; overrides global) | nullable |
| `price_pattern` | Optional pattern ID modulating energy price | nullable |

**Speed scaling**: all head and flow values scale by the affinity laws — $\Delta H(\omega, Q) = \omega^2 \Delta H_1(Q/\omega)$. `init_setting` is the initial relative speed $\omega$ (1.0 = rated).

**Curve-type classification**: a pump with a head curve is `POWER_FUNCTION` only when the curve has exactly **one** point — expanded at load time to the three points $(0,\; 1.33334\,H_1)$, $(Q_1, H_1)$, $(2 Q_1, 0)$ — or exactly **three** points whose first point is at zero flow. Every other head curve is `CUSTOM` (piece-wise linear segment evaluation). This matches EPANET's classification.

**Pump curve coefficients** ($H_0$, $r$, $N$) for `POWER_FUNCTION` type: derived at load time from the head curve data by the three-point fit of the [hydraulics spec](../hydraulics/spec.md) §3.2.5, which also defines the fit's validity constraints ($H_0 > H_1 > H_2 \geq 0$, $Q_2 > Q_1 > 0$, $0 < N \leq 20$). Stored statically.

#### 2.6.4 Valves

All valves share `diameter` (m) and `minor_loss` ($K_m$, the fully-open minor-loss coefficient). The `init_setting` is the initial setpoint value whose meaning depends on type.

| Type | Setting meaning | Active-state constraint |
|---|---|---|
| `PRV` | Downstream pressure setpoint (m) | Downstream head = elevation + setting |
| `PSV` | Upstream pressure setpoint (m) | Upstream head = elevation + setting |
| `FCV` | Flow setpoint (m³/s) | Flow through valve = setting |
| `TCV` | Loss coefficient $s$ (dimensionless) | N/A — always resistance-type |
| `GPV` | Head-loss curve ID | N/A — always resistance-type |
| `PCV` | Percent-open setting (0–100) | N/A — always resistance-type; loss ratio from `PCV_LOSS_RATIO` curve |
| `PBV` | Fixed head-loss setpoint $h_s$ (m) | N/A — always resistance-type |

PRV, PSV, and FCV have discrete states: `OPEN`, `CLOSED`, `ACTIVE`, `XPRESSURE` (PRV/PSV: the valve cannot deliver its pressure setting — assigned only through the ill-conditioning recovery of the [hydraulics spec](../hydraulics/spec.md) §3.6, when an active valve makes the solution matrix singular; never by a hydraulic status transition), or `XFCV` (FCV: cannot enforce setpoint). TCV, GPV, PCV, and PBV have no discrete states — they always contribute a resistance.

A valve with `init_status = OPEN` or `CLOSED` and `init_setting = MISSING` is **fixed**: its status will not be changed by automatic status logic for the duration of the simulation.

### 2.7 Quality Sources

Each node may have at most one quality source.

| Property | Description | Constraints |
|---|---|---|
| `node` | Node index | valid node index |
| `type` | `CONCENTRATION`, `MASS`, `SETPOINT`, or `FLOWPACED` | — |
| `base_value` | Base injection value | ≥ 0 |
| `pattern` | Optional modulating pattern ID | nullable |

**Effective value at time $t$**: `base_value` × $F_{\text{pattern}}(t)$ (or `base_value` if no pattern).

### 2.8 Controls

#### 2.8.1 Simple Controls

A simple control fires at most once per hydraulic time step evaluation.

| Property | Description |
|---|---|
| `link` | Link index to act on |
| `trigger_type` | `TIMER`, `TIMEOFDAY`, `HILEVEL`, or `LOWLEVEL` |
| `trigger_time` | Absolute simulation time (TIMER) or seconds from midnight (TIMEOFDAY) |
| `trigger_node` | Node index for level triggers |
| `trigger_grade` | Hydraulic grade threshold for level triggers (m) |
| `action_status` | Target status (`OPEN` or `CLOSED`; nullable) |
| `action_setting` | Target setting value (nullable) |
| `enabled` | Whether this control is active | 

#### 2.8.2 Rule-Based Controls

A rule is evaluated at each rule time step (which subdivides the hydraulic step).

| Property | Description |
|---|---|
| `priority` | Numeric priority; higher value wins conflicts |
| `premises` | Ordered list of premise clauses (see below) |
| `then_actions` | Actions to apply when all premises are true |
| `else_actions` | Actions to apply when any premise is false |
| `enabled` | Whether this rule is active. A rule that is not is never evaluated: neither its THEN nor its ELSE actions apply, and it wins no conflict |

**Premise**: a logical predicate of the form: `(object, attribute, operator, value)` where:
- `object` is a node or link (by index) or the simulation clock
- `attribute` is head, pressure, demand, flow, status, setting, power, fill-time, drain-time, or clocktime/time
- `operator` is `=`, `≠`, `<`, `>`, `≤`, `≥`
- `value` is a numeric threshold

**Premise value units**: `TIME` and `CLOCKTIME` thresholds are stored in seconds. `FILLTIME` and `DRAINTIME` thresholds are stored in **hours** — the EPANET convention for these attributes — and are *not* converted at the input boundary; the rule evaluator converts the tank's computed fill/drain time into hours before comparison (see [simulation spec](../simulation/spec.md) §4.2.2). All other premise thresholds are converted to internal SI units at load time (§3).

Consecutive premises are joined by `AND` or `OR`, combined left to right
with a single accumulated boolean and no operator precedence — the
predecessor's evaluation, which is what a rule written for it means (see
[simulation spec](../simulation/spec.md) §4.2.2).

**Action**: `(link_index, attribute, value)` where `attribute` is `STATUS` or `SETTING`. A `STATUS` action may be `OPEN`, `CLOSED` or `ACTIVE`. `ACTIVE` leaves the link as it is, but it still counts as that link's action when conflicts are resolved ([simulation spec](../simulation/spec.md) §4.2.3).

**Continuation lines belong to the clause they continue.** A rule is read
in phases: lines after `IF` are premises, lines after `THEN` are then
actions, lines after `ELSE` are else actions. An `AND` line continues the
current phase — after `THEN` or `ELSE` it is **another action**, never a
premise. An `OR` line is only a premise connective; one appearing after
`THEN` or `ELSE` is a parse error, as it is for EPANET. This is EPANET's
own grammar (`rules.c` tracks the same three states), and the failure
mode of ignoring it is silent and severe: `THEN PUMP A OPEN / AND PUMP B
OPEN` misread as a premise turns the rule into "act on A only if B is
already open" — every multi-action rule then requires its own outcome
before it can fire, and a scheduled pump can deadlock closed for an
entire simulation.

**Conflict resolution**: when two or more of the THEN and ELSE actions due at a rule time step name the same link, the one from the rule with the **numerically higher priority value** wins, whether each assigns a status or a setting. Ties are settled in [simulation spec](../simulation/spec.md) §4.2.3.

### 2.9 Graph Topology Constraints

Validation reports **every** violation found rather than stopping at the first, so a caller can surface all problems at once. All of the following must hold; any violation is fatal and the simulation must not proceed:

1. Every node index referenced by a link exists in the node table.
2. Every curve, pattern, or node ID referenced by any object exists in the corresponding table.
3. No link connects a node to itself.
4. The network contains at least one fixed-grade node (reservoir or tank), and every junction is reachable from at least one fixed-grade node via the link graph.
5. For each tank, `min_level` ≤ `init_level` ≤ `max_level`.
6. Every pump head curve is strictly decreasing in *y*.
7. Every curve has strictly increasing *x*-values.
8. Every pattern has at least one factor.
9. Every rule action referencing a link references a valid link.
10. `wall_order` is 0 or 1; no other value is valid.
11. The §2.9 valve-placement rules: a PRV, PSV, or FCV may not connect to a reservoir or tank, and PRV/PSV/FCV pairs may not share or chain control nodes in the configurations §2.9 forbids (mirroring EPANET's parse-time errors 219 and 220).

**Valve-placement rules.** A PRV, PSV, or FCV replaces ordinary head-loss behaviour with a head- or flow-fixing constraint when it goes active (see [hydraulics spec](../hydraulics/spec.md) §3.5). Certain placements make that constraint structurally unsatisfiable, producing a singular linear system the moment the valve activates. The following placements are therefore **fatal validation errors**, checked in the single post-load validation pass alongside all other constraints (EPANET enforces the identical rules while parsing valve input lines — its errors 219 and 220 — so the accept/reject outcomes are the same):

1. A PRV, PSV, or FCV may not connect to a reservoir or tank at either end. (Interpose a pipe between the valve and the fixed-grade node.)
2. Two PRVs may not share the same downstream node, and may not be connected in series (the downstream node of one being the upstream node of the other, in either order).
3. Two PSVs may not share the same upstream node, and may not be connected in series.
4. A PSV's upstream node may not be a PRV's downstream node (a PSV may not sit immediately downstream of a PRV).
5. A PSV's upstream node may not be an FCV's downstream node (a PSV may not sit immediately downstream of an FCV).
6. A PRV's downstream node may not be an FCV's upstream node (a PRV may not sit immediately upstream of an FCV).

"Upstream" and "downstream" refer to the link's defined from → to orientation, not the signed flow direction at run time. Pairings not listed are legal: two PRVs may share an upstream node, two PSVs a downstream node, a PRV may sit downstream of a PSV, an FCV may sit upstream of a PRV or downstream of a PSV, and FCV pairs are unrestricted among themselves. TCV, GPV, PCV, and PBV are pure resistance elements and are exempt from all of these rules.

---

### 2.10 FAVAD Load-Time Aggregation

The `leak_coeff_1` ($K_1$) and `leak_coeff_2` ($K_2$) fields on each `Pipe` are **per-pipe input values** representing the full-pipe FAVAD discharge coefficients. Before the first hydraulic solve, they must be aggregated into per-junction resistance coefficients $c_{\text{fa},i}$ and $c_{\text{va},i}$ used by the hydraulic engine ([hydraulics spec](../hydraulics/spec.md) §3.3.3).

For each pipe $p$, compute the contribution to each qualifying end node $v$ (where $v$ is a junction, not a reservoir or tank):

$$k_{1,p,v} = \begin{cases} \tfrac{1}{2}\,K_{1,p} & \text{both end nodes of pipe } p \text{ are junctions} \\ K_{1,p} & \text{one end node of pipe } p \text{ is a fixed-grade node (reservoir or tank)} \end{cases}$$

Apply the same rule for $k_{2,p,v}$ using $K_{2,p}$.

For each junction $i$, sum contributions from all incident pipes:

$$K_{\text{fa},i} = \sum_{p \ni i} k_{1,p,i}, \qquad K_{\text{va},i} = \sum_{p \ni i} k_{2,p,i}$$

Derive the per-junction resistance coefficients (inverting $Q = K H^{1/2}$ and $Q = K H^{3/2}$ to the head-as-function-of-flow forms):

$$c_{\text{fa},i} = \begin{cases} 1/K_{\text{fa},i}^{2} & K_{\text{fa},i} > 0 \\ 0 & \text{otherwise} \end{cases} \qquad c_{\text{va},i} = \begin{cases} 1/K_{\text{va},i}^{2/3} & K_{\text{va},i} > 0 \\ 0 & \text{otherwise} \end{cases}$$

These derived values are not stored in the data model proper; they are computed once at load time (before the first solve) and held in a separate pre-computed working structure. They are never recomputed during the simulation unless the network topology or pipe FAVAD coefficients change.

---

## 3. Unit System

Hydra defines two user-facing unit contexts:

| Context | Description |
|---|---|
| **Input** | The unit system in which the network description is expressed. Converted to the implementation's internal representation at the input boundary before any value is stored. |
| **Output** | The unit system in which results are delivered to the caller. Converted from the internal representation at the output boundary. |

These two unit systems are **independent of each other**. An implementation may, for example, accept a network described in US customary units and report results in SI.

**Hydra's internal representation uses SI base units throughout**: metres (m) for lengths, heads, and elevations; cubic metres per second (m³/s) for flows and demands; metres per second (m/s) for velocity; cubic metres (m³) for volume; watts (W) for power. This is not an implementation detail — any layer above the I/O boundary may rely on all model quantities being in SI. The following invariants hold:

1. Every quantity must be converted from the external representation to SI at the input boundary — never inside a solver subsystem.
2. Every quantity must be converted from SI to the external representation at the output boundary — never inside a solver subsystem.
3. No unit conversion occurs inside the hydraulic engine, quality engine, or accounting subsystem. All conversions are performed exclusively at the input and output boundaries.

**Unit-system-dependent formula constants**: some well-known hydraulic formulas (Hazen-Williams, Chezy-Manning, pump energy) embed empirical constants whose numeric value depends on the unit system in which lengths, flows, and heads are expressed. Since Hydra uses SI internally, the correct value for each such constant is the one from the SI column of the tables in §3. §3 expresses each such constant symbolically (e.g., $\alpha_{\text{HW}}$, $k_M$, $k_{\text{unit}}$) and tabulates the concrete values for both SI and US customary systems. The implementation must use the SI column values consistently across all formulas.

**Named flow unit variants**: input formats expose named flow unit options that identify the unit system and scale factor applied at the input boundary. These are not distinct formula systems — they fall into two coherent groups:

| Group | Named variants |
|---|---|
| US customary (ft, ft³/s) | CFS, GPM, MGD, IMGD, AFD |
| SI/metric (m, m³/s) | LPS, LPM, MLD, CMH, CMD, CMS |

Within each group, the named variant affects only the scalar applied at the input boundary. It does not change which formula constants apply.

### 3.1 Flow Unit Conversion Factors

Each named variant defines a scalar $q_{\text{cf}}$ such that $Q_{\text{internal}} = Q_{\text{user}} / q_{\text{cf}}$, where the internal base flow unit is m³/s:

| Variant | Full name | $q_{\text{cf}}$ (user units per m³/s) |
|---|---|---|
| CFS | cubic feet/second | 35.315 |
| GPM | US gallons/minute | 15850.3 |
| MGD | million US gallons/day | 22.824 |
| IMGD | imperial million gallons/day | 19.005 |
| AFD | acre-feet/day | 70.045 |
| LPS | litres/second | 1000.0 |
| LPM | litres/minute | 60000.0 |
| MLD | megalitres/day | 86.400 |
| CMH | cubic metres/hour | 3600.0 |
| CMD | cubic metres/day | 86400.0 |
| CMS | cubic metres/second | 1.0 |

The named variant determines **only** the flow (and demand) conversion factor. All other dimension conversion factors are determined by the **group** (US customary or SI), not by the specific variant within the group.

### 3.2 Dimension Conversion Factors by Group

The internal unit is always SI. The factor converts from the user-facing unit to the internal SI unit: $\text{value}_{\text{internal}} = \text{value}_{\text{user}} / \text{factor}$.

| Dimension | Internal unit | SI (factor) | SI user unit | US customary (factor) | US user unit |
|---|---|---|---|---|---|
| Elevation / Head | m | 1.0 | m | 3.2808 | ft |
| Length | m | 1.0 | m | 3.2808 | ft |
| Diameter | m | 1000 | mm | 39.370 | in |
| Velocity | m/s | 1.0 | m/s | 3.2808 | ft/s |
| Head loss (per unit length) | m/m | 1.0 | m/m | 1.0 | ft/ft |
| Volume | m³ | 1.0 | m³ | 35.315 | ft³ |
| Flow / Demand | m³/s | (per variant) | (per variant) | (per variant) | (per variant) |
| Power | W | 0.001 | kW | 0.001341 | hp |
| Friction factor | — | 1.0 | — | 1.0 | — |
| Quality (concentration) | mg/L | 1.0 | mg/L | 1.0 | mg/L |

**Pressure** is handled separately because its user-facing unit is in principle configurable independently of the flow unit group. The factor converts from user-facing pressure to internal head in metres: $h_{\text{m}} = p_{\text{user}} / \text{factor}$:

| Pressure unit | Factor (user units per m of head) | Notes |
|---|---|---|
| psi | $1.4219 \times S_g$ | Default for US customary; $S_g$ = specific gravity |
| m (metres of head) | 1.0 | Default for SI; also the internal unit (no conversion) |
| kPa | $9.807 \times S_g$ | Optional SI unit (EPANET `PRESSURE kPa` option); not currently selectable in Hydra |
| ft (feet of head) | 3.2808 | Direct length conversion |

The defaults match EPANET: US-customary models report pressure in psi, and SI models report pressure in **metres of head** unless the EPANET `PRESSURE kPa` option is set. Hydra does not currently parse the `PRESSURE` unit option, so pressure is always psi (US group) or metres (SI group).

---

## 4. Model File Formats

A **model file** is a structured document that describes a complete network (topology, physical properties, operational data, and simulation options) as defined in §2. The engine owns all format parsing and output serialisation — callers supply raw bytes and receive a validated `Network`, or supply a completed `Simulation` and receive serialised output bytes.

One format is currently defined. Additional formats may be added in future.

### 4.1 Format Detection

Format is **always detected from file contents**, not from the file extension. Any extension, including no extension, is accepted.

| First non-whitespace character | Detected format |
|---|---|
| `[` (section header) | INP (§4.3) |
| `;` (INP comment line) | INP (§4.3) |
| Anything else | Error: unrecognised format |

Accepting a leading `;` allows INP files that begin with comment lines before their first section header.

**A leading byte-order mark is not content.** Text editors on some platforms open a UTF-8 file with the mark `EF BB BF` (U+FEFF). One such mark at the very start of the file is dropped before anything else is done with the bytes: before this detection, before recognition (§4.1.3), and before parsing. The file means exactly what it means without the mark. The mark is dropped nowhere else, and files this engine writes never carry one.

#### 4.1.1 Dialect Rejection

`.inp` is not one format. EPANET and SWMM both use the extension, both open with a `[` section header, and both name a section `[JUNCTIONS]` — with incompatible column layouts (EPANET: ID, elevation, demand, pattern; SWMM: name, invert elevation, max depth, initial depth, …). Neither the extension nor §4.1's content sniff separates them.

Left unchecked this fails **silently, not loudly**: the forward-compatibility leniency in §4.3 skips every section it does not recognise, so a stormwater model loads as a pressurised network of junctions at plausible-looking elevations, carrying each junction's max depth as its demand, joined by no links at all. That is a wrong answer wearing the costume of a right one — far worse than a rejection.

A parse must therefore fail with an error naming the offending section and identifying the file as a different modelling tool's input when the input declares **any** of these sections, none of which exists in EPANET 2.3:

`[SUBCATCHMENTS]`, `[SUBAREAS]`, `[INFILTRATION]`, `[RAINGAGES]`, `[OUTFALLS]`, `[CONDUITS]`, `[XSECTIONS]`, `[STORAGE]`, `[DIVIDERS]`, `[WEIRS]`, `[ORIFICES]`, `[OUTLETS]`, `[TRANSECTS]`, `[LOSSES]`, `[DWF]`, `[INFLOWS]`, `[HYDROGRAPHS]`, `[AQUIFERS]`, `[SNOWPACKS]`, `[POLLUTANTS]`, `[LANDUSES]`, `[COVERAGES]`, `[LOADINGS]`, `[TREATMENT]`, `[LID_CONTROLS]`, `[LID_USAGE]`, `[GWF]`, `[ADJUSTMENTS]`, `[EVAPORATION]`, `[TEMPERATURE]`, `[POLYGONS]`, `[PROFILES]`.

The check is deliberately **positive** — it fires on the presence of a foreign section, never on the absence of an expected one. An EPANET file is not required to contain any particular section, so an absence test would reject legitimate sparse models.

> This is a bounded exception to the "unknown sections are silently ignored" deviation in §4.3, and does not weaken it. That leniency exists for *unrecognised* sections — metadata a newer tool appended to a file that is still an EPANET model. The sections listed above are not unrecognised: each is positively known to belong to another tool's data model, and their presence is evidence about what the file **is**, not about what a future version might add.

Detecting a foreign dialect is not the same as supporting it. Rejection here says only that this engine cannot read the file; whether another Hydra engine can is the application's business, not this engine's.

### 4.1.2 Strict and Tolerant Parsing

Reading a model file has three outcomes that must not be conflated. They differ in what reading established about the file, and each calls for a different response from the application.

- **Another tool's model** — the file is a coherent model, but not one this engine reads (§4.1.1). This is a statement about which engine the file belongs to, not about whether the model is sound: the same bytes may be a flawless model in the tool that owns them. An application offering several engines can act on this outcome — routing the file to the engine that does read it — and cannot if it arrives indistinguishable from a damaged file.
- **Unreadable** — no well-defined network can be constructed from the bytes: an unrecognised format (§4.1), a malformed data line, a duplicate identifier, an out-of-range option. A duplicated identifier belongs here rather than with the constraint violations below because every reference to it is ambiguous — there is no single network the file could be describing, so there is nothing to hand back and nothing to repair.
- **Readable but not simulable** — a complete network was recovered, and it violates one or more §2.9 constraints: no fixed-grade node, a junction unreachable from a source, an illegal valve placement.

The first two always fail. Only the third is recoverable, and only it describes a network that exists.

The second case is the normal resting state of a network under construction. A model gains its source, its junctions and the pipes joining them in separate steps, and every intermediate state fails validation — a junction exists for some interval before anything connects it. An editor that could not read such a file back could not let one be built, and an editor that wrote one it could not re-read would destroy work.

Parsing therefore offers both:

- **Strict** — the default. Yields a network only when it is simulable; §2.9 violations are a parse failure. Everything that consumes a model in order to *run* it uses this, so an unsimulable network can never reach the solver.
- **Tolerant** — yields the recovered network *together with* its validation errors, and fails only on the first two outcomes above. The caller is responsible for treating the result as unfinished: it must not be simulated, and the errors must be surfaced rather than discarded.

Both modes perform identical work; they differ only in whether §2.9 violations are fatal, with one exception: a `[PUMPS]` line that ends after its two node IDs (§4.3, malformed data lines). Such a line describes a pump whose definition has not been entered yet, which is an unfinished network and so belongs to the third outcome, not the second. The tolerant read recovers the pump and reports its missing head curve through §2.9; the strict read refuses the line. A tolerant parse of a valid model returns no errors and is indistinguishable from a strict one. Because a §2.9 violation is never a reason for a tolerant read to fail, the two modes' failures are not the same set, and reporting must keep them apart.

All three outcomes must remain distinguishable by the caller — not merely described differently in prose, but separable without inspecting human-readable text. An interface that collapses them misreports every case it merges: it tells the user their network is invalid when the file was another tool's, or offers to repair a network that was never constructed.

#### 4.1.3 Recognition

This engine answers the recognition question (foundation contract §2.5) — "are these bytes yours?" — so an application holding a model of unknown provenance can route it without guessing. The verdict is derived from section names alone, requiring no field parsing:

| Condition | Verdict |
|---|---|
| §4.1 detects no INP shape | `no` |
| Any §4.1.1 foreign section is present | `no` |
| At least one **EPANET-exclusive** section is present | `definite` |
| Otherwise (INP-shaped, nothing foreign, nothing exclusive) | `plausible` |

The EPANET-exclusive sections are those §4.3 defines that SWMM's input format does not also define:

`[RESERVOIRS]`, `[TANKS]`, `[PIPES]`, `[VALVES]`, `[EMITTERS]`, `[DEMANDS]`, `[STATUS]`, `[ENERGY]`, `[REACTIONS]`, `[SOURCES]`, `[MIXING]`, `[QUALITY]`, `[LEAKAGE]`, `[TIMES]`, `[ROUGHNESS]`.

The sections **excluded** from that list are excluded because SWMM defines them too, and they therefore carry no evidence either way: `[TITLE]`, `[OPTIONS]`, `[JUNCTIONS]`, `[PUMPS]`, `[CURVES]`, `[PATTERNS]`, `[CONTROLS]`, `[REPORT]`, `[TAGS]`, `[COORDINATES]`, `[VERTICES]`, `[LABELS]`, `[BACKDROP]`. A model built only from these is genuinely indistinguishable from a stormwater model by section vocabulary, and `plausible` is the honest answer.

**Recognition is stricter than parsing, deliberately.** §4.1.1's rejection test forbids an absence test because a sparse EPANET model is still an EPANET model, and that remains true: a `plausible` file is parsed exactly as before when this engine is asked to parse it. Recognition governs only *automatic routing*, where a wrong guess silently produces a confident wrong answer. Naming the engine explicitly supplies the evidence recognition lacked, so an explicit instruction always parses under §4.1.1's leniency and never under this section's stricter bar.

### 4.2 Parse Complexity

The parser must complete in **at most two sequential passes** over the input, with no re-reads.

### 4.3 INP Format — EPANET Compatibility

The INP format is the plain-text network description format used by EPANET. Supporting it allows existing EPANET networks to be run with Hydra without conversion.

**Supported version:** EPANET **2.x**. The format is specified against **EPANET 2.3**, whose complete section and keyword set is supported; 2.3 is the newest dialect understood, not a requirement the input must meet. Everything 2.3 added over earlier releases is optional — the `[LEAKAGE]` section (§2.6.2) and the `DISABLED` suffix on a control line — so an older 2.x file that uses none of them loads unchanged and runs.

An unknown section or an unknown `[OPTIONS]` keyword is **skipped, never rejected** (see the deviation notes at the end of this section), and a legacy section superseded by a later column — `[ROUGHNESS]`, whose values moved into the `[PIPES]` roughness column — is accepted as a no-op. A file is never rejected for being older. It is rejected when it is not an EPANET model at all (§4.1.1), or when a line in a section that is read cannot be understood (malformed data lines, below).

**Supported sections:** all sections defined in the EPANET 2.3 input format — `[TITLE]`, `[JUNCTIONS]`, `[RESERVOIRS]`, `[TANKS]`, `[PIPES]`, `[PUMPS]`, `[VALVES]`, `[TAGS]`, `[DEMANDS]`, `[STATUS]`, `[PATTERNS]`, `[CURVES]`, `[CONTROLS]`, `[RULES]`, `[ENERGY]`, `[EMITTERS]`, `[QUALITY]`, `[REACTIONS]`, `[SOURCES]`, `[LEAKAGE]`, `[MIXING]`, `[OPTIONS]`, `[TIMES]`, `[REPORT]`, `[COORDINATES]`, `[VERTICES]`, `[LABELS]`, `[BACKDROP]`, `[END]`.

**Section-to-core mapping notes:**

- `[TAGS]`, `[COORDINATES]`, `[VERTICES]`: display/annotation data with no effect on simulation results, but **stored on the network model** and re-serialised from the in-memory data on output — matching EPANET, which likewise rewrites these three sections from memory when regenerating an INP file.
- `[LABELS]`, `[BACKDROP]`: display no-ops — parsed leniently, never stored (see the deviation note at the end of this section).
- `[TITLE]`: stored in the data model (`Network.title`) and written to the binary output prolog (§4.4.2). Up to three title lines are preserved.
- `[REPORT]`: controls output filtering and verbosity. These are component-level settings, not simulation parameters.
- `[TIMES] Statistic`: the `STATISTIC` keyword within `[TIMES]` (values: `NONE`, `AVERAGED`, `MINIMUM`, `MAXIMUM`, `RANGE`) controls how per-timestep results are post-processed before output. `NONE` writes every reporting step individually. The other modes aggregate across all reporting periods into a **single** output period — arithmetic mean over the periods (equal to time-weighted for Hydra's uniform report-step spacing), element-wise minimum/maximum, or max−min range — and the mode is recorded in the prolog report-statistic field (§4.4.2). The binary output writer applies this aggregation with a single streaming accumulator pass (no buffering of all periods). It remains a pure output-boundary transform: the core session still delivers every per-step result regardless of this setting.

**INP serialisation:** the writer re-serialises a `Network` to INP text, converting every stored SI value back to the user unit system declared by `flow_units` with the **exact inverse** of the load-time conversion (§3), so that a parse → write → parse cycle reproduces the same internal values and a second write is byte-identical (writer idempotence).

**Numbers.** One rule covers every real number the writer emits. No number is written at a fixed precision: a fixed number of decimals destroys small values outright (a demand of 0.00004 m³/s at four decimals reads back as zero) and moves every converted one.

- A value stored without conversion (pattern multipliers, coordinates, qualities, prices, pump speeds and the like) is written as the shortest decimal that reads back to the same double.
- A converted value $s$ is written as the shortest decimal $t$ for which the load conversion $L$ gives $L(t) = s$. Conversion leaves noise in the last digits, so the value rounded to 12 significant digits is tried first, and is preferred when $L$ takes it to within **4 units in the last place** of $s$: a diameter is written `100`, never `99.99999999999999`.
- Some stored values are the image of no decimal at all, because $L$ skips over them. The nearest value $s' = L(t)$ is then written in place of $s$. The text emitted is in every case the text the writer would emit for the value it reads back as, which is what makes a second write byte-identical. A scaled value therefore moves by at most five units in the last place: one to reach $s'$, and four to its clean spelling.
- Where $L$ depends on another value of the same object, $L$ is evaluated with that value **as it will read back**, not as it is stored. This covers a tank's elevation (which depends on its minimum level), a minor-loss coefficient (diameter), a leakage coefficient (pipe length), and a control's trigger level (its node's elevation and minimum level).
- An option omitted at its default is omitted when either its stored value or the value it would read back as equals the default.

Conventions that are not obvious from the section column layouts:

- Fields are always separated by whitespace. Column widths are for alignment only: an identifier longer than its column pushes the rest of the line along and never joins the next field.
- `[OPTIONS]`: the default pattern (§2.1 `default_pattern`) is written with the EPANET keyword `PATTERN <id>` — the only spelling the parser recognises. `BACKFLOW ALLOWED NO` is written when `emitter_backflow` is false; the default (`YES`) is not written. `EMITTER EXPONENT <e>` is written when the junctions' shared emitter exponent differs from the default 0.5 (the exponent is a single global value in INP, applied to every junction at load time).
- `[VALVES]`: for a `GPV` the Setting column holds the head-loss curve ID (kind = `GPV_HEADLOSS`), not a number. For a `PCV` with a loss-ratio curve (kind = `PCV_LOSS_RATIO`), the curve ID is written as the optional 8th column after MinorLoss.
- `[PUMPS]`: a pump with none of a head curve, a power, a speed other than 1, or a speed pattern is written with `SPEED 1`. The line needs at least one parameter to be read back (see malformed data lines below), and `SPEED 1` states what is already true of the pump.
- `[TANKS]`: when the Overflow column must be written (`overflow = true`) for a tank without a volume curve, the VolCurve column holds the `*` placeholder (accepted by the parser as "no curve") so that whitespace splitting keeps the overflow flag in the 9th field.
- `[JUNCTIONS]` / `[DEMANDS]`: a junction with a single demand category is written in `[JUNCTIONS]` only. A junction with n ≥ 2 categories writes its first category in `[JUNCTIONS]` **and all n categories (including the first) in `[DEMANDS]`** — under the parser's EPANET-compatible semantics the first `[DEMANDS]` line for a junction *replaces* the `[JUNCTIONS]`-derived category and subsequent lines *append*, so exactly the same n categories are reconstructed. A category name (§2.5) is written as the 4th `[DEMANDS]` field, and only when the category also has a pattern (with an empty Pattern column the name would shift into it under whitespace splitting). A lone category of zero demand and no pattern reads back as no category; the two describe the same junction.
- `[REACTIONS]`: coefficients are stored per-second internally and written per-day. Wall coefficients and the roughness–reaction correlation factor additionally carry the wall-order-dependent length-dimension factor documented in the [quality spec](../quality/spec.md) §6.5.2; the writer applies the exact inverse of the load conversion.
- `[REPORT]`: `PAGESIZE`, `STATUS`, `SUMMARY`, `MESSAGES`, `ENERGY`, `NODES`, `LINKS`, `FILE`, and the per-field options (`<FIELD> YES|NO`, `<FIELD> PRECISION n`, `<FIELD> BELOW v`, `<FIELD> ABOVE v`) are all re-serialised; field entries are written in sorted field-name order so output is deterministic.
- `[LEAKAGE]`: the on-disk values are the FAVAD coefficients C₁ (mm² of fixed leak area per **100 feet** of pipe) and C₂ (**mm² of leak-area expansion per metre of pressure head**, per 100 feet of pipe). The per-100-feet basis holds in every unit system — it is defined by EPANET's runtime, whose internal pipe length is always feet — and both coefficients are areas in mm², so both convert by $10^{-6}$. At load they become the per-pipe discharge coefficients $K_1 = C_d\sqrt{2g} \cdot 10^{-6} \cdot C_1 \cdot L/30.48$ and $K_2 = C_d\sqrt{2g} \cdot 10^{-6} \cdot C_2 \cdot L/30.48$ (with $C_d = 0.6$, $L$ in metres, so $L/30.48$ is the pipe's count of 100-foot sections; §2.6.2, §2.10); the writer inverts these formulas. These match EPANET's leakage model $Q = C_d\sqrt{2g}\,(A_0 + m\,H)\sqrt{H}$ exactly, which its own solver enforces at convergence.
- `[TIMES]`: duration values are written as `H:MM` when they fall on a whole minute and as `H:MM:SS` otherwise (the parser accepts both; whole-minute rounding would destroy sub-minute steps such as a 20 s quality timestep, and a bare number would be re-read as decimal **hours**). `Pattern Timestep` is written whenever it differs from the parser's default of 3600 s — comparing against the hydraulic timestep instead would silently drop a non-default pattern step that happens to equal the hydraulic step. `Rule Timestep` is always written, since its parser default is derived from the hydraulic timestep and cannot be reconstructed reliably.
- Clock times (`[TIMES]` `Start Clocktime` and a control's `AT CLOCKTIME`) are written on the 12-hour clock with `AM` or `PM`: as `H` on a whole hour, `H:MM` on a whole minute, and `H:MM:SS` otherwise. EPANET holds a clock time in whole seconds, so a fraction of a second is rounded to the nearest one, and a time that reaches 24 hours wraps to midnight. `Start Clocktime` is omitted when the time it would read back as is midnight, its default.
- `[OPTIONS]` `VISCOSITY` / `DIFFUSIVITY`: written in EPANET's **relative-multiplier** form — the stored SI value divided by the reference constants 1.022×10⁻⁶ m²/s (viscosity) and 1.208×10⁻⁹ m²/s (diffusivity). The parser interprets values above 10⁻³ (viscosity) resp. 10⁻⁴ (diffusivity) as multipliers of these references and smaller values as absolute; the writer emits only the multiplier form, so a value never depends on which side of a threshold it falls. Omitted when equal to the reference default.
- `[OPTIONS]` `HTOL` / `QTOL` / `RQTOL`: written when they differ from the §2.1 defaults (`head_tol` = 1.524×10⁻⁴ m, `flow_change_tol` = 2.832×10⁻⁶ m³/s, `rq_tol` = 10⁻⁷), applying the exact inverse of the load conversion: `HTOL` = `head_tol` × elevation factor, `QTOL` = `flow_change_tol` × flow factor, `RQTOL` unconverted.
- `[RULES]`: a premise on a valve's `SETTING` is converted by the valve's type, exactly as an action's setting is: a pressure for a `PRV`, `PSV` or `PBV`, a flow for an `FCV`, unconverted otherwise. Premise values for `TIME` and `CLOCKTIME` are always written as `H:MM(:SS)` literals. A bare numeric value would be re-parsed as **hours**, multiplying the stored seconds by 3600 on every save/load cycle. `FILLTIME`/`DRAINTIME` premise values are stored in hours (§2.8.2) and written back unchanged.
- `[MIXING]`: only tanks with a **non-default** mixing configuration are written. The default is `MIXED` (CSTR) with `mix_fraction` = 1.0 (the parser's default fraction when the column is absent); a tank is written when its model is not CSTR or its fraction is not 1.0. The Fraction column is written for `2COMP` always, and for any other model whenever the fraction differs from 1.0 (so an explicitly-parsed fraction survives).
- `[LABELS]` and `[BACKDROP]` are display no-ops: parsed leniently, never stored, never written.

> **DEVIATION from EPANET:** when regenerating an INP file, EPANET copies the `[LABELS]` and `[BACKDROP]` sections **verbatim from the original input file** — they are the only two sections it preserves that way (`[COORDINATES]`, `[VERTICES]`, and `[TAGS]` are rewritten from in-memory data, as Hydra also does). Hydra does not retain the original file text, so these two sections are dropped on re-serialisation. This is deliberate round-trip data loss limited to map labels and backdrop metadata; it never affects simulation behaviour.

**Malformed data lines:** a data line in a recognised section that has fewer fields than the section's required columns, or a field that fails numeric conversion or range validation, must produce a parse error identifying the section, the 1-based source line number, and the offending field or value. This applies uniformly to the object-defining sections (`[JUNCTIONS]`, `[RESERVOIRS]`, `[TANKS]`, `[PIPES]`, `[PUMPS]`, `[VALVES]`) and the node/link property sections (`[DEMANDS]`, `[EMITTERS]`, `[QUALITY]`, `[MIXING]`, `[SOURCES]`, `[STATUS]`, `[LEAKAGE]`). It also applies to an `IF NODE … ABOVE` or `IF NODE … BELOW` line in `[CONTROLS]` that stops before its threshold value. Display/annotation sections (`[COORDINATES]`, `[VERTICES]`, `[TAGS]`, `[REPORT]`) remain lenient: under-length lines and unknown IDs there are skipped, matching EPANET.

One shape is excepted, in a tolerant read only (§4.1.2): a `[PUMPS]` line of exactly three fields, naming the pump and its two nodes and no parameters. Earlier writers produced it for a pump whose definition had not been entered, so files holding it exist and must open. It is read as a pump at speed 1 with no curve and no power, which §2.9 then reports as missing its head curve. A strict read still refuses the line, as EPANET does.

**Numbers must be finite.** A field that reads as not-a-number or as an infinity is refused wherever a number is expected, with its section and line. This covers the words (`nan`, `inf`, `infinity`, with or without a sign) and a decimal too large for a double, such as `1e999`. The one exception is the count after `UNBALANCED CONTINUE`, which is read as EPANET reads it: the whole number the field begins with, or 0 when it begins with none. So `10.5` is 10, and `inf` or any other word is 0.

> **DEVIATION from EPANET:** EPANET's number conversion accepts all of these, and also hexadecimal notation. An infinite duration never ends and a not-a-number poisons every result it reaches, so neither describes a model. Hexadecimal is refused as any other non-decimal text is.

**Times.** One reading serves `[TIMES]`, `[CONTROLS]` and `[RULES]`. A time is one value, optionally followed by one word:

| Value | Word | Meaning |
|---|---|---|
| a decimal number | none | hours |
| a decimal number | begins with `SEC`, `MIN`, `HOU` or `DAY` | that unit |
| two or three numbers joined by `:` | none | hours, minutes, seconds |
| either | begins with `AM` or `PM` | clock time: the time must be before 13:00, 12 AM is hour 0 and 12 PM is hour 12 |

Empty parts around a `:` are skipped, so `24:` is 24 hours, and a `:` alone is 0. Anything else is refused, including a fourth part, a unit word after a `:` value and a time too large for a 64-bit count of seconds. A negative time is refused, except that `[TIMES]` takes a plain negative number of hours. `[TIMES]` reads the time from the end of its line: the last field when that is a time by itself, otherwise the last two. Controls and premises read it from the fields after their keyword. A clock time in `[TIMES]` or in a control is reduced modulo one day.

**Fields and quotes.** Fields are separated by white space, and text in double quotes is one field without its quotes. This holds in every section, for IDs, keywords and numbers alike, so a definition and a reference name the same object whether or not either is quoted. An ID that is empty, contains white space or begins with `[` could not be written back without its quotes, so it keeps them as part of the stored ID.

**Keywords of several words.** In `[OPTIONS]`, `[TIMES]` and `[REPORT]` a keyword is matched by how it begins, ignoring case, and the value is taken from where EPANET takes it:

- `[TIMES]`: `DURA`, `HYDR`, `QUAL`, `RULE` and `STAR` are known by their first word alone. `PATT` and `REPO` also need a second word beginning with `TIME` or `STAR`. The value is at the end of the line, so `Hydraulic Time Step 1:00` and `Start Clock Time 6 AM` are read. `STAT` takes its word from the last field.
- `[REPORT]`: `PAGE`, `STATUS`, `SUMM`, `MESS` and `ENER` take their value from the last field, so `Page Size 30` is a page of 30 lines. A word other than `YES`, `NO` (or, for `STATUS`, `FULL`) leaves the setting as it was. `NODES` and `LINKS` are `NONE` or `ALL` when the last field says so, and otherwise list IDs. A field's `YES`, `NO`, `BELOW`, `ABOVE` or `PREC` is the second field and its number the third; a field named alone is reported.
- `[OPTIONS]`: `SPEC`, `EMIT`, `DEMAND`, `MINI`, `REQ` and `PRESSURE` take a number from the third field and do not check the second, except that `DEMAND MODEL` is a choice and `PRESSURE` is an exponent only when the second field begins with `EXP`. `BACK` needs a second word beginning with `ALLOW`. Every other option takes its value from the second field.

**`[STATUS]`, `[CONTROLS]` and `[RULES]` accept what EPANET 2.3 accepts and refuse the rest**, with the line number. An unreadable line is never skipped and never replaced by a default. Keywords are matched as EPANET matches them: case is ignored, and a field matches a keyword when it begins with it (`OPENED` is `OPEN`).

- `[STATUS]`, two fields: a link and a value. The value begins with `OPEN` or `CLOSED`, or is a number of at least 0. An unknown link is refused, and so is a number for a `GPV`. On a pump, `OPEN` also sets the speed to 1 and `CLOSED` to 0; a number is the speed, and closes the pump when it is 0 and opens it otherwise. On any other valve a number is the setting and makes the valve active. On a pipe a number has no effect.
- `[STATUS]`, three or more fields: the first two are the ends of a range of link IDs and the last is the value. When both ends begin with a positive whole number, the range holds every link whose ID begins with a number between them; otherwise it holds every link whose ID lies between them in character order. The ends need not exist. Check valves in the range are left alone, and so is a `GPV` when the value is a number.
- `[CONTROLS]` takes at least 6 fields: `LINK id action AT TIME t`, `LINK id action AT CLOCKTIME t`, or `LINK id action IF NODE id ABOVE|BELOW value`, the last needing 8. A final `DISABLED` is counted among the 6 and then removed; a time control left with no time by that fires at time 0. The action begins with `OPEN` or `CLOSED`, or is a number, which may not be negative for a pump or a pipe. The first and fourth fields and the word before the node ID are not checked, so `PUMP id …` and `VALVE id …` read the same. Fields after a complete control are ignored. An unknown link or node is refused.
- `[RULES]` clause order: `RULE id` (exactly two fields) starts a rule, and nothing may precede the first one. `IF` follows `RULE`; `AND` follows a premise or an action; `OR` follows a premise; `THEN` follows a premise; `ELSE` follows a `THEN` action; `PRIORITY number` follows an action, and without its number is priority 0; `DISABLED` follows an action or a priority and switches the rule off (§2.8.2), and what may come next is the same as without it. The writer puts it last. A disabled rule with neither actions nor a priority is written with `PRIORITY 0` before it. Any other word is refused.
- `[RULES]` premise, 5 or 6 fields with the clause word: `SYSTEM` with `DEMAND`, `TIME` or `CLOCKTIME`; a node (`NODE`, `JUNC`, `RESER`, `TANK`) with `DEMAND`, `HEAD`, `GRADE`, `LEVEL` or `PRESSURE`, and for a tank or reservoir also `FILLTIME` or `DRAINTIME`; or a link (`LINK`, `PIPE`, `PUMP`, `VALVE`) with `FLOW`, `STATUS` or `SETTING`. The operator is `=`, `<>`, `<`, `>`, `<=`, `>=`, `IS`, `NOT`, `BELOW` or `ABOVE`. The value is a time for `TIME` and `CLOCKTIME`. Otherwise it is the last field: a number, or for a link a word beginning with `OPEN`, `CLOSED` or `ACTIVE`, which compares the link's status whatever attribute was named.
- `[RULES]` action, exactly 6 fields with the clause word: `THEN LINK id STATUS = value`. Only the link ID and the value are read. The value begins with `OPEN`, `CLOSED` or `ACTIVE`, or is a number of at least 0. On a pipe, 0 closes and any other number opens. An `ACTIVE` action changes nothing itself but takes the link's one action, so it can hold the link against a lower-priority rule (§2.8.2).

Tolerances kept beyond EPANET: `CLOSE` for `CLOSED`; `!=` and `EQUALS` as operators; `FILL_TIME`, `DRAIN_TIME` and `CLOCK_TIME` as attributes; `POWER` as a link attribute; a number compared with a link's `STATUS` (0 closed, 1 open, 2 active); further `THEN` and `ELSE` lines within a rule, each adding an action, which is how the writer states several actions; and an `ELSE` or a `PRIORITY` directly after a premise, which the writer emits for a rule with no `THEN` action.

> **DEVIATION from EPANET:** a control or rule action that names a check valve, a numeric control or rule action on a `GPV`, and a two-field `[STATUS]` line naming a check valve are readable and are accepted. EPANET refuses them. A model reaches these states through ordinary edits to a pipe or valve, and a saved model must open again.

> **DEVIATION from EPANET:** a status word compared with a node's attribute, such as `TANK T1 LEVEL IS OPEN`, is refused. EPANET opens it and then compares the status of an unrelated link.

In `[REACTIONS]`, a line beginning `BULK`, `WALL` or `TANK` gives a coefficient to named elements: pipes for the first two, tanks for the last. With three fields the second is one ID, and an ID that names no such element is ignored. With four or more, the second and third are the ends of a range of IDs, matched as a `[STATUS]` range is, and the last field is the coefficient. Links other than pipes, and nodes other than tanks, take no coefficient even when their ID is within the range. A line of fewer than three fields is ignored.

In `[PUMPS]`, the fields after the two nodes are read as keyword and value pairs. A keyword begins with `POWER`, `HEAD`, `PATT` or `SPEE`; any other with a value is refused. A final field with no value after it is ignored, as EPANET ignores it. The `EMITTER EXPONENT` option must be a positive number; without a value it is ignored, as EPANET ignores it. In `[REPORT]`, a number given to `PAGESIZE`, `PRECISION`, `ABOVE` or `BELOW` must be readable.

**Duplicate identifiers:** defining two nodes with the same ID (across `[JUNCTIONS]`, `[RESERVOIRS]`, and `[TANKS]`) or two links with the same ID (across `[PIPES]`, `[PUMPS]`, and `[VALVES]`) is a parse error naming the duplicated ID. This matches EPANET, which treats a duplicate ID as a hard error (error 215). A node and a link may share the same ID.

**Option range validation:** `TRIALS`, `CHECKFREQ`, and `MAXCHECK` values below 1 (or non-numeric/NaN) are parse errors naming the option, enforcing the §2.1 constraints `max_iter ≥ 1` and `check_freq ≥ 1` at the input boundary instead of silently truncating to 0.

**Non-supported constructs:** constructs specific to the EPANET 2 Toolkit's binary project format are not supported and must produce a parse error identifying the offending section or keyword.

> **DEVIATION from EPANET:** unknown (undocumented) section names are silently ignored rather than rejected. This is deliberate leniency for forward compatibility — files written by newer tools with extra metadata sections still load.

> **DEVIATION from EPANET:** unknown keywords inside `[OPTIONS]` are silently ignored rather than rejected, for the same forward-compatibility reason. Recognised keywords with invalid values are still parse errors.

The INP parser uses the two-pass strategy described in §4.2.

### 4.4 Binary Results Format (`.out`)

The binary results file persists the full time series of a completed simulation. It is an extension of the EPANET 2.3 binary output format: all integers are 4-byte little-endian (`INT4`), all reals are 4-byte little-endian IEEE 754 (`REAL4`), and string fields are fixed-width, zero-padded byte arrays (IDs: 32 bytes; title lines: 80 bytes; filenames: 260 bytes).

#### 4.4.1 Version History

| Version code | Meaning |
|---|---|
| `20012` | The EPANET 2.3 layout, byte for byte. The only version written or read. |

Writers produce **`20012`** and readers accept only `20012` — the EPANET layout, byte for byte. Any other version code is rejected as unsupported.

Hydra briefly wrote `20013`, which inserted a network digest (§4.4.7) between the warning flag and the closing magic. That put Hydra's own field inside a format EPANET defines, and moved the classic 12-byte tail, so a consumer reading the last twelve bytes took half the digest as its period count — a confident wrong answer rather than a refusal. This file is an **interchange format owned by EPANET**; Hydra's metadata belongs beside the results, not inside them. Readers reject `20013` with a message naming it, since results written by those versions cannot be interpreted without the layout they assumed.

#### 4.4.2 Prolog

| Field | Type / size |
|---|---|
| magic number = 516114521 | INT4 |
| format version (§4.4.1) | INT4 |
| node count $N_n$ (junctions + reservoirs + tanks) | INT4 |
| tank count $N_t$ (reservoirs + tanks) | INT4 |
| link count $N_l$ (pipes + pumps + valves) | INT4 |
| pump count $N_p$ | INT4 |
| valve count | INT4 |
| quality flag (0 = none, 1 = chemical, 2 = age, 3 = trace) | INT4 |
| trace node index (1-based; 0 when not tracing) | INT4 |
| flow-unit code (§3.1 table order: CFS = 0 … CMS = 10) | INT4 |
| pressure-unit code (0 = psi, 1 = kPa, 2 = m) | INT4 |
| report statistic code (0 = series, 1 = average, 2 = minimum, 3 = maximum, 4 = range) | INT4 |
| report start time (s) | INT4 |
| report step (s) | INT4 |
| duration (s) | INT4 |
| 3 title lines | 3 × 80 bytes |
| input filename, report filename | 2 × 260 bytes |
| chemical name, quality units (per-mode contents below) | 2 × 32 bytes |
| node IDs | $N_n$ × 32 bytes |
| link IDs | $N_l$ × 32 bytes |
| link from-node indices (1-based) | $N_l$ × INT4 |
| link to-node indices (1-based) | $N_l$ × INT4 |
| link type codes (0 = CV, 1 = pipe, 2 = pump, 3 = PRV, 4 = PSV, 5 = PBV, 6 = FCV, 7 = TCV, 8 = GPV, 9 = PCV) | $N_l$ × INT4 |
| tank/reservoir node indices (1-based) | $N_t$ × INT4 |
| tank cross-section areas (m², internal units; 0 for reservoirs) | $N_t$ × REAL4 |
| node elevations (output length units) | $N_n$ × REAL4 |
| link lengths (output length units; 0 for pumps/valves) | $N_l$ × REAL4 |
| link diameters (output diameter units; 0 for pumps) | $N_l$ × REAL4 |

Prolog size: $884 + 36 N_n + 52 N_l + 8 N_t$ bytes.

The fifteen INT4 header fields are contiguous from the start of the file, so field $k$ (0-based, in table order) occupies bytes $4k$ to $4k + 3$: the flow-unit code starts at byte 36 and the pressure-unit code at byte 40. The two codes are independent fields. The flow-unit code alone says what units the file's flows and demands are in.

The two 32-byte chemical fields hold quality-mode-dependent strings. Byte-level compatibility follows EPANET's **file-driven** writer — the strings EPANET produces when running an INP model. (EPANET's toolkit API assigns a different name string for a trace analysis, `TRACE`; the file-driven strings are the compatibility target.)

| `quality_mode` | Chemical-name field | Quality-units field |
|---|---|---|
| `NONE` | `Chemical` | empty string |
| `CHEMICAL` | chemical name from the quality option (default `Chemical`) | concentration units from the quality option (default `mg/L`) |
| `AGE` | `AGE` | `hrs` |
| `TRACE` | `% from` | `% from` |

The `TRACE` name string is genuinely `% from`: EPANET's input parser assigns the percent label to the chemical-name slot for trace analyses, and the units slot in the file is populated from the report quality-units field, which is also `% from` for trace. Both 32-byte fields therefore carry the identical `% from` string.

#### 4.4.3 Energy Section

One 28-byte record per pump — INT4 link index (1-based), then six REAL4 values: percent of time online, average efficiency (%), average energy intensity (kWh per flow unit), average kW, peak kW, average cost per day — followed by a single trailing REAL4 demand charge. Size: $28 N_p + 4$ bytes.

#### 4.4.4 Dynamic Results

One block per reporting period, laid out column-major (all values of one variable, then the next):

- node variables ($4 N_n$ REAL4): demand, head, pressure, quality
- link variables ($8 N_l$ REAL4): flow, velocity, unit headloss, quality, status (status code cast to REAL4), setting, reaction rate, friction factor

Block size: $4(4 N_n + 8 N_l)$ bytes per period.

Two link-variable conventions follow EPANET's writer, which defines this format:

- **Pipe setting** is the roughness coefficient. Hazen-Williams $C$ and Manning $n$ are written as stored; Darcy-Weisbach roughness is written in **feet in every unit system** — EPANET emits its internal ft-based value raw, without unit conversion, so a `.out` consumer reads that column as feet regardless of the model's unit system.
- **Friction factor** is derived from the actual head drop, $f = \pi^2 g D^5 \, |\Delta h| / (8 L Q^2)$, for open pipes with $|Q|$ above the reporting cutoff; it is written as **0 for closed pipes**, for links that are not pipes, and below the cutoff. Without the closed-pipe zero, the residual seepage flow a closed pipe carries turns the formula into meaningless multi-million values.

#### 4.4.5 Network Reactions

Four REAL4 values: average bulk, wall, tank, and source reaction rates (mass/hour). Size: 16 bytes.

#### 4.4.6 Epilog

| Field | Type / size | Versions |
|---|---|---|
| number of reporting periods written | INT4 | all |
| warning flag (0 = no warnings) | INT4 | all |
| magic number = 516114521 (integrity check) | INT4 | all |

Epilog size: 12 bytes. The magic number is always the final 4 bytes of the file, which is what a consumer reading the classic tail depends on.

#### 4.4.7 Network Digest

The network digest binds a set of results to the topology of the network that produced it, so a consumer can detect that results are stale after the model has been edited — including edits that leave the file correctly paired with its model, since the danger is an index-addressed read attaching values to elements that have since moved.

It is **not** written into the `.out` (§4.4.1); an application records it alongside the results it describes. The algorithm is specified here because every consumer computing it must agree byte for byte. It is the **FNV-1a 64-bit** hash (offset basis 14695981039346656037, prime 1099511628211) of the following byte stream:

1. For each node, in network order: the node ID's UTF-8 bytes, then one `0x0A` byte.
2. A single `0x00` byte (node/link separator).
3. For each link, in network order: the link ID's UTF-8 bytes, `0x1F`, the from-node ID's UTF-8 bytes, `0x1F`, the to-node ID's UTF-8 bytes, then `0x0A`.

The digest is deterministic and **order-sensitive**: reordering nodes or links, renaming any element, or rewiring a link's endpoints all change the digest. It intentionally covers identity and connectivity only — property edits (demands, diameters, options) do not change it.

#### 4.4.8 Random Access

Every section of the file has a size that depends only on the prolog counts, so any individual value is addressable by computation — no scan is required to reach it. Let

$$B_{\text{pro}} = 884 + 36 N_n + 52 N_l + 8 N_t, \qquad B_{\text{ene}} = 28 N_p + 4, \qquad B_{\text{per}} = 4(4 N_n + 8 N_l)$$

be the prolog, energy, and per-period block sizes in bytes (§4.4.2–§4.4.4). The dynamic section begins at $D = B_{\text{pro}} + B_{\text{ene}}$, and reporting period $p$ (0-based) begins at $D + p \cdot B_{\text{per}}$.

Within a period block the variables are stored column-major (§4.4.4), so the value of node variable $v_n \in \{0,1,2,3\}$ (demand, head, pressure, quality) for the node at 0-based network index $i$ lies at byte offset

$$D + p \cdot B_{\text{per}} + 4 (v_n N_n + i)$$

and the value of link variable $v_l \in \{0,\dots,7\}$ (flow, velocity, unit headloss, quality, status, setting, reaction rate, friction factor) for the link at 0-based network index $j$ lies at

$$D + p \cdot B_{\text{per}} + 4 (4 N_n + v_l N_l + j).$$

Consequently a reader extracting the full time series of a **single** element must read $N_{\text{per}}$ values of 4 bytes each — one strided read per period — and must never read whole period blocks to do so. Reading the entire block per period is $O(N_{\text{per}} (N_n + N_l))$ where $O(N_{\text{per}})$ suffices, and on large networks that difference is four orders of magnitude.

Metadata readers expose the prolog's scalar header fields — including the simulation duration and the flow-unit code, at the fixed offsets given in §4.4.2 — so that consumers never re-derive them by seeking into the header themselves.

#### 4.4.9 Matching Results to a Model

Results carry no fingerprint of the model they came from, but the prolog
names every element, so a reader can say when a file belongs to a different
model. It does when any of these differ between the two:

1. the number of nodes or of links;
2. the identifiers of the nodes or of the links;
3. which nodes are junctions and which are tanks or reservoirs;
4. for a link, whether it is a pipe, a pump or a valve, or the identifier of
   the node at either end.

Everything is matched by identifier, never by position. This engine numbers
links by kind and tanks after reservoirs, while EPANET numbers each in the
order the input file lists them, so a valid EPANET file can hold the same
elements in another order. A difference of order alone is no evidence of a
different model.

Identifiers are compared as the file stores them: the first 31 bytes, up to
the first zero byte, read as text the way a model's own identifiers are. Two
elements whose stored identifiers coincide are compared as a pair.

Files from releases before 2.0.0 store a positional control valve with the
pipe code (1). A link the model has as such a valve therefore matches that
code as well as its own.

Nothing else is evidence. A model edited after its run without adding,
removing, renaming or reconnecting an element (a changed diameter or demand)
cannot be told from the one that was run, and is not refused.

## 5. Runtime Estimation Types

The runtime estimate is a three-valued ordinal — `Low`, `Medium`, `High`. It is
advisory only and deterministic for identical inputs.

One estimator uses this type: the *simulation* estimator ([simulation
spec](../simulation/spec.md) §10), which models solver cost from the duration and
time steps.

