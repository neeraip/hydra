//! Network transport (§8.4) with the §8.1 non-surface mass sources:
//! every channel and storage vertex a completely-mixed reactor updated by
//! the robust mixing form with exact exponential decay, links delivering
//! their previous-step concentration downstream, dry elements flushing to
//! final storage, and evaporation concentrating what remains.

use crate::hydraulics::routing::Router;
use crate::model::{Network, TreatmentKind};
use crate::simulation::expression::Expression;

/// The §8.4 dry-volume threshold (m³): one litre.
const ZERO_VOL: f64 = 1.0e-3;
/// The §8.4 dry-depth threshold (m): one millimetre.
const DRY_DEPTH: f64 = 1.0e-3;

/// Where an admitted constituent load entered the system (§11.2).
///
/// The order is the report's row order and the volumetric ledger's
/// partition, so the mass split and the volume split read as the same
/// question answered about two quantities. It is a named type rather
/// than a bare index because the index would otherwise mean two things
/// at once — which ledger row, and which producer filled the plane —
/// and those agree only until a source is added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MassSource {
    /// Sanitary base flow.
    DryWeather,
    /// Surface runoff and control-measure drains.
    WetWeather,
    /// Aquifer discharge.
    Subsurface,
    /// Rainfall-derived infiltration and inflow.
    Sewer,
    /// Declared inflows and routing-interface inflows.
    External,
    /// §15.11: drainage from a served overland mesh.
    Surface,
}

impl MassSource {
    pub const COUNT: usize = 6;
    /// Position in a per-source array. Fixed, because the report's rows
    /// and the §11.1 partition both depend on the order.
    pub fn index(self) -> usize {
        match self {
            Self::DryWeather => 0,
            Self::WetWeather => 1,
            Self::Subsurface => 2,
            Self::Sewer => 3,
            Self::External => 4,
            Self::Surface => 5,
        }
    }
}

/// The lateral-mass planes assembled from the model's own boundary
/// sections at a period start, in the order that assembly fills them.
pub const BASE_SOURCES: [MassSource; 3] = [
    MassSource::DryWeather,
    MassSource::External,
    MassSource::Surface,
];

/// The planes the hydrology clock fills, in the order it fills them.
pub const HYDRO_SOURCES: [MassSource; 3] = [
    MassSource::WetWeather,
    MassSource::Subsurface,
    MassSource::Sewer,
];

/// Lateral mass rates split by origin: one plane per [`MassSource`],
/// each `[constituent][vertex]`.
///
/// The split is carried rather than derived. Apportioning a single
/// total by the volumetric shares would close the ledger while
/// misattributing it — concentrations differ by source, so a small
/// high-concentration inflow would be booked as though it carried the
/// system average. §1.8's stance on deferred capabilities applies to
/// reported quantities too: a typed split, never an approximated one.
pub struct SourceMass {
    planes: [Vec<Vec<f64>>; MassSource::COUNT],
}

impl SourceMass {
    pub fn new(np: usize, nv: usize) -> SourceMass {
        SourceMass {
            planes: std::array::from_fn(|_| vec![vec![0.0; nv]; np]),
        }
    }

    /// The rate on one plane at one vertex (unit·m³/s).
    pub fn plane(&self, source: usize, p: usize, v: usize) -> f64 {
        self.planes[source][p][v]
    }

    /// The rate summed over every origin — what the physics admits.
    pub fn total(&self, p: usize, v: usize) -> f64 {
        self.planes.iter().map(|plane| plane[p][v]).sum()
    }

    /// Recompose every plane for one routing step (§8.1): the
    /// period-start base planes, in [`BASE_SOURCES`] order, plus the
    /// hydrology planes in [`HYDRO_SOURCES`] order interpolated by `f`
    /// exactly as their flows are.
    pub fn compose(
        &mut self,
        base: &[Vec<Vec<f64>>],
        hydro_prev: &[Vec<Vec<f64>>],
        hydro_now: &[Vec<Vec<f64>>],
        f: f64,
    ) {
        for plane in &mut self.planes {
            for row in plane.iter_mut() {
                row.fill(0.0);
            }
        }
        for (k, source) in BASE_SOURCES.iter().enumerate() {
            let Some(src) = base.get(k) else { continue };
            let dst = &mut self.planes[source.index()];
            for (p, row) in src.iter().enumerate() {
                dst[p].copy_from_slice(row);
            }
        }
        for (k, source) in HYDRO_SOURCES.iter().enumerate() {
            let dst = &mut self.planes[source.index()];
            for (p, row) in dst.iter_mut().enumerate() {
                for (v, cell) in row.iter_mut().enumerate() {
                    let m0 = hydro_prev
                        .get(k)
                        .and_then(|x| x.get(p))
                        .map_or(0.0, |r| r[v]);
                    let m1 = hydro_now
                        .get(k)
                        .and_then(|x| x.get(p))
                        .map_or(0.0, |r| r[v]);
                    *cell = m0 + f * (m1 - m0);
                }
            }
        }
    }

