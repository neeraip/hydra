use super::reactions::bulk_rate;
use super::shared::{push_segment_merge, MassBalance, PipeQuality, Segment, TankQuality, C_MAX};
use crate::{Network, NodeState, QualityMode};

/// Advances a single tank's quality state for one sub-step (§6.7).
/// Returns the outflow concentration.
#[allow(clippy::too_many_arguments)]
pub(super) fn update_tank_mix(
    tq_opt: &mut Option<TankQuality>,
    network: &Network,
    tank: &crate::Tank,
    c_in: f64,
    v_in: f64,
    v_out: f64,
    v_net: f64,
    kb: f64,
    order: f64,
    conc_limit: f64,
    dt: f64,
    reactive: bool,
    mb: &mut MassBalance,
    accumulate_rates: bool,
) -> f64 {
    let tq = match tq_opt {
        Some(t) => t,
        None => return 0.0,
    };

    // Maximum stored volume; used to clamp overflow across the mixing models.
    let v_max = tank.volume_from_level(tank.max_level, &network.curves);

    match tq {
        // ── §6.7.1 CSTR ──────────────────────────────────────────────────────
        // Match EPANET's tankmix1: volume-weighted mixing of current tank
        // contents with inflow.  Bulk reactions are handled separately in
        // react_tanks() — do NOT add a reaction term here.
        TankQuality::Cstr { volume, conc } => {
            let v = *volume;
            let vnew = v + v_in;
            let c_new = if vnew > 0.0 {
                (*conc * v + v_in * c_in) / vnew
            } else {
                c_in
            };
            *conc = c_new;
            // Clamp the stored volume at v_max on overflow. The clamped-off water
            // spills out of the tank carrying c_new, so charge it to the outflow
            // ledger (§6.9) instead of letting the quality volume grow past
            // capacity (which would keep the overflow mass in final storage and
            // wrongly dilute the tank).
            let v_uncapped = (v + v_net).max(0.0);
            if tank.overflow && v_uncapped > v_max {
                mb.demand += (v_uncapped - v_max) * c_new;
                *volume = v_max;
            } else {
                *volume = v_uncapped;
            }
            c_new
        }

        // ── §6.7.2 Two-compartment ───────────────────────────────────────────
        TankQuality::TwoComp {
            mix_vol,
            mix_conc,
            stag_vol,
            stag_conc,
        } => {
            let v_mz = tank.mix_fraction * v_max;
            let v_sz = v_max - v_mz;

            if v_net >= 0.0 {
                // Filling or no-net-flow.
                // Step 1: mix inflow into mixing zone (concentration only).
                let w_in = v_in * c_in;
                if *mix_vol + v_in > 0.0 {
                    *mix_conc = (*mix_conc * *mix_vol + w_in) / (*mix_vol + v_in);
                }

                // Step 2: compute overflow from mixing zone.
                let v_t = (*mix_vol + v_net - v_mz).max(0.0);

                if v_t > 0.0 {
                    // Step 3: transfer overflow to stagnant zone.
                    *stag_conc = (*stag_conc * *stag_vol + *mix_conc * v_t) / (*stag_vol + v_t);
                    *mix_vol = v_mz;
                    *stag_vol += v_t;
                    if *stag_vol > v_sz {
                        // Surplus spills out of the tank carrying the stagnant-zone
                        // concentration — charge the departing mass to the outflow
                        // ledger (§6.9) rather than silently discarding it.
                        mb.demand += (*stag_vol - v_sz) * *stag_conc;
                        *stag_vol = v_sz;
                    }
                } else {
                    // Step 4: no overflow.
                    *mix_vol = (*mix_vol + v_net).clamp(0.0, v_mz);
                    if *mix_vol < v_mz {
                        *stag_vol = 0.0; // clear stagnant zone (§6.7.2)
                    }
                }
            } else {
                // Emptying.
                let v_t = stag_vol.min(v_net.abs());
                let w_in = v_in * c_in;
                // Step 2: mix inflow and transferred stagnant into mixing zone.
                let denom = *mix_vol + v_in + v_t;
                if denom > 0.0 {
                    *mix_conc = (*mix_conc * *mix_vol + w_in + *stag_conc * v_t) / denom;
                }
                *stag_vol = (*stag_vol - v_t).max(0.0);
                // Step 3: grouped so that v_t = -v_net leaves a full zone
                // exactly full, which the filling branch relies on.
                *mix_vol = (*mix_vol + (v_t + v_net)).clamp(0.0, v_mz);
            }

            // §6.7.2: apply bulk reactions to each zone after mixing.
            if reactive {
                let c0m = *mix_conc;
                let c0s = *stag_conc;
                let dcm = bulk_rate(kb, order, c0m, conc_limit) * dt;
                let dcs = bulk_rate(kb, order, c0s, conc_limit) * dt;
                *mix_conc = (c0m + dcm).clamp(0.0, C_MAX);
                *stag_conc = (c0s + dcs).clamp(0.0, C_MAX);
                mb.reacted += -(*mix_conc - c0m) * *mix_vol;
                mb.reacted += -(*stag_conc - c0s) * *stag_vol;
                if accumulate_rates {
                    mb.reacted_tank += dcm.abs() * *mix_vol;
                    mb.reacted_tank += dcs.abs() * *stag_vol;
                }
            }

            *mix_conc
        }

        // ── §6.7.3 FIFO plug flow ────────────────────────────────────────────
        TankQuality::Fifo { segments } => {
            // Inflow: push new segment at the back (newest/inlet end).
            if v_in > 0.0 {
                // Only a lone segment is ever left empty.
                if segments.len() == 1 && segments[0].volume <= 0.0 {
                    segments.clear();
                }
                push_segment_merge(
                    segments,
                    Segment {
                        volume: v_in,
                        concentration: c_in,
                    },
                    network.options.quality_tolerance,
                );
            }
            // Outflow: consume from front (oldest/outlet end).
            // Track withdrawn mass/volume for reporting quality (EPANET tankmix3).
            let mut vol_out = v_out;
            let mut vsum = 0.0_f64;
            let mut wsum = 0.0_f64;
            while vol_out > 0.0 {
                let is_last = segments.len() == 1;
                let Some(seg) = segments.front_mut() else {
                    break;
                };
                // The last segment supplies whatever is asked of it, and
                // stays, empty, to report what the tank held (§6.7).
                let vseg = if is_last {
                    vol_out
                } else {
                    vol_out.min(seg.volume)
                };
                vsum += vseg;
                wsum += seg.concentration * vseg;
                vol_out -= vseg;
                seg.volume = (seg.volume - vseg).max(0.0);
                if seg.volume <= 0.0 && !is_last {
                    segments.pop_front();
                }
            }
            // Overflow: the oldest water spills (§6.7.3).
            if tank.overflow && v_net > 0.0 {
                let stored: f64 = segments.iter().map(|s| s.volume).sum();
                let mut spill = stored - v_max;
                while spill > 0.0 {
                    let Some(seg) = segments.front_mut() else {
                        break;
                    };
                    mb.demand += spill_from(seg, &mut spill, v_max);
                    if seg.volume <= 0.0 {
                        segments.pop_front();
                    }
                }
            }
            // EPANET: tank->C = wsum/vsum (withdrawn avg), or first seg, or 0
            if vsum > 0.0 {
                wsum / vsum
            } else {
                // Nothing was withdrawn: report the outlet segment, or zero
                // when the tank has none left.
                segments.front().map_or(0.0, |s| s.concentration)
            }
        }

        // ── §6.7.4 LIFO stacked layers ───────────────────────────────────────
        TankQuality::Lifo { segments } => {
            // Outflow: consume from top (newest end) first. The last segment
            // stays when it is empty, to report what the tank held (§6.7).
            let mut vol_out = v_out;
            while vol_out > 0.0 {
                let is_last = segments.len() == 1;
                let Some(seg) = segments.last_mut() else {
                    break;
                };
                let rem = vol_out.min(seg.volume);
                vol_out -= rem;
                seg.volume -= rem;
                if is_last {
                    break;
                }
                if seg.volume <= 0.0 {
                    segments.pop();
                }
            }
            // What the stack could not supply comes out of the inflow.
            let v_in = v_in - vol_out;
            // Inflow: push new segment at the top.
            if v_in > 0.0 {
                // Only a lone segment is ever left empty.
                if segments.len() == 1 && segments[0].volume <= 0.0 {
                    segments.clear();
                }
                let tol = network.options.quality_tolerance;
                match segments.last_mut() {
                    Some(top) if tol > 0.0 && (top.concentration - c_in).abs() <= tol => {
                        top.volume += v_in; // merge
                    }
                    _ => segments.push(Segment {
                        volume: v_in,
                        concentration: c_in,
                    }),
                }
            }
            // Overflow: the newest water spills (§6.7.4).
            if tank.overflow && v_net > 0.0 {
                let stored: f64 = segments.iter().map(|s| s.volume).sum();
                let mut spill = stored - v_max;
                while spill > 0.0 {
                    let Some(seg) = segments.last_mut() else {
                        break;
                    };
                    mb.demand += spill_from(seg, &mut spill, v_max);
                    if seg.volume <= 0.0 {
                        segments.pop();
                    }
                }
            }
            segments.last().map_or(0.0, |s| s.concentration)
        }
    }
}

