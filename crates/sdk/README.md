# hydra-sdk

[![Crates.io](https://img.shields.io/crates/v/hydra-sdk)](https://crates.io/crates/hydra-sdk)
[![License: AGPL v3](https://img.shields.io/badge/License-AGPL_v3-blue.svg)](https://github.com/neeraip/hydra/blob/main/LICENSE)

Water infrastructure simulation: EPANET-compatible water distribution and SWMM-compatible urban drainage simulation.

`hydra-sdk` is the user-facing library crate for [Hydra](https://github.com/neeraip/hydra). It is the single dependency you add to build on Hydra: it re-exports the water-distribution engine (`hydra-engine-wds`, flattened at the crate root), the urban-drainage engine (`hydra-engine-uds`, namespaced as `uds`), the dialect crates (`hydra-interop-epanet` as `epanet`, which also feeds the conventional `io` module, and `hydra-interop-swmm` as `swmm`; the engines themselves are format-blind), engine dispatch (`hydra-engines`, which routes a model of unknown provenance to its engine), the shared foundation contracts (`hydra-common`: engine identity and the reportable-output contract), and report generation (`hydra-report`: templates, document assembly, and the txt/csv/html/pdf renderers), with all internal crate versions pre-pinned.

**[→ Full documentation](https://neeraip.github.io/hydra/docs/sdk/overview.html)**

## Install

```toml
[dependencies]
hydra-sdk = "17"
```

## Quick start

```rust
use hydra_sdk::{io, LinkQuantity, NodeQuantity, Simulation};

let bytes = std::fs::read("network.inp").unwrap();
let network = io::parse(&bytes).unwrap();

let mut sim = Simulation::create();
sim.load(network).unwrap();

// A session holds one instant at a time, so a series is read by
// walking the run. `sim.run()` goes straight to the end instead.
loop {
    let dt = sim.step_hydraulics().unwrap();
    if let Some(t) = sim.current_time() {
        let head = sim.get_node_result("J1", NodeQuantity::Head).unwrap();
        let flow = sim.get_link_result("P1", LinkQuantity::Flow).unwrap();
        println!("t={t:.0}s  head={head:.3}  flow={flow:.6}");
    }
    if dt == 0.0 {
        break;
    }
}
```

An urban drainage model opens from its text through
`swmm::session::open`. When it declares climate, rain or 2D mesh files,
read them yourself and pass their contents together to
`swmm::session::open_with_auxiliaries`.

## What the water distribution engine models

- Extended-period steady-state hydraulics (Global Gradient Algorithm)
- Pressure-driven and demand-driven demand models
- Conservative and reactive constituent transport (water quality, age, source tracing)
- EPANET `.inp` format input, any 2.x release; binary `.out` and plain-text `.rpt` output
- Report generation from saved templates (txt, csv, html, and optional pdf)

It does **not** model pressure transients, water-hammer, or multi-phase flow.

## WebAssembly

The crate compiles for `wasm32-unknown-unknown`: the engines take model
bytes in memory and perform no file I/O of their own, so a browser or any
other wasm host can run them. CI checks this target on every commit.
[Hydra's browser demo](https://neeraip.github.io/hydra/try/) is this crate
running in a tab; its source (`crates/demo` in the repository) doubles as
the integration example. The one surface that does not carry over is the
path-based streaming reader for large `.out` result files, which exists
precisely because a filesystem does.

## License

[AGPL v3](https://github.com/neeraip/hydra/blob/main/LICENSE). See [COMMERCIAL_LICENSE.md](https://github.com/neeraip/hydra/blob/main/COMMERCIAL_LICENSE.md) for commercial licensing options.