    /// Move `m` of constituent `p` from one vertex to another (§7.8).
    ///
    /// An inlet transfer redistributes load between vertices without
    /// changing where it entered, so the moved mass leaves the origin
    /// planes in the proportions standing at `from` and rejoins them at
    /// `to`. A vertex holding nothing has no proportions to move.
    pub fn transfer(&mut self, p: usize, from: usize, to: usize, m: f64) {
        let total: f64 = self.planes.iter().map(|plane| plane[p][from]).sum();
        if total <= 0.0 {
            return;
        }
        for plane in &mut self.planes {
            let share = m * plane[p][from] / total;
            plane[p][from] -= share;
            plane[p][to] += share;
        }
    }

    /// Add `m` at vertex `at`, composed like the load standing at
    /// vertex `like` (§7.8 backflow).
    ///
    /// Backflow returning from a surcharged sewer is not a new entry
    /// into the system; it carries whatever entered the vertex it
    /// returns from. With nothing standing there to imitate it is
    /// wet-weather load, the only origin a flooded street can have.
    pub fn add_mixed(&mut self, p: usize, at: usize, like: usize, m: f64) {
        let total: f64 = self.planes.iter().map(|plane| plane[p][like]).sum();
        if total <= 0.0 {
            self.planes[MassSource::WetWeather.index()][p][at] += m;
            return;
        }
        for plane in &mut self.planes {
            plane[p][at] += m * plane[p][like] / total;
        }
    }
}

/// Concentration state across the network, per constituent.
pub struct NetworkQuality {
    /// `[constituent][vertex]` concentration, in the declared unit.
    pub c_vertex: Vec<Vec<f64>>,
    /// `[constituent][channel slot]` concentration, slots parallel to
    /// the router's channel order.
    pub c_channel: Vec<Vec<f64>>,
    /// Mass flushed to final storage per constituent (unit·m³).
    pub final_storage: Vec<f64>,
    /// Mass discharged at outfalls and negative inflows (unit·m³).
    pub outfall_mass: Vec<f64>,
    /// Mass lost to first-order reaction (unit·m³).
    pub reacted: Vec<f64>,
    /// Mass carried out through bed seepage (unit·m³), §11.1.
    pub seepage_mass: Vec<f64>,
    /// Mass carried out with flooded volume (unit·m³), §11.1.
    pub flooded_mass: Vec<f64>,
    /// §15.11: mass spilled onto a served mesh — a coupled vertex's
    /// negative lateral, at its concentration (unit·m³).
    pub surface_spill_mass: Vec<f64>,
    /// Mass admitted from §8.1 sources (unit·m³).
    pub inflow_mass: Vec<f64>,
    /// The same mass split by where it entered (§11.2), per constituent
    /// and [`MassSource`] index. Sums to `inflow_mass` by construction:
    /// the admission books the total and its parts in one place.
    pub inflow_by_source: Vec<[f64; MassSource::COUNT]>,
    /// Mass present at the start (unit·m³), §11.1.
    pub initial_mass: Vec<f64>,
    /// §11.2 per-outfall discharged mass `[constituent][vertex]`.
    pub outfall_load: Vec<Vec<f64>>,
    /// §11.2 cumulative transported mass `[constituent][model link]`,
    /// summed over the absolute flow so a link that reverses reports
    /// what passed through it rather than the net.
    pub link_load: Vec<Vec<f64>>,
    /// Vertex volumes at the previous step (m³).
    vol_prev: Vec<f64>,
    /// Channel volumes at the previous step (m³).
    chan_vol_prev: Vec<f64>,
    /// §8.5 treatment: per vertex, the compiled (constituent,
    /// removal-kind, expression) set; empty for untreated vertices.
    treatments: Vec<Vec<(usize, bool, Expression)>>,
    /// §8.5 storage residence time per vertex (s).
    pub hrt: Vec<f64>,
    /// File-unit factors for the §8.5 process variables.
    cv_len: f64,
    cv_flow: f64,
}

/// How a vertex's leaving lateral splits between the §15.11 surface
/// spill and an ordinary external outflow (§10.1), as non-negative
/// rates: `(onto the surface, out of the system)`.
///
/// The split is on the surface's **own share** of the lateral, never
/// on the total's sign. A vertex's lateral is the sum of everything
/// reaching it, so a coupled junction that also receives parcel runoff
/// can read positive while the surface is drawing water off it: the
/// spill happened, the node paid for it through its volume, and the
/// total says nothing about it. Reading the total would leave the
/// spill account empty and the difference standing in the constituent
/// balance as an unexplained error.
pub(crate) fn lateral_outflow_split(lat_flow: f64, surface_lat: f64) -> (f64, f64) {
    let other = lat_flow - surface_lat;
    ((-surface_lat).max(0.0), (-other).max(0.0))
}

