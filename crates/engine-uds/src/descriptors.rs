//! The engine's published catalogs under the hydra-common element,
//! quantity, and result-variable contracts (hydra-common spec §4–§6).
//!
//! Presentation-facing projections of the data model (model spec §2): they
//! let an application enumerate, render, and inspect a uds model and its
//! results without SWMM knowledge. The subcatchment is the contract's
//! region proof case — an areal element discharging to a point outlet.
//!
//! Pollutant concentration series are absent from the static variable
//! catalogs and arrive through the model-derived ones (the `_for`
//! functions): one series exists per pollutant a model declares, so a
//! catalog fixed in this engine's own code cannot name them at all
//! (spec §6.3).

use hydra_common::{
    AttributeDescriptor, ElementClass, ElementKind, ElementRole, ModelVariable, OptionKind,
    QuantityDescriptor, RampHint, VariableDescriptor,
};

// ── Element kinds (spec §4.2) ─────────────────────────────────────────────────

/// The engine's element kinds, in presentation order.
///
/// Grouped by element class, in the order the contract declares them —
/// points, then polylines, then regions, then collections. An application
/// that lays a tab or a chip out per kind then reads network before
/// catchment, which is the order someone inspecting a model works in even
/// though the water runs the other way.
pub const ELEMENT_KINDS: &[ElementKind] = &[
    ElementKind {
        id: "junction",
        group: Some("Nodes"),
        label: "Junction",
        label_plural: "Junctions",
        class: ElementClass::Point,
        role: Some(ElementRole::Conveyance),
        badge: "J",
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "outfall",
        group: Some("Nodes"),
        label: "Outfall",
        label_plural: "Outfalls",
        class: ElementClass::Point,
        role: Some(ElementRole::Boundary),
        badge: "OF",
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "divider",
        group: Some("Nodes"),
        label: "Divider",
        label_plural: "Dividers",
        class: ElementClass::Point,
        role: Some(ElementRole::Control),
        badge: "FD",
        // Creatable, despite the file format making it look otherwise:
        // under the one routing form this engine solves, a divider *is*
        // an ordinary junction (§7.5), and its split rule is carried for
        // the import record rather than evaluated. So a new one needs
        // nothing invented — no diverted link is what `*` means, and the
        // overflow rule takes no parameters.
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "storage",
        group: Some("Nodes"),
        label: "Storage unit",
        label_plural: "Storage units",
        class: ElementClass::Point,
        role: Some(ElementRole::Boundary),
        badge: "SU",
        // Creatable as a prismatic tank, whose depth and area are asked
        // for. A tabulated or fitted relation is still authored by
        // pointing the unit at a curve afterwards.
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "conduit",
        group: Some("Links"),
        label: "Conduit",
        label_plural: "Conduits",
        class: ElementClass::Polyline,
        role: Some(ElementRole::Conveyance),
        badge: "C",
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "pump",
        group: Some("Links"),
        label: "Pump",
        label_plural: "Pumps",
        class: ElementClass::Polyline,
        role: Some(ElementRole::Control),
        badge: "PU",
        // Creatable for the same reason: its curve is a declared
        // reference now, so it is asked for rather than invented.
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "orifice",
        group: Some("Links"),
        label: "Orifice",
        label_plural: "Orifices",
        class: ElementClass::Polyline,
        role: Some(ElementRole::Control),
        badge: "OR",
        // Creatable since its opening became editable: the size is
        // asked for, and the coefficient the catalog declares.
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "weir",
        group: Some("Links"),
        label: "Weir",
        label_plural: "Weirs",
        class: ElementClass::Polyline,
        role: Some(ElementRole::Control),
        badge: "W",
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "outlet",
        group: Some("Links"),
        label: "Outlet",
        label_plural: "Outlets",
        class: ElementClass::Polyline,
        role: Some(ElementRole::Control),
        badge: "OL",
        // Creatable once its rating could be asked for rather than
        // invented. No value for a rating coefficient is more defensible
        // than another, which is a reason to ask and was never a reason
        // to refuse — the same correction a weir's crest height needed.
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "subcatchment",
        group: Some("Rainfall and runoff"),
        label: "Subcatchment",
        label_plural: "Subcatchments",
        class: ElementClass::Region,
        role: Some(ElementRole::Boundary),
        badge: "SC",
        // Creatable, and its refusal was wrong twice over: an area is a
        // plain number here and the polygon is optional display
        // geometry. What a new one really needs is a gage and an outlet,
        // and both are references the create can now be given.
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "raingage",
        group: Some("Rainfall and runoff"),
        label: "Rain gage",
        label_plural: "Rain gages",
        class: ElementClass::Point,
        role: None,
        badge: "RG",
        // Creatable since the catalog says which kind its source names:
        // a form can ask for the series, which is the thing that had to
        // exist first.
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "curve",
        group: Some("Curves and patterns"),
        label: "Curve",
        label_plural: "Curves",
        class: ElementClass::Collection,
        role: None,
        badge: "Cv",
        creatable: true,
        // Creatable since a form can ask for a choice. The role is the
        // whole difficulty — it decides what units the two columns are
        // read in — so it is chosen rather than defaulted, and there is
        // nothing else a new curve needs.
        not_creatable_because: None,
    },
    ElementKind {
        id: "pattern",
        group: Some("Curves and patterns"),
        label: "Pattern",
        label_plural: "Patterns",
        class: ElementClass::Collection,
        role: None,
        badge: "Pa",
        // Creatable since its multipliers became editable. Its kind
        // decides the pattern's *length* rather than what its numbers
        // mean, so a flat hourly one is complete rather than a guess.
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "timeseries",
        group: Some("Rainfall records"),
        label: "Time series",
        label_plural: "Time series",
        class: ElementClass::Collection,
        role: None,
        badge: "Ts",
        // Creatable since its values became editable. A new one is two
        // readings of nothing an hour apart, which is a series rather
        // than a placeholder — and not an empty one, which the writer
        // would drop at the next save.
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "hydrograph",
        group: Some("Rainfall records"),
        label: "Unit hydrograph",
        label_plural: "Unit hydrographs",
        class: ElementClass::Collection,
        role: None,
        badge: "Uh",
        creatable: false,
        not_creatable_because: Some("a unit hydrograph is its per-month responses"),
    },
    ElementKind {
        id: "pollutant",
        group: Some("Water quality"),
        label: "Pollutant",
        label_plural: "Pollutants",
        class: ElementClass::Collection,
        role: None,
        badge: "Po",
        // Creatable, and its refusal named the wrong thing: buildup and
        // washoff are kept on the *land uses*, not here. A new one is a
        // constituent that exists and which nothing yet generates —
        // every value a genuine zero.
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "landuse",
        group: Some("Water quality"),
        label: "Land use",
        label_plural: "Land uses",
        class: ElementClass::Collection,
        role: None,
        badge: "Lu",
        // Creatable: a land use with no accumulation covers ground and
        // contributes nothing, which is a state a model may hold rather
        // than a value standing in for one.
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "aquifer",
        group: Some("Ground and climate"),
        label: "Aquifer",
        label_plural: "Aquifers",
        class: ElementClass::Collection,
        role: None,
        badge: "Aq",
        // Creatable since its parameters became editable. The refusal
        // this replaces was about the two elevations being invented at
        // datum; the form asks for them now, and for the rest, which is
        // what the objection actually wanted.
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "snowpack",
        group: Some("Ground and climate"),
        label: "Snow pack",
        label_plural: "Snow packs",
        class: ElementClass::Collection,
        role: None,
        badge: "Sn",
        creatable: false,
        not_creatable_because: Some(
            "a snow pack of no surfaces melts nothing and is written as no lines \
             at all, so a new one would vanish at the next save",
        ),
    },
    ElementKind {
        id: "rule",
        group: Some("Controls"),
        label: "Control rule",
        label_plural: "Control rules",
        class: ElementClass::Collection,
        role: None,
        badge: "Ru",
        creatable: false,
        not_creatable_because: Some(
            "a rule is a statement about the network, which has to be written out",
        ),
    },
    ElementKind {
        id: "lidcontrol",
        group: Some("Runoff controls"),
        label: "LID control",
        label_plural: "LID controls",
        class: ElementClass::Collection,
        role: None,
        badge: "Li",
        // Creatable since its layers became editable. A new one is its
        // id and its unit type, with the layers entered afterwards —
        // the same shape a transect took when its survey points became
        // editable. The refusal this replaces was true while nothing
        // could reach a layer, and only while.
        creatable: true,
        not_creatable_because: None,
    },
    ElementKind {
        id: "transect",
        group: Some("Street drainage"),
        label: "Transect",
        label_plural: "Transects",
        class: ElementClass::Collection,
        role: None,
        badge: "Tr",
        // Creatable since those pairs became editable: a new one is two
        // flat survey points, and its shape is entered afterwards.
        creatable: true,
        not_creatable_because: None,
    },
    // A street cross-section: the roadway geometry a conduit routes surface
    // flow across in a dual-drainage model. A named registry like transects
    // and curves, referenced by conduits rather than placed on the map.
    ElementKind {
        id: "street",
        group: Some("Street drainage"),
        label: "Street",
        label_plural: "Streets",
        class: ElementClass::Collection,
        role: None,
        badge: "St",
        // Creatable since its geometry became editable. Every dimension
        // is asked for, because each describes one particular street.
        creatable: true,
        not_creatable_because: None,
    },
    // An inlet design: the grate, curb opening or slotted drain through
    // which a street captures flow into the sewer below. One design serves
    // any number of streets, which is why it is a registry entry and not a
    // property of the conduit that uses it.
    ElementKind {
        id: "inlet",
        group: Some("Street drainage"),
        label: "Inlet design",
        label_plural: "Inlet designs",
        class: ElementClass::Collection,
        role: None,
        badge: "In",
        // Creatable since that geometry became editable. A design may
        // carry a grate, a curb opening and a slot at once, so the form
        // offers all three and builds whichever were given a size —
        // which is conditional in what it produces without being
        // conditional in what it asks.
        creatable: true,
        not_creatable_because: None,
    },
];