/// Takes `spill` out of a segment, or the whole segment when that would leave
/// only rounding behind. Returns the mass taken.
fn spill_from(seg: &mut Segment, spill: &mut f64, v_max: f64) -> f64 {
    let taken = if seg.volume - *spill <= 1.0e-9 * v_max {
        seg.volume
    } else {
        *spill
    };
    *spill -= taken;
    seg.volume -= taken;
    seg.concentration * taken
}

/// §6.4.2 Returns the stagnant-node concentration (average of nearest segments).
pub(super) fn stagnant_conc(
    node_0: usize,
    node_links: &[usize],
    network: &Network,
    pipe_quality: &[Option<PipeQuality>],
) -> f64 {
    let mut sum = 0.0_f64;
    let mut count = 0usize;
    for &k in node_links {
        let link = &network.links[k];
        let pq = match &pipe_quality[k] {
            Some(p) => p,
            None => continue,
        };
        // The orientation the segments are stored in (§6.3), which a
        // stagnant pipe keeps.
        let dir = pq.flow_dir;
        let is_inflow_to_node = (dir >= 0 && link.base.to_idx() == node_0)
            || (dir < 0 && link.base.from_idx() == node_0);
        let c_near = if is_inflow_to_node {
            pq.segments.front()
        } else {
            pq.segments.back()
        };
        if let Some(seg) = c_near {
            sum += seg.concentration;
            count += 1;
        }
    }
    if count > 0 {
        sum / count as f64
    } else {
        0.0
    }
}