impl NetworkQuality {
    /// Seed the state: initial concentrations only on elements wet at
    /// start (§8.4), and compile the §8.5 treatment expressions against
    /// the process-variable and constituent vocabulary.
    pub fn build(router: &Router, net: &Network) -> Result<NetworkQuality, String> {
        let np = net.constituents.len();
        let nv = net.vertices.len();
        let chans = router.channel_transport();
        let vol_prev: Vec<f64> = (0..nv).map(|v| router.vertex_volume_now(v)).collect();
        let chan_vol_prev: Vec<f64> = chans.iter().map(|c| c.4).collect();
        let c_vertex = net
            .constituents
            .iter()
            .map(|c| {
                (0..nv)
                    .map(|v| {
                        if vol_prev[v] > ZERO_VOL {
                            c.c_init
                        } else {
                            0.0
                        }
                    })
                    .collect()
            })
            .collect();
        let c_channel = net
            .constituents
            .iter()
            .map(|c| {
                chan_vol_prev
                    .iter()
                    .map(|&v| if v > ZERO_VOL { c.c_init } else { 0.0 })
                    .collect()
            })
            .collect();
        // §8.5 vocabulary: hrt dt flow depth area, then constituent
        // concentrations, then their removals as `r_<name>`.
        let mut treatments: Vec<Vec<(usize, bool, Expression)>> = vec![Vec::new(); nv];
        for t in &net.treatments {
            let resolve = |name: &str| -> Option<usize> {
                match name {
                    "hrt" => Some(0),
                    "dt" => Some(1),
                    "flow" => Some(2),
                    "depth" => Some(3),
                    "area" => Some(4),
                    _ => {
                        if let Some(r) = name.strip_prefix("r_") {
                            net.constituents
                                .iter()
                                .position(|c| c.id.eq_ignore_ascii_case(r))
                                .map(|ci| 5 + np + ci)
                        } else {
                            net.constituents
                                .iter()
                                .position(|c| c.id.eq_ignore_ascii_case(name))
                                .map(|ci| 5 + ci)
                        }
                    }
                }
            };
            let expr = Expression::compile(&t.expression, resolve).map_err(|e| {
                format!(
                    "{}: treatment of {}: {e}",
                    net.vertices[t.vertex].id, net.constituents[t.constituent].id
                )
            })?;
            treatments[t.vertex].push((t.constituent, t.kind == TreatmentKind::Removal, expr));
        }
        let us = net.options.flow_units.is_us();
        let c_vertex: Vec<Vec<f64>> = c_vertex;
        let c_channel: Vec<Vec<f64>> = c_channel;
        let initial_mass: Vec<f64> = (0..np)
            .map(|p| {
                let cv: &Vec<f64> = &c_vertex[p];
                let cc: &Vec<f64> = &c_channel[p];
                cv.iter().zip(&vol_prev).map(|(c, v)| c * v).sum::<f64>()
                    + cc.iter()
                        .zip(&chan_vol_prev)
                        .map(|(c, v)| c * v)
                        .sum::<f64>()
            })
            .collect();
        Ok(NetworkQuality {
            c_vertex,
            c_channel,
            final_storage: vec![0.0; np],
            outfall_mass: vec![0.0; np],
            reacted: vec![0.0; np],
            seepage_mass: vec![0.0; np],
            flooded_mass: vec![0.0; np],
            surface_spill_mass: vec![0.0; np],
            inflow_mass: vec![0.0; np],
            inflow_by_source: vec![[0.0; MassSource::COUNT]; np],
            initial_mass,
            outfall_load: vec![vec![0.0; nv]; np],
            link_load: vec![vec![0.0; net.links.len()]; np],
            vol_prev,
            chan_vol_prev,
            treatments,
            hrt: vec![0.0; nv],
            cv_len: if us { 0.3048 } else { 1.0 },
            cv_flow: match net.options.flow_units {
                crate::model::options::FlowUnits::Cfs => 0.028_316_846_592,
                crate::model::options::FlowUnits::Gpm => 6.309_019_64e-5,
                crate::model::options::FlowUnits::Mgd => 0.043_812_636_4,
                crate::model::options::FlowUnits::Cms => 1.0,
                crate::model::options::FlowUnits::Lps => 1.0e-3,
                crate::model::options::FlowUnits::Mld => 1.0 / 86.4,
            },
        })
    }

    /// Advance one accepted routing step (§8.4): `lat_flow` the assembled
    /// lateral inflows (m³/s) and `lat_mass[p][v]` the §8.1 lateral mass
    /// rates (unit·m³/s) held for the step.
    /// Re-take the volumes and opening mass from the state now held.
    ///
    /// A restore (§14.8) replaces both the water and the concentrations,
    /// and the mixing form of §8.4 reads the *previous* step's volume to
    /// decide whether a vertex held anything worth mixing with. Left at
    /// the volumes the session was built with — a cold, dry network —
    /// every restored vertex looks empty on the first step and its
    /// concentration is replaced by the inflow mixture, discarding the
    /// state the restore just loaded and creating the mass that fills the
    /// new volume. The opening mass is re-taken for the same reason the
    /// water ledgers are (§11.1): what was restored is what this run
    /// starts with.
    pub fn rebase_to_restored_state(&mut self, router: &Router) {
        let chans = router.channel_transport();
        self.vol_prev = (0..self.c_vertex.first().map_or(0, Vec::len))
            .map(|v| router.vertex_volume_now(v))
            .collect();
        self.chan_vol_prev = chans.iter().map(|c| c.4).collect();
        self.initial_mass = self
            .c_vertex
            .iter()
            .zip(&self.c_channel)
            .map(|(cv, cc)| {
                cv.iter()
                    .zip(&self.vol_prev)
                    .map(|(c, v)| c * v)
                    .sum::<f64>()
                    + cc.iter()
                        .zip(&self.chan_vol_prev)
                        .map(|(c, v)| c * v)
                        .sum::<f64>()
            })
            .collect();
    }