// ── Quantities (spec §5) ──────────────────────────────────────────────────────

/// The engine's quantity catalog. SI display units follow the SWMM
/// convention (CMS-family), US-customary the CFS family; temperature is
/// the affine case the contract's offset exists for.
pub const QUANTITIES: &[QuantityDescriptor] = &[
    q("length", "m", "ft", 3.280_84, 0.0, 1, 1),
    q("elevation", "m", "ft", 3.280_84, 0.0, 2, 2),
    q("depth", "m", "ft", 3.280_84, 0.0, 2, 2),
    q("flow", "m³/s", "cfs", 35.314_7, 0.0, 3, 2),
    q("velocity", "m/s", "ft/s", 3.280_84, 0.0, 2, 2),
    q("rainfall", "mm/hr", "in/hr", 0.039_370_1, 0.0, 1, 2),
    q("infiltration", "mm/hr", "in/hr", 0.039_370_1, 0.0, 2, 3),
    // Accumulated depth of precipitation or loss (§13.3) — a distinct
    // quantity from the rates above and from node "depth" (metres):
    // storm totals read in millimetres and inches.
    q("precipitation", "mm", "in", 0.039_370_1, 0.0, 1, 2),
    q("area", "ha", "ac", 2.471_05, 0.0, 2, 2),
    // Water surface of a storage unit, distinct from the catchment "area"
    // above: a small tank in hectares rounds to nothing.
    q("surfaceArea", "m²", "ft²", 10.763_910_4, 0.0, 2, 1),
    q("volume", "m³", "ft³", 35.314_7, 0.0, 1, 0),
    // A pollutant declares which of these three its concentrations are
    // in (§2.8), so a result variable carries the key matching its own
    // pollutant rather than one standing for all of them. None converts:
    // the host format states concentrations the same way in either unit
    // system.
    q("concentration", "mg/L", "mg/L", 1.0, 0.0, 2, 2),
    q("concentrationMicro", "µg/L", "µg/L", 1.0, 0.0, 2, 2),
    q("concentrationCount", "count/L", "count/L", 1.0, 0.0, 0, 0),
    q("percent", "%", "%", 1.0, 0.0, 1, 1),
    q("temperature", "°C", "°F", 1.8, 32.0, 1, 1),
];

/// Shorthand constructor keeping the table above readable.
const fn q(
    key: &'static str,
    si: &'static str,
    us: &'static str,
    scale: f64,
    offset: f64,
    si_dec: u8,
    us_dec: u8,
) -> QuantityDescriptor {
    QuantityDescriptor {
        key,
        si_label: si,
        us_label: us,
        si_to_us_scale: scale,
        si_to_us_offset: offset,
        si_decimals: si_dec,
        us_decimals: us_dec,
    }
}

// ── Attribute schemas (spec §4.3) ─────────────────────────────────────────────

/// The display attributes of one element kind, or empty for an unknown id —
/// advisory, like a block-options description.
pub fn attribute_schema(kind_id: &str) -> Vec<AttributeDescriptor> {
    let mut schema = own_attributes(kind_id);
    // Last, and after every one of the model's own values: a tag is a
    // note the modeller keeps beside the element, not something the
    // solver reads. Offered for every kind the tag section can name —
    // its three object words are subcatchment, node and link, which is
    // the three spatial classes.
    if taggable(kind_id) {
        schema.push(rw("tag", "Tag", text(), None));
    }
    schema
}

/// Whether `[TAGS]` can name this kind. A curve, a pattern or a time
/// series is a container the section has no grammar for.
fn taggable(kind_id: &str) -> bool {
    ELEMENT_KINDS.iter().any(|k| {
        k.id == kind_id
            && matches!(
                k.class,
                ElementClass::Point | ElementClass::Polyline | ElementClass::Region
            )
    })
}