/// §6.4.3 Returns the outflow concentration of a reservoir node at time `t`.
pub(super) fn reservoir_source_conc(
    node_0: usize,
    network: &Network,
    node_states: &[NodeState],
    mode: QualityMode,
    t: f64,
) -> f64 {
    match mode {
        QualityMode::Age => 0.0, // reservoirs reset age to 0
        QualityMode::Trace => {
            // 100 % if this is the trace node, 0 % otherwise.
            let node_id = &network.nodes[node_0].base.id;
            if network.options.trace_node.as_deref() == Some(node_id) {
                100.0
            } else {
                0.0
            }
        }
        _ => {
            // CHEMICAL: a Concentration-type source defines the outflow
            // concentration directly (§6.6 full override), evaluated at the
            // current time so patterned sources track their pattern. Other
            // source types (Mass/Setpoint/FlowPaced) adjust the reservoir's
            // baseline — its initial quality — during source injection
            // (§6.6), so they contribute nothing here.
            match &network.nodes[node_0].source {
                Some(src) if matches!(src.kind, crate::SourceType::Concentration) => src
                    .effective_value(
                        t,
                        &network.options,
                        &network.patterns,
                        &network.pattern_index,
                    ),
                Some(_) => network.nodes[node_0].base.initial_quality,
                None => node_states[node_0].quality,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simulation::contract::MassBalance;
    use crate::{SimulationOptions, Tank};

    #[test]
    fn reservoir_source_conc_tracks_pattern_and_source_type() {
        use crate::test_support::TestNetworkBuilder;
        use crate::{QualitySource, SourceType};

        let (mut net, ns, _ls) = TestNetworkBuilder::new()
            .reservoir("R1", 100.0)
            .junction("J1", 0.0, 10.0)
            .hw_pipe("P1", "R1", "J1", 1000.0, 12.0, 100.0)
            .pattern("SRC", &[1.0, 2.0])
            .node_quality("R1", 0.5)
            .build();

        // A patterned Concentration source must be evaluated at the current
        // time, not frozen at t = 0.
        net.nodes[0].source = Some(QualitySource {
            node: 1,
            kind: SourceType::Concentration,
            base_value: 10.0,
            pattern: Some("SRC".to_string()),
        });
        let t1 = net.options.pattern_step; // second pattern period, factor 2.0
        let c0 = reservoir_source_conc(0, &net, &ns, QualityMode::Chemical, 0.0);
        let c1 = reservoir_source_conc(0, &net, &ns, QualityMode::Chemical, t1);
        assert!((c0 - 10.0).abs() < 1e-12, "expected 10.0, got {c0}");
        assert!((c1 - 20.0).abs() < 1e-12, "expected 20.0, got {c1}");

        // A Mass-type rate (mg/min) must not be used directly as the outflow
        // concentration — the baseline is the reservoir's initial quality and
        // the mass injection is applied later in source injection (§6.6).
        net.nodes[0].source = Some(QualitySource {
            node: 1,
            kind: SourceType::Mass,
            base_value: 600.0,
            pattern: None,
        });
        let c = reservoir_source_conc(0, &net, &ns, QualityMode::Chemical, 0.0);
        assert!((c - 0.5).abs() < 1e-12, "expected baseline 0.5, got {c}");
    }

    /// Runs `(v_in, c_in, v_out)` steps through a FIFO or LIFO tank whose
    /// layers, oldest first, are `(volume, concentration)`. The tank's capacity
    /// is 100 m³. Returns the layers left, the last outflow concentration and
    /// the mass charged as spilled.
    #[allow(clippy::type_complexity)]
    fn run_layers(
        mix: crate::MixModel,
        overflow: bool,
        tolerance: f64,
        layers: &[(f64, f64)],
        steps: &[(f64, f64, f64)],
    ) -> (Vec<(f64, f64)>, f64, f64) {
        let (mut net, _, _) = crate::test_support::TestNetworkBuilder::new()
            .reservoir("R1", 100.0)
            .build();
        net.options.quality_tolerance = tolerance;
        let tank = Tank {
            min_level: 0.0,
            max_level: 1.0,
            initial_level: 0.0,
            diameter: (400.0 / std::f64::consts::PI).sqrt(),
            min_volume: 0.0,
            volume_curve: None,
            mix_model: mix,
            mix_fraction: 1.0,
            bulk_coeff: 0.0,
            overflow,
        };
        let layers = layers.iter().map(|&(volume, concentration)| Segment {
            volume,
            concentration,
        });
        let mut tq = Some(if mix == crate::MixModel::Fifo {
            TankQuality::Fifo {
                segments: layers.collect(),
            }
        } else {
            TankQuality::Lifo {
                segments: layers.collect(),
            }
        });
        let mut mb = MassBalance::default();
        let mut c_out = f64::NAN;
        for &(v_in, c_in, v_out) in steps {
            c_out = update_tank_mix(
                &mut tq,
                &net,
                &tank,
                c_in,
                v_in,
                v_out,
                v_in - v_out,
                0.0,
                1.0,
                0.0,
                1.0,
                false,
                &mut mb,
                false,
            );
        }
        let left: Vec<Segment> = match tq {
            Some(TankQuality::Fifo { segments }) => segments.into(),
            Some(TankQuality::Lifo { segments }) => segments,
            _ => unreachable!(),
        };
        let left = left.iter().map(|s| (s.volume, s.concentration)).collect();
        (left, c_out, mb.demand)
    }

    #[test]
    fn segment_tanks_draw_from_the_oldest_or_the_newest_layer() {
        let layers = [(10.0, 1.0), (10.0, 2.0), (10.0, 3.0)];
        let draw = [(0.0, 0.0, 15.0)];
        let (left, c, _) = run_layers(crate::MixModel::Fifo, false, 0.0, &layers, &draw);
        assert_eq!(left, [(5.0, 2.0), (10.0, 3.0)]);
        approx::assert_abs_diff_eq!(c, 20.0 / 15.0, epsilon = 1e-12);
        let (left, c, _) = run_layers(crate::MixModel::Lifo, false, 0.0, &layers, &draw);
        assert_eq!(left, [(10.0, 1.0), (5.0, 2.0)]);
        assert_eq!(c, 2.0);
    }

    /// §6.7: an emptied tank, overdrawn or not, reports the water it last held
    /// until more comes in, and then nothing of the old water is left. A
    /// tolerance of 10 merges anything with anything.
    #[test]
    fn an_emptied_segment_tank_reports_its_last_water_and_keeps_none() {
        for mix in [crate::MixModel::Fifo, crate::MixModel::Lifo] {
            for (drawn, tol) in [(10.0, 0.0), (10.0, 10.0), (12.0, 0.0), (12.0, 10.0)] {
                let mut steps = vec![(0.0, 0.0, drawn), (0.0, 0.0, 0.0)];
                let (left, c, _) = run_layers(mix, false, tol, &[(10.0, 5.0)], &steps);
                assert_eq!((left, c), (vec![(0.0, 5.0)], 5.0), "{mix:?} {drawn}");
                steps.push((3.0, 1.0, 0.0));
                let (left, c, _) = run_layers(mix, false, tol, &[(10.0, 5.0)], &steps);
                assert_eq!((left, c), (vec![(3.0, 1.0)], 1.0), "{mix:?} {drawn}");
            }
        }
    }

    #[test]
    fn a_segment_tank_that_may_not_overflow_keeps_what_is_over_its_rim() {
        for mix in [crate::MixModel::Fifo, crate::MixModel::Lifo] {
            let steps = [(5.0, 1.0, 0.0)];
            let (left, _, spilled) = run_layers(mix, false, 0.0, &[(98.0, 5.0)], &steps);
            assert_eq!(left, [(98.0, 5.0), (5.0, 1.0)], "{mix:?}");
            assert_eq!(spilled, 0.0, "{mix:?}");
        }
    }

    /// §6.7.4: what the stack cannot supply comes out of the step's inflow.
    #[test]
    fn a_lifo_tank_passes_on_more_than_it_stores() {
        let steps = [(10.0, 1.0, 9.0)];
        let (left, c, _) = run_layers(crate::MixModel::Lifo, false, 0.0, &[(0.5, 5.0)], &steps);
        assert_eq!((left, c), (vec![(1.5, 1.0)], 1.0));
    }

    /// §6.7.4: a full stack spills all of each inflow, down to the rounding,
    /// so it goes on reporting the water it holds.
    #[test]
    fn a_full_lifo_tank_reports_its_stored_water_while_it_spills() {
        // Layers whose sum rounds.
        let layers: Vec<(f64, f64)> = (0..300).map(|_| (100.0 / 300.0, 10.0)).collect();
        for n in 1..60 {
            let steps = vec![(0.7, 1.0, 0.0); n];
            let (left, c, spilled) = run_layers(crate::MixModel::Lifo, true, 0.0, &layers, &steps);
            assert_eq!(c, 10.0, "after {n} steps");
            assert!(left.len() <= 300, "after {n} steps");
            approx::assert_abs_diff_eq!(spilled, 0.7 * n as f64, epsilon = 1e-6);
        }
    }

    #[test]
    fn cstr_tank_mixing_dilution() {
        let tank = Tank {
            min_level: 0.0,
            max_level: 100.0,
            initial_level: 10.0,
            diameter: 11.285,
            min_volume: 0.0,
            volume_curve: None,
            mix_model: crate::MixModel::Cstr,
            mix_fraction: 1.0,
            bulk_coeff: 0.0,
            overflow: false,
        };
        let net = Network {
            title: vec![],
            options: SimulationOptions {
                quality_mode: crate::QualityMode::Chemical,
                bulk_coeff: 0.0,
                ..SimulationOptions::default()
            },
            patterns: vec![],
            curves: vec![],
            nodes: vec![],
            links: vec![],
            controls: vec![],
            rules: vec![],
            pattern_index: std::collections::HashMap::new(),
            report: crate::ReportOptions::default(),
            coordinates: std::collections::HashMap::new(),
            vertices: std::collections::HashMap::new(),
            node_tags: std::collections::HashMap::new(),
            link_tags: std::collections::HashMap::new(),
        };
        let mut tq = Some(TankQuality::Cstr {
            volume: 1000.0,
            conc: 5.0,
        });
        let mut mb = MassBalance::default();
        let c_out = update_tank_mix(
            &mut tq, &net, &tank, 0.0, 10.0, 10.0, 0.0, 0.0, 1.0, 0.0, 1.0, false, &mut mb, false,
        );
        approx::assert_abs_diff_eq!(c_out, 5000.0 / 1010.0, epsilon = 1e-12);
    }

    /// Drives a two-compartment tank, 0.8 full with a mixing zone of 0.3,
    /// through `(v_in, v_out, steps)` phases and checks, after every sub-step,
    /// that its stored volume and mass equal what has gone in less what has come
    /// out. Returns `(mix_vol, mix_conc, stag_vol, stag_conc)`. All volumes are
    /// fractions of the full tank.
    fn run_two_comp(phases: &[(f64, f64, usize)]) -> (f64, f64, f64, f64) {
        let (net, _, _) = crate::test_support::TestNetworkBuilder::new()
            .reservoir("R1", 100.0)
            .tank_with_mixing(
                "T1",
                0.0,
                10.0,
                0.0,
                10.0,
                20.0,
                crate::MixModel::TwoCompartment,
                0.3,
            )
            .hw_pipe("P1", "R1", "T1", 100.0, 12.0, 100.0)
            .build();
        let crate::NodeKind::Tank(tank) = &net.nodes[1].kind else {
            panic!("expected a tank")
        };
        let v_max = tank.volume_from_level(tank.max_level, &net.curves);
        let v_mz = tank.mix_fraction * v_max;

        let c_in = 7.0;
        let mut volume = 0.8 * v_max;
        let mut mass = 4.0 * v_mz + (volume - v_mz);
        let (mut mv, mut mc, mut sv, mut sc) = (v_mz, 4.0, volume - v_mz, 1.0);
        let mut mb = MassBalance::default();
        for &(f_in, f_out, steps) in phases {
            let (v_in, v_out) = (f_in * v_max, f_out * v_max);
            for _ in 0..steps {
                let mut tq = Some(TankQuality::TwoComp {
                    mix_vol: mv,
                    mix_conc: mc,
                    stag_vol: sv,
                    stag_conc: sc,
                });
                let c_out = update_tank_mix(
                    &mut tq,
                    &net,
                    tank,
                    c_in,
                    v_in,
                    v_out,
                    v_in - v_out,
                    0.0,
                    1.0,
                    0.0,
                    1.0,
                    false,
                    &mut mb,
                    false,
                );
                let Some(TankQuality::TwoComp {
                    mix_vol,
                    mix_conc,
                    stag_vol,
                    stag_conc,
                }) = tq
                else {
                    panic!("expected two compartments")
                };
                (mv, mc, sv, sc) = (mix_vol, mix_conc, stag_vol, stag_conc);

                volume += v_in - v_out;
                mass += c_in * v_in - c_out * v_out;
                approx::assert_abs_diff_eq!(mv + sv, volume, epsilon = 1e-9 * v_max);
                approx::assert_abs_diff_eq!(mc * mv + sc * sv, mass, epsilon = 1e-9 * v_max);
                // The stagnant zone holds water only while the mixing zone is
                // exactly full: an ulp short would discard it at zero net flow.
                if sv > 0.0 {
                    assert_eq!(mv, v_mz);
                }
            }
        }
        (mv / v_max, mc, sv / v_max, sc)
    }

    #[test]
    fn two_comp_drain_through_mixing_zone_conserves_mass() {
        // The stagnant 0.5 runs out part-way through step 8, after which the
        // mixing zone itself drains.
        let (mix_vol, _, stag_vol, _) = run_two_comp(&[(0.02, 0.09, 10)]);
        approx::assert_abs_diff_eq!(mix_vol, 0.1, epsilon = 1e-9);
        assert_eq!(stag_vol, 0.0);
    }

    #[test]
    fn two_comp_drain_and_refill_conserves_mass() {
        // Drain to 0.1, refill to 0.6 (past the zone's capacity), stand at zero
        // net flow, then draw part of the stagnant zone back.
        let (mix_vol, mix_conc, stag_vol, stag_conc) = run_two_comp(&[
            (0.0, 0.07, 10),
            (0.06, 0.01, 10),
            (0.03, 0.03, 3),
            (0.0, 0.05, 2),
        ]);
        approx::assert_abs_diff_eq!(mix_vol, 0.3, epsilon = 1e-9);
        approx::assert_abs_diff_eq!(stag_vol, 0.2, epsilon = 1e-9);
        assert!(mix_conc < 7.0 && stag_conc < mix_conc);

        // The same cycle drained into the mixing zone a second time.
        let (mix_vol, _, stag_vol, _) =
            run_two_comp(&[(0.0, 0.07, 10), (0.06, 0.01, 10), (0.0, 0.05, 9)]);
        approx::assert_abs_diff_eq!(mix_vol, 0.15, epsilon = 1e-9);
        assert_eq!(stag_vol, 0.0);
    }

    #[test]
    fn two_comp_stagnant_draw_leaves_mixing_zone_exactly_full() {
        // Whether a sum rounds depends on the step, so sweep many of them. Each
        // draws on the stagnant zone alone, then stands at zero net flow, which
        // would discard that zone if the mixing zone were an ulp short.
        for i in 1..=50 {
            let out = 0.0097 * f64::from(i);
            let (_, _, stag_vol, _) = run_two_comp(&[(0.0, out, 1), (0.01, 0.01, 1)]);
            approx::assert_abs_diff_eq!(stag_vol, 0.5 - out, epsilon = 1e-9);
        }
    }

    #[test]
    fn two_comp_overdrawn_mixing_zone_stops_at_empty() {
        // §6.7.2: the mixing-zone volume is floored at zero.
        let tank = Tank {
            min_level: 0.0,
            max_level: 10.0,
            initial_level: 1.0,
            diameter: 10.0,
            min_volume: 0.0,
            volume_curve: None,
            mix_model: crate::MixModel::TwoCompartment,
            mix_fraction: 0.5,
            bulk_coeff: 0.0,
            overflow: false,
        };
        let (net, _, _) = crate::test_support::TestNetworkBuilder::new()
            .reservoir("R1", 1.0)
            .build();
        let mut tq = Some(TankQuality::TwoComp {
            mix_vol: 5.0,
            mix_conc: 2.0,
            stag_vol: 0.0,
            stag_conc: 2.0,
        });
        let mut mb = MassBalance::default();
        let c = update_tank_mix(
            &mut tq, &net, &tank, 0.0, 0.0, 6.0, -6.0, 0.0, 1.0, 0.0, 1.0, false, &mut mb, false,
        );
        assert_eq!(c, 2.0);
        assert!(matches!(tq, Some(TankQuality::TwoComp { mix_vol, .. }) if mix_vol == 0.0));
    }
}