    pub fn update(
        &mut self,
        router: &Router,
        net: &Network,
        lat_flow: &[f64],
        lat_mass: &SourceMass,
        surface_lat: &[f64],
        dt: f64,
    ) {
        let chans = router.channel_transport();
        let structs = router.structure_transport();
        let nv = self.vol_prev.len();
        let vol_new: Vec<f64> = (0..nv).map(|v| router.vertex_volume_now(v)).collect();
        let np = net.constituents.len();
        // Influent concentrations and inflows retained for §8.5.
        let mut cin_all = vec![vec![0.0_f64; nv]; np];
        let mut flow_all = vec![0.0_f64; nv];

        for (p, constituent) in net.constituents.iter().enumerate() {
            let decay = (-constituent.decay * dt).exp();
            let mut mass_in = vec![0.0_f64; nv];
            let mut flow_in = vec![0.0_f64; nv];

            // Inflowing links deliver their previous-step concentration
            // to their downstream vertex (§8.1).
            for (k, &(link, from, to, q, _)) in chans.iter().enumerate() {
                if q > 0.0 {
                    mass_in[to] += q * self.c_channel[p][k] * dt;
                    flow_in[to] += q;
                } else if q < 0.0 {
                    mass_in[from] += -q * self.c_channel[p][k] * dt;
                    flow_in[from] += -q;
                }
                self.link_load[p][link] += q.abs() * self.c_channel[p][k] * dt;
            }
            // Volume-less structures pass their upstream vertex through.
            for &(link, from, to, q) in &structs {
                if q > 0.0 {
                    mass_in[to] += q * self.c_vertex[p][from] * dt;
                    flow_in[to] += q;
                    self.link_load[p][link] += q * self.c_vertex[p][from] * dt;
                } else if q < 0.0 {
                    mass_in[from] += -q * self.c_vertex[p][to] * dt;
                    flow_in[from] += -q;
                    self.link_load[p][link] += -q * self.c_vertex[p][to] * dt;
                }
            }
            // §8.1 lateral sources; negative inflows are outflows and
            // remove mass at the vertex's concentration below. Mass
            // admits independently of flow — a flow-free mass load is
            // legal (§8.1) — clamped non-negative against the §7.8
            // inlet transfers.
            for v in 0..nv {
                if lat_flow[v] > 0.0 {
                    flow_in[v] += lat_flow[v];
                }
                // The total and its origin split are booked together
                // from the same planes, so no rounding or clamp can open
                // a gap between `inflow_mass` and `inflow_by_source`.
                let m = lat_mass.total(p, v) * dt;
                if m > 0.0 {
                    mass_in[v] += m;
                    self.inflow_mass[p] += m;
                    for s in 0..MassSource::COUNT {
                        self.inflow_by_source[p][s] += lat_mass.plane(s, p, v) * dt;
                    }
                }
            }

            // Vertex reactors (§8.4). A treatment expression overrides
            // the constituent's global decay at its vertex (§8.5).
            for v in 0..nv {
                let treated = self.treatments[v].iter().any(|(ci, _, _)| *ci == p);
                let decay = if treated { 1.0 } else { decay };
                if flow_in[v] > 0.0 {
                    cin_all[p][v] = mass_in[v] / (flow_in[v] * dt);
                }
                flow_all[v] = flow_in[v];
                if router.is_outfall(v) {
                    // Discharge leaves the system at the mixture.
                    let c = if flow_in[v] > 0.0 {
                        mass_in[v] / (flow_in[v] * dt)
                    } else {
                        0.0
                    };
                    self.outfall_mass[p] += mass_in[v];
                    self.outfall_load[p][v] += mass_in[v];
                    self.c_vertex[p][v] = c;
                    continue;
                }
                let c_old = self.c_vertex[p][v];
                let v_old = self.vol_prev[v];
                let mut c_new;
                if v_old <= ZERO_VOL {
                    // Negligible stored volume: the flow-weighted mixture.
                    c_new = if flow_in[v] > 0.0 {
                        mass_in[v] / (flow_in[v] * dt)
                    } else {
                        0.0
                    };
                } else {
                    // The robust mixing form with exact decay, clamped at
                    // the larger of the reactor and inflow concentrations.
                    let c_in = if flow_in[v] > 0.0 {
                        mass_in[v] / (flow_in[v] * dt)
                    } else {
                        0.0
                    };
                    self.reacted[p] += c_old * v_old * (1.0 - decay);
                    c_new = (c_old * v_old * decay + mass_in[v]) / (v_old + flow_in[v] * dt);
                    // The clamp bounds the mixture by its ingredients —
                    // but only when there is a flow to define c_in. A
                    // flow-free mass load (§8.1) legitimately raises the
                    // concentration above both, and clamping it against
                    // c_in = 0 would destroy the admitted mass.
                    if flow_in[v] > 0.0 {
                        c_new = c_new.min(c_old.max(c_in));
                    }
                }
                // Flooded volume leaves at the mixture concentration and
                // books to the §11.1 flooding account.
                let flood_vol = router.flood_rate(v) * dt;
                if flood_vol > 0.0 {
                    self.flooded_mass[p] += c_new * flood_vol;
                }
                // §8.4: storage-vertex losses mirror the channel rule —
                // seepage carries its volume's share out at the mixture,
                // evaporation concentrates what remains.
                let seep_vol = router.storage_seep_rates().get(v).copied().unwrap_or(0.0) * dt;
                if seep_vol > 0.0 {
                    self.seepage_mass[p] += c_new * seep_vol.min(v_old.max(0.0));
                }
                let v_evap = router.storage_evap_rates().get(v).copied().unwrap_or(0.0) * dt;
                if v_evap > 0.0 && vol_new[v] > ZERO_VOL {
                    c_new *= 1.0 + v_evap / vol_new[v];
                }
                // Below the dry thresholds with no inflow, remaining mass
                // flushes to final storage (§8.4).
                let depth = router.depth(v);
                if (vol_new[v] <= ZERO_VOL || depth <= DRY_DEPTH) && flow_in[v] <= 0.0 {
                    self.final_storage[p] += c_new * vol_new[v].max(0.0);
                    c_new = 0.0;
                }
                // A negative lateral books an outflow at the vertex's
                // concentration (§10.1), split by where it went: the
                // §15.11 surface spill has its own account, and the
                // rest is an external outflow.
                //
                // The split is on the surface's *own share* of the
                // lateral, never on the total's sign. A coupled
                // junction also receiving parcel runoff can read a
                // positive total while the surface draws water off it,
                // and reading the total would book no spill at all
                // though the node paid for one.
                let (spill, external) =
                    lateral_outflow_split(lat_flow[v], surface_lat.get(v).copied().unwrap_or(0.0));
                self.surface_spill_mass[p] += spill * dt * c_new;
                self.outfall_mass[p] += external * dt * c_new;
                self.c_vertex[p][v] = c_new;
            }
        }

        // §8.5 treatment at each treated vertex, then the channel pass
        // draws the treated concentrations.
        self.apply_treatment(router, net, &cin_all, &flow_all, dt);

        // Channel reactors (§8.4), drawing the just-updated upstream
        // vertex concentration.
        for (p, constituent) in net.constituents.iter().enumerate() {
            let decay = (-constituent.decay * dt).exp();
            for (k, &(li, from, to, q, v_new)) in chans.iter().enumerate() {
                let v_old = self.chan_vol_prev[k];
                let dry_depth = router.link_depth(li).unwrap_or(0.0) <= DRY_DEPTH;
                if v_new <= ZERO_VOL || dry_depth {
                    // Dry channels flush at either threshold (§8.4) —
                    // the *remaining* mass only: the delivery loop already
                    // sent this step's outflow share downstream at the
                    // start-of-step concentration.
                    let remaining = (v_old - q.abs() * dt).max(0.0);
                    self.final_storage[p] += self.c_channel[p][k] * remaining;
                    self.c_channel[p][k] = 0.0;
                    continue;
                }
                let upstream = if q >= 0.0 { from } else { to };
                let c_in = self.c_vertex[p][upstream];
                // Mixing inflow volume-adjusted for the storage change.
                let q_in_vol = q.abs() * dt + (v_new - v_old).max(0.0);
                let c_old = self.c_channel[p][k];
                self.reacted[p] += c_old * v_old * (1.0 - decay);
                let mut c_new = (c_old * v_old * decay + c_in * q_in_vol) / (v_old + q_in_vol);
                c_new = c_new.min(c_old.max(c_in));
                // §8.4: seepage carries its volume's share out at the
                // pre-evaporation concentration (evaporation concentrates
                // what stays; the seeping water left at the mixture), then
                // evaporation concentrates by the full 1 + V_evap/V — the
                // spec formula carries no cap, and capping it discarded
                // mass whenever evaporation exceeded the remaining volume.
                let seep_vol = router.channel_seep_rates().get(k).copied().unwrap_or(0.0) * dt;
                if seep_vol > 0.0 {
                    self.seepage_mass[p] += c_new * seep_vol.min(v_old.max(0.0));
                }
                let evap_rate = router.channel_evap_rates().get(k).copied().unwrap_or(0.0);
                let v_evap = evap_rate * dt;
                if v_evap > 0.0 && v_new > ZERO_VOL {
                    c_new *= 1.0 + v_evap / v_new;
                }
                self.c_channel[p][k] = c_new;
            }
        }

        self.vol_prev = vol_new;
        self.chan_vol_prev = chans.iter().map(|c| c.4).collect();
    }