/// The attributes a kind has of its own, before the ones every element
/// carries.
fn own_attributes(kind_id: &str) -> Vec<AttributeDescriptor> {
    match kind_id {
        "subcatchment" => vec![
            rw("raingage", "Rain gage", text(), None),
            rw("outlet", "Outlet", text(), None),
            rw("area", "Area", num(), Some("area")),
            rw("width", "Width", num(), Some("length")),
            rw("slope", "Slope", num(), Some("percent")),
            rw("imperviousness", "Imperviousness", num(), Some("percent")),
        ],
        "junction" => vec![
            rw("invert", "Invert elevation", num(), Some("elevation")),
            rw("maxDepth", "Maximum depth", num(), Some("depth")),
            rw("initDepth", "Initial depth", num(), Some("depth")),
        ],
        "outfall" => vec![
            rw("invert", "Invert elevation", num(), Some("elevation")),
            attr(
                "boundary",
                "Boundary",
                OptionKind::Choice {
                    default: None,
                    items: ["FREE", "NORMAL", "FIXED", "TIDAL", "TIMESERIES"]
                        .iter()
                        .map(|v| hydra_common::ChoiceItem {
                            value: (*v).to_string(),
                            label: (*v).to_string(),
                        })
                        .collect(),
                },
                None,
            ),
            attr(
                "gated",
                "Flap gated",
                OptionKind::Boolean { default: None },
                None,
            ),
        ],
        "divider" => vec![
            rw("invert", "Invert elevation", num(), Some("elevation")),
            // A divider is a junction under the one solver (§7.5) and
            // carries a junction's depths; the schema simply never
            // published them, so a divider's table showed one column
            // where a junction's showed three.
            rw("maxDepth", "Maximum depth", num(), Some("depth")),
            rw("initDepth", "Initial depth", num(), Some("depth")),
            rw("divertedLink", "Diverted link", text(), None),
        ],
        "storage" => vec![
            rw("invert", "Invert elevation", num(), Some("elevation")),
            rw("maxDepth", "Maximum depth", num(), Some("depth")),
            attr("shape", "Shape", text(), None),
            // Only for a storage unit whose area does not vary with
            // depth. One number cannot describe a tabulated or fitted
            // relation, and an element that has no such value carries no
            // row for it (§4.5.1) rather than a misleading one.
            rw("surfaceArea", "Surface area", num(), Some("surfaceArea")),
        ],
        "raingage" => vec![
            attr("format", "Data format", text(), None),
            attr("interval", "Recording interval", text(), None),
            // The record it reads. Writable and declared as a reference,
            // which is what lets a gage be created at all: it names a
            // series that has to exist first, and nothing could ask for
            // one until this said which kind it names.
            rw("source", "Data source", text(), None),
        ],
        "conduit" => vec![
            rw("length", "Length", num(), Some("length")),
            rw("roughness", "Roughness", num(), None),
            attr("shape", "Cross-section", text(), None),
            attr("maxDepth", "Full depth", num(), Some("depth")),
        ],
        "pump" => vec![
            rw("curve", "Pump curve", text(), None),
            attr(
                "initStatus",
                "Initial status",
                OptionKind::Boolean { default: None },
                None,
            ),
        ],
        "orifice" => vec![
            attr(
                "orientation",
                "Orientation",
                OptionKind::Choice {
                    default: None,
                    items: ["SIDE", "BOTTOM"]
                        .iter()
                        .map(|v| hydra_common::ChoiceItem {
                            value: (*v).to_string(),
                            label: (*v).to_string(),
                        })
                        .collect(),
                },
                None,
            ),
            // The opening. Editable since it became servable at all —
            // the schema declared a height for the life of this catalog
            // and no value was ever attached to it, so the row was
            // dropped and an orifice's size was unreadable.
            rw("height", "Opening height", num(), Some("depth")),
            rw("width", "Opening width", num(), Some("length")),
            rw(
                "dischargeCoeff",
                "Discharge coefficient",
                // The sharp-edged orifice value every text prints, and
                // dimensionless, so it needs no unit interpretation.
                numd(0.65),
                None,
            ),
        ],
        "weir" => vec![
            rw("crestHeight", "Crest height", num(), Some("depth")),
            // Not "length": a conduit's `length` is how far it runs, and
            // one key meaning two things across two kinds is how a reader
            // comes to believe they are the same measurement.
            rw("crestLength", "Crest length", num(), Some("length")),
            rw(
                "dischargeCoeff",
                "Discharge coefficient",
                // Declared, so a form creating one starts from the value
                // every text prints for a transverse weir rather than
                // from zero. 1.84 in SI; the file's own units convert.
                numd(1.84),
                None,
            ),
        ],
        "outlet" => vec![
            // A rating is either a curve or a power relation, so both are
            // offered and whichever is given decides which the outlet
            // has — the same shape an inlet's three openings take. Two
            // numbers with no conventional value, asked for rather than
            // supplied, which is what the refusal this replaced was
            // really about.
            rw("outletCurve", "Rating curve", text(), None),
            rw("ratingCoeff", "Rating coefficient", num(), None),
            rw("ratingExponent", "Rating exponent", num(), None),
            attr(
                "gated",
                "Flap gated",
                OptionKind::Boolean { default: None },
                None,
            ),
        ],
        // ── Collections (§4.1 `collection` class) ─────────────────────
        //
        // These carry no geometry, so an application lists them the same
        // way it lists a junction: by id, with the columns declared here.
        // The point of each is a table or a rule body — too large for a
        // cell — so the schemas describe *what a row is* and how big,
        // leaving the contents to a dedicated editor.
        // Every one is a stored value a modeller sets, so every one is
        // writable. They were published read-only, and three of the ten
        // were not published at all.
        "pollutant" => vec![
            rw("units", "Units", concentration_units(), None),
            rw("rainConc", "Rainfall conc.", num(), Some("concentration")),
            rw(
                "groundwaterConc",
                "Groundwater conc.",
                num(),
                Some("concentration"),
            ),
            rw("rdiiConc", "RDII conc.", num(), Some("concentration")),
            rw("dwfConc", "Dry-weather conc.", num(), Some("concentration")),
            rw("initConc", "Initial conc.", num(), Some("concentration")),
            // First-order decay, per day: dimensionless in the §5 catalog
            // because a reciprocal-time quantity has no entry there. The
            // engine stores it per second, and the boundary that converts
            // is the one this label describes.
            rw("decay", "Decay (1/day)", num(), None),
            rw(
                "snowOnly",
                "Snow only",
                OptionKind::Boolean { default: None },
                None,
            ),
            // The co-pollutant relation: this constituent's load gains a
            // fraction of another's, so the field names an element.
            rw("coPollutant", "Co-pollutant", text(), None),
            rw("coFraction", "Co-pollutant fraction", num(), None),
        ],
        "curve" => vec![
            // The role, which is the whole of what a new curve needs and
            // the reason the kind was unreachable: it decides what units
            // the two columns are *read* in, so no default is defensible
            // and the choice has to be made rather than supplied.
            rw("curveType", "Type", curve_roles(), None),
            // A count; the points themselves are the element's contents
            // (§4.5.2.2), edited in their own panel.
            attr("points", "Points", num(), None),
        ],
        "timeseries" => vec![
            attr("source", "Source", text(), None),
            attr("points", "Points", num(), None),
        ],
        "pattern" => vec![
            // The period a pattern repeats over. Writable, and refused
            // where the multipliers it already holds do not suit the new
            // one — a monthly pattern is twelve numbers and an hourly
            // one is twenty-four, so changing the type is a claim about
            // the contents rather than a label on them.
            rw("patternType", "Type", pattern_kinds(), None),
            attr("factors", "Factors", num(), None),
        ],
        "rule" => vec![attr("clauses", "Clauses", num(), None)],
        // ── Process parameter sets ────────────────────────────────────
        //
        // Named registries the model references by id: a subcatchment
        // names its land uses, an aquifer, a snow pack; a storage vertex
        // names a unit hydrograph group. Each is a parameter set rather
        // than a table, so the columns are the parameters a modeller
        // compares across the set, and the deeper structure (per-pollutant
        // buildup curves, per-month responses, per-layer LID geometry)
        // stays behind the row.
        "landuse" => vec![
            attr("sweepInterval", "Sweep interval (days)", num(), None),
            // A fraction of available load, not a percentage: the parser
            // rejects anything outside 0–1, so labelling it `percent`
            // would render 0.5 as "0.5 %" and mean 50.
            attr("sweepRemoval", "Sweep removal (fraction)", num(), None),
            attr("sweepDaysSince", "Days since swept", num(), None),
            attr("buildupFor", "Buildup defined", num(), None),
            attr("washoffFor", "Washoff defined", num(), None),
        ],
        // Every one of these is a stored value a modeller sets, so every one
        // is writable. Six of the twelve were published read-only and the
        // other six were not published at all — so an aquifer could be
        // looked at, partly, and changed in no respect.
        //
        // The soil parameters start at the values the predecessor's own
        // editor offers: 5 in/hr, 15 ft, 14 ft and 0.002 in/hr, stated here
        // in SI. The two elevations declare nothing, because where the
        // ground is belongs to the site.
        "aquifer" => vec![
            rw("porosity", "Porosity", numd(0.5), None),
            rw("wiltingPoint", "Wilting point", numd(0.15), None),
            rw("fieldCapacity", "Field capacity", numd(0.30), None),
            rw(
                "conductivity",
                "Conductivity",
                numd(127.0),
                Some("infiltration"),
            ),
            rw("conductivitySlope", "Conductivity slope", numd(10.0), None),
            rw("tensionSlope", "Tension slope", numd(4.572), Some("depth")),
            rw("upperEvapFrac", "Upper evap. fraction", numd(0.35), None),
            rw(
                "lowerEvapDepth",
                "Lower evap. depth",
                numd(4.2672),
                Some("depth"),
            ),
            rw(
                "lowerLossCoeff",
                "Deep percolation",
                numd(0.0508),
                Some("infiltration"),
            ),
            // The two the refusal to create one was about: an aquifer
            // sits at a bottom elevation and a water table, and a form
            // that asks for them is what makes a new one possible.
            rw("bottomElev", "Bottom elevation", num(), Some("elevation")),
            rw("waterTableElev", "Water table", num(), Some("elevation")),
            rw("upperMoisture", "Initial upper moisture", numd(0.30), None),
        ],
        "snowpack" => vec![
            attr("surfaces", "Surfaces defined", num(), None),
            // Stored, so writable. The surfaces beside it are a record
            // set of their own and the removal rule is derived from
            // whether one was supplied, which is why those two stay as
            // they are.
            rw("plowFraction", "Plowable fraction", num(), None),
            attr(
                "removal",
                "Removal defined",
                OptionKind::Boolean { default: None },
                None,
            ),
        ],
        "hydrograph" => vec![
            // The gage driving the group, which is a stored reference
            // like any other and names the kind it may point at.
            rw("raingage", "Rain gage", text(), None),
            attr("responses", "Responses defined", num(), None),
        ],
        "lidcontrol" => vec![
            // Editable and asked for at creation, because it is the one
            // thing a control measure is before any layer is entered:
            // the unit type decides what the engine builds, not merely
            // what it is set to afterwards.
            rw("lidType", "Type", lid_kinds(), None),
            attr("layers", "Layers defined", num(), None),
            attr("removals", "Pollutant removals", num(), None),
        ],
        "transect" => vec![
            rw("nChannel", "Channel roughness", num(), None),
            rw("nLeft", "Left-bank roughness", num(), None),
            rw("nRight", "Right-bank roughness", num(), None),
            // A count, not a value: the stations themselves are the
            // element's contents (§4.5.2.2), edited in their own panel.
            attr("stations", "Stations", num(), None),
        ],
        "street" => vec![
            rw("crownWidth", "Crown width", num(), Some("length")),
            rw("curbHeight", "Curb height", num(), Some("length")),
            rw("crossSlope", "Cross slope", num(), Some("percent")),
            rw("roughness", "Roughness", num(), None),
            rw("gutterWidth", "Gutter width", num(), Some("length")),
            rw(
                "gutterDepression",
                "Gutter depression",
                num(),
                Some("length"),
            ),
            // Bounded, because the write is: a street has one side or
            // two, and a schema that said only "a number" let a form
            // offer three and left the refusal to the write.
            rw(
                "sides",
                "Sides",
                OptionKind::Integer {
                    default: None,
                    min: Some(1),
                    max: Some(2),
                },
                None,
            ),
        ],
        "inlet" => vec![
            // What the design *is* — a combination inlet carries more than
            // one, so this is a summary rather than a single type.
            attr("openings", "Openings", text(), None),
            // One design may carry a grate, a curb opening and a slot at
            // once, so all three pairs are offered and a size given to
            // none of them means that opening is absent. That is what the
            // file says too: a line per opening the design has.
            rw("grateLength", "Grate length", num(), Some("length")),
            rw("grateWidth", "Grate width", num(), Some("length")),
            rw(
                "grateType",
                "Grate type",
                OptionKind::Choice {
                    // The family the predecessor's own examples reach for
                    // first, and the one this list starts with.
                    default: Some("P_BAR-50".to_string()),
                    // The predecessor's own spellings, in its own order —
                    // these are what the file carries, so a value picked
                    // here writes back verbatim.
                    items: [
                        "P_BAR-50x100",
                        "P_BAR-50",
                        "P_BAR-30",
                        "CURVED_VANE",
                        "TILT_BAR-45",
                        "TILT_BAR-30",
                        "RETICULINE",
                        "GENERIC",
                    ]
                    .iter()
                    .map(|v| hydra_common::ChoiceItem {
                        value: (*v).to_string(),
                        label: (*v).to_string(),
                    })
                    .collect(),
                },
                None,
            ),
            rw("curbLength", "Curb length", num(), Some("length")),
            rw("curbHeight", "Curb opening height", num(), Some("length")),
            rw("slottedLength", "Slotted length", num(), Some("length")),
            rw("slottedWidth", "Slotted width", num(), Some("length")),
        ],
        _ => Vec::new(),
    }
}