    /// The §8.5 treatment pass: per treated vertex, evaluate removals —
    /// recursively for cross-references, guarded against cycles — and
    /// revise the vertex concentrations, booking the lost mass as
    /// reacted.
    #[allow(clippy::needless_range_loop)] // parallel per-constituent rows
    fn apply_treatment(
        &mut self,
        router: &Router,
        net: &Network,
        cin: &[Vec<f64>],
        flow_in: &[f64],
        dt: f64,
    ) {
        let np = net.constituents.len();
        for v in 0..self.vol_prev.len() {
            // Residence time advances at storage vertices (§8.5).
            if router.is_storage(v) {
                let vol = self.vol_prev[v];
                self.hrt[v] = if vol < ZERO_VOL {
                    0.0
                } else {
                    (self.hrt[v] + dt) * vol / (vol + flow_in[v] * dt)
                };
            }
            if self.treatments[v].is_empty() {
                continue;
            }
            let q = flow_in[v];
            let v_old = self.vol_prev[v];
            let depth = router.depth(v);
            let area = router.vertex_area_now(v);
            // Removal memo: NaN = not computed, ∞ = in progress.
            let mut removal = vec![f64::NAN; np];
            for p in 0..np {
                let has = self.treatments[v].iter().any(|(ci, _, _)| *ci == p);
                let kind_removal = self.treatments[v]
                    .iter()
                    .find(|(ci, _, _)| *ci == p)
                    .map(|(_, r, _)| *r);
                if !has {
                    removal[p] = 0.0;
                    continue;
                }
                // Removal-form yields zero without inflow (§8.5).
                if kind_removal == Some(true) && q <= 1e-12 {
                    removal[p] = 0.0;
                }
            }
            let vars_base = [
                self.hrt[v] / 3600.0,
                dt,
                q / self.cv_flow,
                depth / self.cv_len,
                area / (self.cv_len * self.cv_len),
            ];
            for p in 0..np {
                self.compute_removal(v, p, &vars_base, cin, &mut removal);
            }
            for p in 0..np {
                let r = removal[p];
                if r <= 0.0 || !r.is_finite() {
                    continue;
                }
                let kind_removal = self.treatments[v]
                    .iter()
                    .find(|(ci, _, _)| *ci == p)
                    .map(|(_, k, _)| *k);
                let c_mix = self.c_vertex[p][v];
                let c_out = match kind_removal {
                    Some(true) => {
                        // Applied to the influent, capped by the mixture.
                        if cin[p][v] == 0.0 {
                            c_mix
                        } else {
                            ((1.0 - r) * cin[p][v]).min(c_mix)
                        }
                    }
                    _ => (1.0 - r) * c_mix,
                };
                // The removed mass is the concentration drop over the
                // step's inflow-augmented pool (§8.5). The influent is
                // already inside `c_mix` — mixing precedes treatment — so
                // an influent term on top would overstate removal by
                // (c_in − c_mix)·Q·dt whenever storage dilutes the inflow.
                let lost = ((c_mix - c_out) * (v_old + q * dt)).max(0.0);
                self.reacted[p] += lost;
                // The vertex pass booked an outfall's discharge at the
                // untreated mixture before this pass ran; the discharge
                // must reflect treatment (§8.5), so move the removed mass
                // from the discharge accounts to the reaction account.
                if router.is_outfall(v) {
                    self.outfall_mass[p] -= lost;
                    self.outfall_load[p][v] -= lost;
                }
                self.c_vertex[p][v] = c_out;
            }
        }
    }

    /// Resolve constituent `p`'s removal at vertex `v`, memoised;
    /// recursion serves `r_<name>` references. A cycle — refused at
    /// validation — reads zero defensively.
    fn compute_removal(
        &self,
        v: usize,
        p: usize,
        vars_base: &[f64; 5],
        cin: &[Vec<f64>],
        removal: &mut [f64],
    ) {
        if !removal[p].is_nan() {
            return;
        }
        let Some((_, is_removal, expr)) = self.treatments[v]
            .iter()
            .find(|(ci, _, _)| *ci == p)
            .map(|(ci, r, e)| (*ci, *r, e.clone()))
        else {
            removal[p] = 0.0;
            return;
        };
        removal[p] = f64::INFINITY; // in progress
        let c0 = self.c_vertex[p][v];
        if c0 == 0.0 {
            removal[p] = 0.0;
            return;
        }
        let np = removal.len();
        let mut var = |i: usize| -> f64 {
            if i < 5 {
                vars_base[i]
            } else if i < 5 + np {
                let ci = i - 5;
                // A referenced constituent reads the combined influent
                // when its own equation here is removal-type or absent,
                // the mixture otherwise (§8.5).
                let ref_removal = self.treatments[v]
                    .iter()
                    .find(|(c, _, _)| *c == ci)
                    .map(|(_, r, _)| *r);
                match ref_removal {
                    Some(false) => self.c_vertex[ci][v],
                    _ => cin[ci][v],
                }
            } else {
                let ci = i - 5 - np;
                if removal[ci].is_infinite() {
                    // Cyclic reference: zero, defensively.
                    return 0.0;
                }
                if removal[ci].is_nan() {
                    self.compute_removal(v, ci, vars_base, cin, removal);
                }
                removal[ci]
            }
        };
        let (r, _) = expr.eval_by(&mut var);
        let r = r.max(0.0);
        removal[p] = if is_removal {
            r.min(1.0)
        } else {
            1.0 - r.min(c0) / c0
        };
    }