/// A read-only attribute: shown, never offered for editing.
///
/// The bulk of this engine's schema. Most of what a drainage element
/// publishes either names a referent — a cross-section shape, a storage
/// curve, an outfall's boundary condition — or is a choice, and setting
/// one of those is a different operation from typing a number over it.
fn attr(key: &str, label: &str, kind: OptionKind, quantity: Option<&str>) -> AttributeDescriptor {
    descriptor(key, label, kind, quantity, false)
}

/// A writable attribute (spec §4.5.1).
fn rw(key: &str, label: &str, kind: OptionKind, quantity: Option<&str>) -> AttributeDescriptor {
    descriptor(key, label, kind, quantity, true)
}

fn descriptor(
    key: &str,
    label: &str,
    kind: OptionKind,
    quantity: Option<&str>,
    editable: bool,
) -> AttributeDescriptor {
    AttributeDescriptor {
        key: key.to_string(),
        label: label.to_string(),
        kind,
        quantity: quantity.map(str::to_string),
        editable,
        references: referenced_kinds(key),
    }
}

/// The kind an attribute names, for the attributes that name one
/// (spec §4.5.1.1).
///
/// Keyed by attribute key rather than declared at each call site
/// because the answer is a property of the key: wherever a schema
/// publishes it, it means the same thing. A key absent from here is not
/// a reference, which is the common case.
fn referenced_kinds(key: &str) -> Vec<String> {
    match key {
        "raingage" => vec!["raingage".to_string()],
        // A gage reads a time series; a pump follows a curve. Both name
        // something that has to exist first, which is why declaring the
        // kind is what makes the kind creatable.
        "source" => vec!["timeseries".to_string()],
        "curve" => vec!["curve".to_string()],
        "outletCurve" => vec!["curve".to_string()],
        // A constituent whose load gains a fraction of another's names
        // that other one, so the field offers the model's pollutants.
        "coPollutant" => vec!["pollutant".to_string()],
        // Every kind of conveyance node, *and* another subcatchment:
        // runoff either enters the network or cascades overland. This is
        // the attribute §4.5.1.1 was widened for — one kind id could not
        // say it, so the outlet went unwritable while it stayed one.
        "outlet" => kinds_of_class(ElementClass::Point)
            .chain(std::iter::once("subcatchment".to_string()))
            .collect(),
        // A link of any kind, so the divider knows which way the
        // diverted flow leaves.
        "divertedLink" => kinds_of_class(ElementClass::Polyline).collect(),
        _ => Vec::new(),
    }
}

/// The ids of every kind in a class, in catalog order — which is
/// presentation order, so an application offering them offers them the
/// way this engine would list them.
fn kinds_of_class(class: ElementClass) -> impl Iterator<Item = String> {
    ELEMENT_KINDS
        .iter()
        .filter(move |k| k.class == class)
        .map(|k| k.id.to_string())
}

/// A number the engine has a default for — what a form creating an
/// element should start the field at, rather than zero.
fn numd(default: f64) -> OptionKind {
    OptionKind::Number {
        default: Some(default),
        min: None,
        max: None,
    }
}

/// The curve roles, in the predecessor's own keywords.
///
/// No default: the role decides what the two columns *mean*, so a
/// storage curve created as a rating one is not a curve set to the wrong
/// thing — it is two numbers read in the wrong units.
/// The eight unit types (§3.4), in the keywords the file writes.
///
/// A choice rather than free text: there are exactly eight, the engine
/// resolves nothing else, and a control measure whose type was typed
/// wrong is one the reader has to correct before it can do anything.
/// The three concentration units, in the keywords the file writes.
///
/// The file's own words rather than the enum's: `MgPerL` is a name for
/// programmers and `MG/L` is the one on the page a modeller is reading
/// from.
/// The four periods a pattern may repeat over, in the file's keywords.
fn pattern_kinds() -> OptionKind {
    OptionKind::Choice {
        default: None,
        items: ["MONTHLY", "DAILY", "HOURLY", "WEEKEND"]
            .iter()
            .map(|v| hydra_common::ChoiceItem {
                value: (*v).to_string(),
                label: (*v).to_string(),
            })
            .collect(),
    }
}

fn concentration_units() -> OptionKind {
    OptionKind::Choice {
        default: None,
        items: ["MG/L", "UG/L", "#/L"]
            .iter()
            .map(|v| hydra_common::ChoiceItem {
                value: (*v).to_string(),
                label: (*v).to_string(),
            })
            .collect(),
    }
}

fn lid_kinds() -> OptionKind {
    OptionKind::Choice {
        default: None,
        items: ["BC", "RG", "GR", "IT", "PP", "RB", "VS", "RD"]
            .iter()
            .map(|v| hydra_common::ChoiceItem {
                value: (*v).to_string(),
                label: (*v).to_string(),
            })
            .collect(),
    }
}

fn curve_roles() -> OptionKind {
    OptionKind::Choice {
        default: None,
        items: [
            "STORAGE",
            "DIVERSION",
            "TIDAL",
            "RATING",
            "CONTROL",
            "SHAPE",
            "WEIR",
            "PUMP1",
            "PUMP2",
            "PUMP3",
            "PUMP4",
            "PUMP5",
        ]
        .iter()
        .map(|v| hydra_common::ChoiceItem {
            value: (*v).to_string(),
            label: (*v).to_string(),
        })
        .collect(),
    }
}

fn num() -> OptionKind {
    OptionKind::Number {
        default: None,
        min: None,
        max: None,
    }
}

fn text() -> OptionKind {
    OptionKind::Text { default: None }
}

// ── Result variables (spec §6) ────────────────────────────────────────────────

/// Result variables for an element class, in presentation order. Classes
/// the engine produces no results for yield an empty list.
pub fn result_variables(class: ElementClass) -> Vec<VariableDescriptor> {
    match class {
        // Symbols are the domain's standard notation: y flow depth, H head,
        // V volume, q lateral inflow, ΣQ summed inflow, Q discharge,
        // v velocity, y/D the partial-depth capacity ratio, i rainfall
        // intensity (rational method), f infiltration rate (Horton).
        ElementClass::Point => vec![
            var("depth", "Depth", "y", Some("depth"), RampHint::Sequential),
            var(
                "head",
                "Hydraulic head",
                "H",
                Some("elevation"),
                RampHint::Sequential,
            ),
            var(
                "volume",
                "Stored volume",
                "V",
                Some("volume"),
                RampHint::Sequential,
            ),
            // Both are signed: a lateral can be a loss, and a total is a
            // *net* — laterals plus arriving link flows minus leaving ones —
            // so a node that sheds more than it takes reads negative. A
            // sequential ramp hides that: the sign crossing becomes just
            // another shade, and water entering looks like water leaving.
            var(
                "lateralInflow",
                "Lateral inflow",
                "qL",
                Some("flow"),
                RampHint::Diverging,
            ),
            var(
                "totalInflow",
                "Total inflow",
                "ΣQ",
                Some("flow"),
                RampHint::Diverging,
            ),
            var(
                "flooding",
                "Flooding",
                "Qf",
                Some("flow"),
                RampHint::Sequential,
            ),
        ],
        ElementClass::Polyline => vec![
            var("flow", "Flow", "Q", Some("flow"), RampHint::Diverging),
            var("depth", "Depth", "y", Some("depth"), RampHint::Sequential),
            var(
                "velocity",
                "Velocity",
                "v",
                Some("velocity"),
                RampHint::Banded {
                    criterion: "velocity",
                },
            ),
            var(
                "capacity",
                "Capacity used",
                "y/D",
                Some("percent"),
                RampHint::Banded {
                    criterion: "capacity",
                },
            ),
        ],
        ElementClass::Region => vec![
            var(
                "rainfall",
                "Rainfall",
                "i",
                Some("rainfall"),
                RampHint::Sequential,
            ),
            var("runoff", "Runoff", "Q", Some("flow"), RampHint::Sequential),
            var(
                "infiltration",
                "Infiltration",
                "f",
                Some("infiltration"),
                RampHint::Sequential,
            ),
        ],
        ElementClass::Collection => Vec::new(),
    }
}

/// Result variables for the §15 overland surface, in presentation order.
///
/// Mesh cells are state, not §4 elements, so this is a sibling catalog of
/// [`result_variables`] rather than a class inside it: the same
/// engine-authored shape (§6), addressed by applications rendering the
/// §14.16 surface results. Values are SI, per that section.
pub fn surface_variables() -> Vec<VariableDescriptor> {
    // Symbols: y flow depth, η water surface elevation, |v| speed (the
    // §15.4.3 reconstructed velocity's magnitude).
    vec![
        var("depth", "Depth", "y", Some("depth"), RampHint::Sequential),
        var(
            "elevation",
            "Water surface",
            "η",
            Some("elevation"),
            RampHint::Sequential,
        ),
        var(
            "speed",
            "Speed",
            "|v|",
            Some("velocity"),
            RampHint::Sequential,
        ),
    ]
}

/// The §15 surface catalog published for one model (hydra-common §6.3):
/// [`surface_variables`] followed by one concentration series per
/// pollutant the model declares.
///
/// A pollutant's identity is the model's, not this engine's, so these
/// cannot live in the static catalog above. Each is composed with an id
/// of `pollutant:<id>`, which no fixed variable can collide with since
/// none carries a colon, and which stays stable while the pollutant
/// keeps its name. Renaming one retires its variable, which §6.3 makes
/// an absent variable rather than an error.
///
/// The order is the §14.16 record's own column order, so an application
/// reading that stream can address columns by catalog position.
pub fn surface_variables_for(net: &crate::model::Network) -> Vec<ModelVariable> {
    let mut out: Vec<ModelVariable> = surface_variables()
        .iter()
        .map(ModelVariable::from)
        .collect();
    out.extend(net.constituents.iter().map(pollutant_variable));
    out
}

/// The §6 result catalog published for one model (hydra-common §6.3):
/// [`result_variables`] for the class, followed by one concentration
/// series per pollutant the model declares.
///
/// Every class the engine reports results for carries concentrations —
/// a parcel's runoff, a vertex's water, a link's flow — so the same
/// extension applies to all three. A class the engine reports nothing
/// for gains nothing: there is no record for a concentration to sit in.
///
/// The variable is [`surface_variables_for`]'s, unchanged. One pollutant
/// seen on the mesh and in the pipe below it is one substance, and a
/// reader who met it under two names, two symbols or two units would have
/// to work out for themselves that they are the same thing.
///
/// The order is the fixed catalog in its own order, then the pollutants
/// in the order the model declares them.
pub fn result_variables_for(
    class: ElementClass,
    net: &crate::model::Network,
) -> Vec<ModelVariable> {
    let mut out: Vec<ModelVariable> = result_variables(class)
        .iter()
        .map(ModelVariable::from)
        .collect();
    if out.is_empty() {
        return out;
    }
    out.extend(net.constituents.iter().map(pollutant_variable));
    out
}