    /// Mass currently in the water (unit·m³) for constituent `p` (§11.1).
    pub fn stored_mass(&self, p: usize) -> f64 {
        self.c_vertex[p]
            .iter()
            .zip(&self.vol_prev)
            .map(|(c, v)| c * v)
            .sum::<f64>()
            + self.c_channel[p]
                .iter()
                .zip(&self.chan_vol_prev)
                .map(|(c, v)| c * v)
                .sum::<f64>()
    }

    /// The concentration reported for model link `li`: its channel state,
    /// or a structure's upstream-vertex pass-through.
    pub fn link_concentration(&self, router: &Router, p: usize, li: usize) -> Option<f64> {
        if let Some(k) = router.chan_of(li) {
            return Some(self.c_channel[p][k]);
        }
        router
            .structure_ends(li)
            .map(|(from, to, q)| self.c_vertex[p][if q >= 0.0 { from } else { to }])
    }
}

// ── Checkpointing (§12.3) ────────────────────────────────────────────────────

impl NetworkQuality {
    /// Write the network's constituent state (§12.3).
    pub fn checkpoint_put(&self, w: &mut impl std::io::Write) -> std::io::Result<()> {
        use crate::simulation::checkpoint::{put_f, put_fs, put_rows, put_u};
        let NetworkQuality {
            // Parameters: compiled treatment expressions and unit factors,
            // which the model rebuilds identically.
            treatments: _,
            cv_len: _,
            cv_flow: _,
            // State.
            c_vertex,
            c_channel,
            final_storage,
            outfall_mass,
            reacted,
            seepage_mass,
            flooded_mass,
            surface_spill_mass,
            inflow_mass,
            inflow_by_source,
            initial_mass,
            outfall_load,
            link_load,
            vol_prev,
            chan_vol_prev,
            hrt,
        } = self;
        for rows in [c_vertex, c_channel, outfall_load, link_load] {
            put_rows(w, rows)?;
        }
        for vs in [
            final_storage,
            outfall_mass,
            reacted,
            seepage_mass,
            flooded_mass,
            surface_spill_mass,
            inflow_mass,
            initial_mass,
            vol_prev,
            chan_vol_prev,
            hrt,
        ] {
            put_fs(w, vs)?;
        }
        put_u(w, inflow_by_source.len() as u64)?;
        for row in inflow_by_source {
            for v in row {
                put_f(w, *v)?;
            }
        }
        Ok(())
    }