/// One pollutant's concentration series as a §6.1 variable.
///
/// The id is composed as `pollutant:<id>`, which cannot collide with a
/// fixed variable's since no fixed id carries a colon, and stays stable
/// while the pollutant keeps its name. Renaming one retires its variable,
/// which §6.3 makes an absent variable rather than an error.
fn pollutant_variable(c: &crate::model::Constituent) -> ModelVariable {
    ModelVariable {
        id: format!("pollutant:{}", c.id),
        label: c.id.clone(),
        // §6.1 caps a symbol at three characters. Many pollutants are
        // already that short and are known by exactly those letters; for
        // the rest, no symbol is the honest answer, and the contract has
        // the application derive its own fallback rather than receive a
        // truncation that names a different substance.
        symbol: (c.id.chars().count() <= 3).then(|| c.id.clone()),
        quantity: Some(
            match c.units {
                crate::model::ConcentrationUnits::MgPerL => "concentration",
                crate::model::ConcentrationUnits::UgPerL => "concentrationMicro",
                crate::model::ConcentrationUnits::CountPerL => "concentrationCount",
            }
            .to_string(),
        ),
        ramp: RampHint::Sequential,
    }
}

/// Standing properties of the §15 mesh itself, in presentation order.
///
/// Separate from [`surface_variables`] because these do not vary with
/// time and do not come from a run: the ground a mesh sits on is in the
/// model, and is there to be looked at before anything is simulated.
/// Keeping them apart also keeps that catalog's order meaning what it
/// means, which is the §14.16 record's own column order.
pub fn surface_properties() -> Vec<VariableDescriptor> {
    // z is the bed elevation the mesh was authored with (§15.2).
    vec![var(
        "ground",
        "Ground",
        "z",
        Some("elevation"),
        RampHint::Sequential,
    )]
}

fn var(
    id: &'static str,
    label: &'static str,
    symbol: &'static str,
    quantity: Option<&'static str>,
    ramp: RampHint,
) -> VariableDescriptor {
    VariableDescriptor {
        id,
        label,
        symbol: Some(symbol),
        quantity,
        ramp,
    }
}

#[cfg(test)]
mod tests {

    /// A new aquifer starts from the values the catalog declares, so
    /// those have to describe one that can exist (§4.1): each limit below
    /// is one the groundwater reservoir needs to hold.
    #[test]
    fn a_new_aquifer_starts_within_its_physical_range() {
        let schema = attribute_schema("aquifer");
        // A form opens a field at zero where nothing is declared.
        let opens_at = |key: &str| {
            let attr = schema.iter().find(|a| a.key == key).expect(key);
            match attr.kind {
                OptionKind::Number { default, .. } => default.unwrap_or(0.0),
                _ => panic!("{key} is not a number"),
            }
        };
        let (dry, moisture) = (opens_at("wiltingPoint"), opens_at("upperMoisture"));
        let porosity = opens_at("porosity");
        assert!(dry > 0.0 && porosity < 1.0);
        assert!(dry < opens_at("fieldCapacity") && opens_at("fieldCapacity") < porosity);
        assert!(dry <= moisture && moisture <= porosity);
        assert!(opens_at("conductivity") > 0.0);
        assert!(opens_at("conductivitySlope") >= 0.0);
        assert!(opens_at("tensionSlope") >= 0.0);
        assert!((0.0..=1.0).contains(&opens_at("upperEvapFrac")));
        assert!(opens_at("waterTableElev") >= opens_at("bottomElev"));
    }

    /// A reference names a kind, and a kind id that no catalog entry
    /// answers to is a completion list that can never be built (spec
    /// §4.5.1.1). Cheap to assert, and the only thing that catches a
    /// key renamed on one side of the pair.
    #[test]
    fn every_declared_reference_names_a_kind_that_exists() {
        let mut seen = 0;
        for kind in ELEMENT_KINDS {
            for a in attribute_schema(kind.id) {
                for target in &a.references {
                    assert!(
                        ELEMENT_KINDS.iter().any(|k| k.id == *target),
                        "{}.{} references '{target}', which is not a kind",
                        kind.id,
                        a.key
                    );
                    seen += 1;
                }
            }
        }
        assert!(seen > 0, "no attribute declares a reference");
    }

    /// The editing contract's one hard rule about the catalog
    /// (hydra-common §4.5.3): a kind that cannot be created has to say
    /// what a new one would need. A refusal with nothing behind it is a
    /// dead end, and the application shows this text rather than
    /// inventing its own.
    #[test]
    fn every_uncreatable_kind_says_what_is_missing() {
        for kind in ELEMENT_KINDS {
            if kind.creatable {
                assert!(
                    kind.not_creatable_because.is_none(),
                    "{} is creatable and still explains why it is not",
                    kind.id
                );
            } else {
                let why = kind
                    .not_creatable_because
                    .unwrap_or_else(|| panic!("{} refuses creation without a reason", kind.id));
                assert!(
                    why.len() > 20 && !why.ends_with('.'),
                    "{}: a reason is a clause the caller builds a sentence from, got {why:?}",
                    kind.id
                );
            }
        }
    }

    /// An attribute is marked editable here only if a cell can hold it.
    ///
    /// A number or free text — which since the tag and the outlet became
    /// writable includes text that names another element. Never a shape:
    /// a cross-section carries four geometry values behind one label, so
    /// an editor offering a field for it would refuse every use of it.
    ///
    /// This asserts the *shape* an editable attribute may have. That the
    /// write actually accepts each one is asserted where the write is,
    /// by reading every editable key back after setting it — neither
    /// test would catch what the other does.
    /// A group is a name on kinds already adjacent in the catalog, not
    /// an instruction to gather kinds that are not (§4.2.1) — so an
    /// application draws a heading wherever the group changes and never
    /// reorders. A group appearing twice would draw two headings with
    /// the same words, which reads as a duplicate rather than as two
    /// runs of one thing.
    /// A heading that repeats its only entry says nothing twice. "Rain
    /// gages" over Rain gages was a group of one named after its member,
    /// which reads as the rail stuttering rather than as a heading.
    ///
    /// Near-repeats are fine and deliberately not caught: "Catchments"
    /// over Subcatchments still says where the catchment side begins.
    #[test]
    fn no_heading_repeats_the_entry_beneath_it() {
        for kind in ELEMENT_KINDS {
            let Some(group) = kind.group else { continue };
            let alone = ELEMENT_KINDS
                .iter()
                .filter(|k| k.group == Some(group))
                .count()
                == 1;
            assert!(
                !(alone && group.eq_ignore_ascii_case(kind.label_plural)),
                "'{group}' is a heading over nothing but itself"
            );
        }
    }

    #[test]
    fn each_group_is_one_run_of_the_catalog() {
        let mut runs: Vec<&str> = Vec::new();
        for kind in ELEMENT_KINDS {
            let Some(group) = kind.group else { continue };
            if runs.last() != Some(&group) {
                assert!(
                    !runs.contains(&group),
                    "'{group}' is split across the catalog"
                );
                runs.push(group);
            }
        }
        assert!(runs.len() > 1, "no grouping to check");
    }

    /// No group spans the rule the rail draws between what is on the map
    /// and what is not. A heading with a horizontal line through it is
    /// two half-headings, and the reader cannot tell which one they are
    /// under.
    #[test]
    fn no_group_straddles_the_spatial_divide() {
        for kind in ELEMENT_KINDS {
            let Some(group) = kind.group else { continue };
            let spatial = kind.class != ElementClass::Collection;
            for other in ELEMENT_KINDS.iter().filter(|k| k.group == Some(group)) {
                assert_eq!(
                    other.class != ElementClass::Collection,
                    spatial,
                    "'{group}' holds both {} and {}",
                    kind.id,
                    other.id
                );
            }
        }
    }