    /// Read back what `checkpoint_put` wrote.
    pub fn checkpoint_get(
        &mut self,
        r: &mut crate::simulation::checkpoint::Reader<'_>,
    ) -> Result<(), String> {
        self.c_vertex = r.rows()?;
        self.c_channel = r.rows()?;
        self.outfall_load = r.rows()?;
        self.link_load = r.rows()?;
        for slot in [
            &mut self.final_storage,
            &mut self.outfall_mass,
            &mut self.reacted,
            &mut self.seepage_mass,
            &mut self.flooded_mass,
            &mut self.surface_spill_mass,
            &mut self.inflow_mass,
            &mut self.initial_mass,
            &mut self.vol_prev,
            &mut self.chan_vol_prev,
            &mut self.hrt,
        ] {
            *slot = r.fs()?;
        }
        let n = r.u()? as usize;
        if n != self.inflow_by_source.len() {
            return Err(format!(
                "checkpoint holds {n} constituent inflow rows where this model \
                 has {}",
                self.inflow_by_source.len()
            ));
        }
        for row in &mut self.inflow_by_source {
            for v in row.iter_mut() {
                *v = r.f()?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod threshold_tests {
    /// §8.4's dry thresholds: one litre of volume, one millimetre of
    /// depth. They decide whether a vertex takes the flow-weighted
    /// mixture or updates as a reactor. The depth threshold was already
    /// held by a test; the volume one was not, and could be raised to a
    /// cubic metre with the whole suite green.
    #[test]
    fn the_dry_thresholds_are_a_litre_and_a_millimetre() {
        assert_eq!(1.0e-3, super::ZERO_VOL);
        assert_eq!(1.0e-3, super::DRY_DEPTH);
    }
}

#[cfg(test)]
mod lateral_split_tests {
    use super::lateral_outflow_split;

    /// §15.11: the spill is the surface's own share, and the external
    /// outflow is everything else that left. The case that matters is
    /// the third: a coupled junction taking more runoff than the
    /// surface draws off it reads a positive total, and booking from
    /// that sign would record no spill at all.
    #[test]
    fn the_spill_is_the_surfaces_own_share_not_the_totals_sign() {
        // Nothing leaves.
        assert_eq!(lateral_outflow_split(5.0, 0.0), (0.0, 0.0));
        assert_eq!(lateral_outflow_split(5.0, 2.0), (0.0, 0.0));
        // An uncoupled vertex shedding water: all of it is external.
        assert_eq!(lateral_outflow_split(-3.0, 0.0), (0.0, 3.0));
        // The defect this function exists for: the surface draws 4 off
        // a junction taking 10 of runoff. The total is +6.
        assert_eq!(lateral_outflow_split(6.0, -4.0), (4.0, 0.0));
        // And the mirror: a spilling surface at a vertex that is also
        // shedding water elsewhere. Each account takes its own.
        assert_eq!(lateral_outflow_split(-7.0, -4.0), (4.0, 3.0));
        // The surface drains in while something else leaves.
        assert_eq!(lateral_outflow_split(-1.0, 2.0), (0.0, 3.0));
        // Both rates are non-negative whatever the signs, so neither
        // account can be credited backwards.
        for lat in [-9.0, -1.0, 0.0, 1.0, 9.0] {
            for surf in [-9.0, -1.0, 0.0, 1.0, 9.0] {
                let (spill, external) = lateral_outflow_split(lat, surf);
                assert!(spill >= 0.0 && external >= 0.0, "{lat} {surf}");
            }
        }
    }
}

#[cfg(test)]
mod mass_source_tests {
    use super::MassSource;

    /// `COUNT` is the arity of the enum, and the per-source arrays and the
    /// §11.1 partition are sized and ordered by it. Raising it to six
    /// changed nothing, because a spare slot is harmless at runtime; what
    /// must not happen silently is a source added without it, or it
    /// raised without one. The array below is sized by `COUNT` and the
    /// match names every variant, so either mistake is a build error.
    #[test]
    fn count_is_the_number_of_sources_and_index_is_their_order() {
        use MassSource::*;
        let all: [MassSource; MassSource::COUNT] =
            [DryWeather, WetWeather, Subsurface, Sewer, External, Surface];
        for (i, s) in all.iter().enumerate() {
            assert_eq!(i, s.index(), "{s:?} out of order");
            // Exhaustive: a seventh variant fails to compile here.
            match s {
                DryWeather | WetWeather | Subsurface | Sewer | External | Surface => {}
            }
        }
    }
}

#[cfg(test)]
mod link_concentration_tests {
    use super::NetworkQuality;
    use crate::hydraulics::routing::Router;

    /// A link reads its own channel, or the vertex its structure is
    /// drawing from, whichever way the water runs. Channels and structures
    /// alternate here, so a link's number is never its element's number.
    #[test]
    fn a_link_reads_its_own_channel_or_its_structures_upstream_vertex() {
        // O1 stands above J2, so W1 runs backwards; W2 runs forwards.
        let inp = "\
[OPTIONS]
FLOW_UNITS    CMS
ROUTING_STEP  5

[JUNCTIONS]
J1  100  5
J2  100  5

[OUTFALLS]
O1  100  FIXED  102
O2  99   FREE
O3  99   FREE

[ORIFICES]
W1  J2  O1  SIDE  0  0.65  NO

[CONDUITS]
C1  J1  J2  200  0.013  0  0
C2  J2  O3  200  0.013  0  0

[WEIRS]
W2  J1  O2  TRANSVERSE  0.1  1.8  NO

[XSECTIONS]
W1  RECT_CLOSED  0.5  0.5  0  0
C1  RECT_OPEN    2    1    0  0
C2  RECT_OPEN    2    1    0  0
W2  RECT_OPEN    1    1    0  0

[POLLUTANTS]
A  MG/L  0  0  0  0  NO
B  MG/L  0  0  0  0  NO
";
        let (net, _) = crate::dialect::objects::parse_network(inp);
        let mut router = Router::build(&net).expect("router build");
        router.advance(1800.0, &|_, lat: &mut [f64]| {
            lat.fill(0.0);
            lat[0] = 0.5;
        });
        let mut q = NetworkQuality::build(&router, &net).expect("quality build");
        for p in 0..2 {
            for (v, c) in q.c_vertex[p].iter_mut().enumerate() {
                *c = (100 * (p + 1) + v) as f64;
            }
            for (k, c) in q.c_channel[p].iter_mut().enumerate() {
                *c = (1000 * (p + 1) + k) as f64;
            }
        }

        let link = |id: &str| net.links.iter().position(|l| l.id == id).expect("link");
        let flow = |id: &str| router.structure_ends(link(id)).expect("structure").2;
        assert!(flow("W1") < 0.0, "W1 must run backwards: {}", flow("W1"));
        assert!(flow("W2") > 0.0, "W2 must run forwards: {}", flow("W2"));

        let chans = router.channel_transport();
        let structs = router.structure_transport();
        assert_eq!((2, 2), (chans.len(), structs.len()));
        for p in 0..2 {
            for li in 0..net.links.len() {
                // The search the map replaced.
                let searched = chans
                    .iter()
                    .position(|c| c.0 == li)
                    .map(|k| q.c_channel[p][k])
                    .or_else(|| {
                        let s = structs.iter().find(|s| s.0 == li)?;
                        Some(q.c_vertex[p][if s.3 >= 0.0 { s.1 } else { s.2 }])
                    });
                assert!(searched.is_some());
                assert_eq!(searched, q.link_concentration(&router, p, li), "link {li}");
            }
            // J1 feeds W2; O1, vertex 2, feeds W1 backwards.
            let base = 100.0 * (p + 1) as f64;
            assert_eq!(Some(base), q.link_concentration(&router, p, link("W2")));
            assert_eq!(
                Some(base + 2.0),
                q.link_concentration(&router, p, link("W1"))
            );
        }
        assert_eq!(None, q.link_concentration(&router, 0, net.links.len()));
    }
}