    #[test]
    fn only_values_are_marked_editable() {
        for kind in ELEMENT_KINDS {
            for a in attribute_schema(kind.id) {
                if a.editable {
                    assert!(
                        matches!(
                            a.kind,
                            OptionKind::Number { .. }
                                | OptionKind::Integer { .. }
                                | OptionKind::Text { .. }
                                | OptionKind::Choice { .. }
                                | OptionKind::Boolean { .. }
                        ),
                        "{}.{} is editable but is not a value a cell can hold",
                        kind.id,
                        a.key
                    );
                }
            }
        }
    }
    /// The kinds placed on a map come first, and the ones that are not
    /// come last — with no interleaving.
    ///
    /// Applications lean on this. The drainage editor's rail draws one
    /// rule between the two groups rather than offering a second level of
    /// navigation, and it finds that rule by looking for the first
    /// collection: a spatial kind declared after the collections would put
    /// the rule in the middle of them, and the rail would read as though
    /// a curve belonged on the canvas.
    ///
    /// Ordering a catalog is this crate's business, so the guarantee is
    /// asserted here rather than assumed there.
    #[test]
    fn spatial_kinds_precede_the_collections() {
        use super::ElementClass;
        let first_collection = super::ELEMENT_KINDS
            .iter()
            .position(|k| k.class == ElementClass::Collection)
            .expect("the catalog declares collections");
        assert!(
            super::ELEMENT_KINDS[..first_collection]
                .iter()
                .all(|k| k.class != ElementClass::Collection),
            "a collection precedes the first one found"
        );
        assert!(
            super::ELEMENT_KINDS[first_collection..]
                .iter()
                .all(|k| k.class == ElementClass::Collection),
            "a kind placed on the map is declared after the collections, \
             which would put the editor rail's divider inside them"
        );
    }

    /// A signed quantity needs a ramp with a middle. Node inflows are net
    /// figures — a node can shed more than it takes — and link flow already
    /// says so; declaring the same physical quantity sequential at a node
    /// and diverging in a conduit told an application two different things
    /// about one measurement.
    #[test]
    fn signed_quantities_declare_a_diverging_ramp() {
        let hint = |class, id: &str| {
            result_variables(class)
                .into_iter()
                .find(|v| v.id == id)
                .unwrap()
                .ramp
        };
        for id in ["lateralInflow", "totalInflow"] {
            assert!(
                matches!(hint(ElementClass::Point, id), RampHint::Diverging),
                "{id} is signed and must diverge"
            );
        }
        assert!(matches!(
            hint(ElementClass::Polyline, "flow"),
            RampHint::Diverging
        ));

        // Quantities that cannot go negative keep a one-way ramp.
        for id in ["depth", "volume", "flooding"] {
            assert!(
                matches!(hint(ElementClass::Point, id), RampHint::Sequential),
                "{id} is unsigned"
            );
        }
    }

    /// Every declared kind must be listable, collections included.
    ///
    /// A kind with no attribute schema has no columns, so an application
    /// building a table from the catalog gets an entry that opens onto
    /// nothing — which is why the drainage editor hid its five collection
    /// kinds outright rather than show five empty tables.
    #[test]
    fn every_kind_has_attributes_to_show() {
        for kind in ELEMENT_KINDS {
            assert!(
                !attribute_schema(kind.id).is_empty(),
                "{} declares no attribute schema, so nothing can list it",
                kind.id
            );
        }
    }

    /// Role is the engine's judgement, not a lookup, so it is pinned here.
    /// An application draws an unsimulated model from these alone, and a
    /// kind silently sliding from boundary to conveyance would change what
    /// a reader sees without changing anything they can point at.
    #[test]
    fn every_kind_declares_the_role_it_plays() {
        use ElementRole::*;
        let role = |id: &str| ELEMENT_KINDS.iter().find(|k| k.id == id).unwrap().role;

        // Where flow enters or leaves the routed network.
        assert_eq!(role("outfall"), Some(Boundary));
        assert_eq!(role("storage"), Some(Boundary));
        // Runoff is where water enters the network from outside it.
        assert_eq!(role("subcatchment"), Some(Boundary));

        // Structures act on the flow; a divider splits it, so it acts too.
        for id in ["pump", "orifice", "weir", "outlet", "divider"] {
            assert_eq!(role(id), Some(Control), "{id}");
        }

        assert_eq!(role("junction"), Some(Conveyance));
        assert_eq!(role("conduit"), Some(Conveyance));

        // A gage is located but conveys nothing, and a collection is not in
        // the flow network at all.
        assert_eq!(role("raingage"), None);
        for k in ELEMENT_KINDS
            .iter()
            .filter(|k| k.class == ElementClass::Collection)
        {
            assert_eq!(k.role, None, "{}", k.id);
        }
    }

    use super::*;
    use std::collections::HashSet;

    #[test]
    fn kind_ids_are_unique_and_badged() {
        let mut seen = HashSet::new();
        for k in ELEMENT_KINDS {
            assert!(seen.insert(k.id), "duplicate kind id {}", k.id);
            assert!(!k.badge.is_empty() && k.badge.len() <= 2);
        }
    }

    #[test]
    fn the_subcatchment_is_a_region_discharging_results() {
        let sub = ELEMENT_KINDS
            .iter()
            .find(|k| k.id == "subcatchment")
            .unwrap();
        assert_eq!(sub.class, ElementClass::Region);
        assert!(!result_variables(ElementClass::Region).is_empty());
    }

    #[test]
    fn every_referenced_quantity_is_in_the_catalog() {
        let keys: HashSet<&str> = QUANTITIES.iter().map(|q| q.key).collect();
        for kind in ELEMENT_KINDS {
            for a in attribute_schema(kind.id) {
                if let Some(q) = &a.quantity {
                    assert!(keys.contains(q.as_str()), "{}.{}: {q}", kind.id, a.key);
                }
            }
        }
        for class in [
            ElementClass::Point,
            ElementClass::Polyline,
            ElementClass::Region,
            ElementClass::Collection,
        ] {
            for v in result_variables(class) {
                if let Some(q) = v.quantity {
                    assert!(keys.contains(q), "variable {}: {q}", v.id);
                }
            }
        }
        for v in surface_variables().iter().chain(&surface_properties()) {
            if let Some(q) = v.quantity {
                assert!(keys.contains(q), "surface variable {}: {q}", v.id);
            }
        }
    }

    /// The surface catalog is a sibling of the element catalogs: its ids
    /// are unique within it, and every variable carries a quantity — the
    /// canvas has no dimensionless surface rendering.
    /// A mesh property is not a result: the two catalogs stay apart so
    /// the results catalog's order keeps meaning the §14.16 record's own
    /// column order, and so a static property is never asked of an
    /// instant.
    #[test]
    fn mesh_properties_are_not_result_variables() {
        let results: HashSet<&str> = surface_variables().iter().map(|v| v.id).collect();
        for p in surface_properties() {
            assert!(
                !results.contains(p.id),
                "{} is published as both a property and a result",
                p.id
            );
            assert!(p.quantity.is_some(), "{} carries no quantity", p.id);
        }
        assert!(surface_properties().iter().any(|v| v.id == "ground"));
    }

    /// hydra-common §6.3: the per-model surface catalog is the fixed one
    /// followed by one series per declared pollutant, each carrying the
    /// quantity its own declared units name. The order is the §14.16
    /// record's column order, so an application addresses columns by
    /// catalog position and a reordering here would recolour the map.
    #[test]
    fn the_per_model_surface_catalog_adds_one_series_per_pollutant() {
        use crate::model::{ConcentrationUnits, Constituent};
        let constituent = |id: &str, units| Constituent {
            id: id.to_string(),
            units,
            c_rain: 0.0,
            c_groundwater: 0.0,
            c_rdii: 0.0,
            decay: 0.0,
            snow_only: false,
            co_constituent: None,
            co_fraction: 0.0,
            c_dwf: 0.0,
            c_init: 0.0,
        };
        let mut net = crate::model::Network::default();
        // A model with no pollutants publishes exactly the fixed catalog.
        let fixed: Vec<String> = surface_variables()
            .iter()
            .map(|v| v.id.to_string())
            .collect();
        let bare: Vec<String> = surface_variables_for(&net)
            .into_iter()
            .map(|v| v.id)
            .collect();
        assert_eq!(bare, fixed);

        net.constituents = vec![
            constituent("TSS", ConcentrationUnits::MgPerL),
            constituent("Lead", ConcentrationUnits::UgPerL),
            constituent("Coliform", ConcentrationUnits::CountPerL),
        ];
        let vars = surface_variables_for(&net);
        assert_eq!(vars.len(), fixed.len() + 3);
        let ids: Vec<&str> = vars.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(&ids[..fixed.len()], &fixed[..], "the fixed catalog leads");
        assert_eq!(
            &ids[fixed.len()..],
            &["pollutant:TSS", "pollutant:Lead", "pollutant:Coliform"],
            "one series per pollutant, in the model's own order"
        );

        // Each carries the unit its pollutant declared, never one unit
        // standing for all three.
        let quantity = |id: &str| {
            vars.iter()
                .find(|v| v.id == id)
                .and_then(|v| v.quantity.clone())
                .expect("a concentration series is dimensioned")
        };
        assert_eq!(quantity("pollutant:TSS"), "concentration");
        assert_eq!(quantity("pollutant:Lead"), "concentrationMicro");
        assert_eq!(quantity("pollutant:Coliform"), "concentrationCount");

        // §6.1 caps a symbol at three characters; a longer pollutant
        // publishes none rather than a truncation naming something else.
        let symbol = |id: &str| {
            vars.iter()
                .find(|v| v.id == id)
                .and_then(|v| v.symbol.clone())
        };
        assert_eq!(symbol("pollutant:TSS").as_deref(), Some("TSS"));
        assert_eq!(symbol("pollutant:Lead"), None);

        // Every quantity named must exist, or the legend renders a
        // concentration with no unit at all.
        for v in &vars {
            let key = v.quantity.as_deref().expect("dimensioned");
            assert!(
                QUANTITIES.iter().any(|q| q.key == key),
                "{} names quantity '{key}', which the catalog lacks",
                v.id
            );
        }

        // Ids stay unique, and a pollutant cannot shadow a fixed variable
        // however it is named.
        let mut seen = HashSet::new();
        for v in &vars {
            assert!(seen.insert(v.id.clone()), "duplicate variable {}", v.id);
        }
        net.constituents = vec![constituent("depth", ConcentrationUnits::MgPerL)];
        let ids: Vec<String> = surface_variables_for(&net)
            .into_iter()
            .map(|v| v.id)
            .collect();
        assert_eq!(ids.iter().filter(|i| *i == "depth").count(), 1);
        assert!(ids.contains(&"pollutant:depth".to_string()));
    }

    /// hydra-common §6.3 on the network's own classes: every class the
    /// engine reports results for gains the same concentration series,
    /// and a class it reports nothing for gains none — a subcatchment,
    /// a vertex and a link all carry pollutants, a curve has no record
    /// for one to sit in.
    #[test]
    fn the_per_model_result_catalog_adds_one_series_per_pollutant() {
        use crate::model::{ConcentrationUnits, Constituent};
        let constituent = |id: &str, units| Constituent {
            id: id.to_string(),
            units,
            c_rain: 0.0,
            c_groundwater: 0.0,
            c_rdii: 0.0,
            decay: 0.0,
            snow_only: false,
            co_constituent: None,
            co_fraction: 0.0,
            c_dwf: 0.0,
            c_init: 0.0,
        };
        let mut net = crate::model::Network {
            constituents: vec![
                constituent("TSS", ConcentrationUnits::MgPerL),
                constituent("Lead", ConcentrationUnits::UgPerL),
            ],
            ..Default::default()
        };

        for class in [
            ElementClass::Point,
            ElementClass::Polyline,
            ElementClass::Region,
        ] {
            let fixed: Vec<String> = result_variables(class)
                .iter()
                .map(|v| v.id.to_string())
                .collect();
            let vars = result_variables_for(class, &net);
            let ids: Vec<&str> = vars.iter().map(|v| v.id.as_str()).collect();
            assert_eq!(
                &ids[..fixed.len()],
                &fixed[..],
                "{class:?}: the fixed catalog leads, in its own order"
            );
            assert_eq!(
                &ids[fixed.len()..],
                &["pollutant:TSS", "pollutant:Lead"],
                "{class:?}: one series per pollutant, in the model's own order"
            );
            // The same substance reads the same wherever it is met: the
            // mesh's catalog and the pipe's must not diverge.
            let surface = surface_variables_for(&net);
            for id in ["pollutant:TSS", "pollutant:Lead"] {
                let here = vars.iter().find(|v| v.id == id).expect("declared");
                let there = surface.iter().find(|v| v.id == id).expect("declared");
                assert_eq!(here, there, "{class:?}: {id} differs from the mesh's");
            }
        }

        // A class with no results gains no pollutants: a collection has
        // no record for a concentration to sit in, and offering one
        // would promise a series nothing can serve.
        assert!(result_variables_for(ElementClass::Collection, &net).is_empty());

        // A model declaring nothing publishes exactly the fixed catalog.
        net.constituents.clear();
        let bare: Vec<String> = result_variables_for(ElementClass::Point, &net)
            .into_iter()
            .map(|v| v.id)
            .collect();
        let fixed: Vec<String> = result_variables(ElementClass::Point)
            .iter()
            .map(|v| v.id.to_string())
            .collect();
        assert_eq!(bare, fixed);
    }

    #[test]
    fn surface_variables_are_unique_and_dimensioned() {
        let vars = surface_variables();
        let mut seen = HashSet::new();
        for v in &vars {
            assert!(seen.insert(v.id), "duplicate surface variable {}", v.id);
            assert!(v.quantity.is_some(), "{} carries no quantity", v.id);
        }
        assert!(vars.iter().any(|v| v.id == "depth"));
    }

    /// A storage unit's area is held in m² and served as it is held. Under
    /// the catchment "area" (hectares) the same number reads ten thousand
    /// times too large.
    #[test]
    fn a_storage_area_is_in_square_metres_and_a_catchment_area_in_hectares() {
        let label = |kind: &str, key: &str| {
            let a = attribute_schema(kind)
                .into_iter()
                .find(|a| a.key == key)
                .expect("attribute");
            let q = a.quantity.expect("quantity");
            QUANTITIES
                .iter()
                .find(|d| d.key == q.as_str())
                .map(|d| (d.si_label, d.us_label))
                .expect("descriptor")
        };
        assert_eq!(label("storage", "surfaceArea"), ("m²", "ft²"));
        assert_eq!(label("subcatchment", "area"), ("ha", "ac"));

        let q = QUANTITIES.iter().find(|q| q.key == "surfaceArea").unwrap();
        // A large pond still reads right at the one decimal ft² shows.
        assert!((q.si_to_us(100_000.0 * 0.3048 * 0.3048) - 100_000.0).abs() < 0.05);
    }

    #[test]
    fn temperature_conversion_is_affine() {
        let t = QUANTITIES.iter().find(|q| q.key == "temperature").unwrap();
        assert_eq!(t.si_to_us(0.0), 32.0);
        assert_eq!(t.si_to_us(100.0), 212.0);
    }
}
