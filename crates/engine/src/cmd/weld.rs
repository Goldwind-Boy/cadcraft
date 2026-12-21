//! Weld symbols per GB/T 324《焊缝符号表示法》. A symbol is plain entities on its own layer
//! so it round-trips through the DXF loop without a dedicated entity kind: a leader with an
//! arrowhead to the weld, a horizontal datum line (solid; a dashed second line marks the
//! other/non-arrow side), the basic weld symbol above or below the line, an optional size note,
//! an optional tail and an optional around-weld circle at the leader/datum junction.
//!
//! Placement is two-point: `attach` is the point the arrow points at (the weld), `base` is the
//! left end of the datum line. `otherSide` puts the symbol on the dashed (non-arrow) side.

use cadcraft_doc::{Common, EntityKind, Handle, HAlign, Leader, Lineweight, Solid, Space, Text, VAlign};
use cadcraft_geom::{PolyVertex, Vec2};
use serde_json::{Value, json};

use super::helpers::{arc, circle, line, lwpoly, v3};
use super::{CommandSpec, bad, bool_or, f64_or, point_req, str_param};
use crate::{Accept, Input, Interactive, Prompt, Result, Session, Step};

/// Layer holding weld symbols.
const WELD_LAYER: &str = "WELD";
/// Symbol height (mm), matching the annotation text height.
const SYM_H: f64 = 3.5;
/// Symbol width (mm).
const SYM_W: f64 = 4.0;
/// Gap from the datum-line left end to the symbol.
const GAP: f64 = 2.0;
/// Default datum-line length (mm); extended when a tail note is present.
const BASE_LEN: f64 = 18.0;
/// Fine line weight (0.18 mm) for leader, datum line and symbol.
const FINE_LW: Lineweight = Lineweight::Mm100(18);
/// Symbol colour: green (ACI 3), matching the other annotation text.
const WELD_COLOR: cadcraft_color::Color = cadcraft_color::Color::Index(3);

/// Basic weld symbol kinds (GB/T 324 table 1, common engineering subset).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeldKind {
    /// Fillet weld — right triangle.
    Fillet,
    /// Square (I-groove) weld — two parallel lines.
    Square,
    /// V-groove weld.
    V,
    /// Single-V groove weld.
    SingleV,
    /// V-groove with root face (Y).
    BevelV,
    /// U-groove weld.
    U,
    /// Backing / seal weld — short closing arc.
    Seal,
    /// Plug or slot weld — rectangle.
    Plug,
    /// Spot weld — circle.
    Spot,
    /// Seam weld — circle with a diameter line.
    Seam,
    /// Single-V groove with root face.
    BevelSingleV,
    /// J-groove with root face.
    J,
    /// Edge weld — three parallel lines.
    Edge,
    /// Flanged weld — upward arch.
    Flange,
    /// Surfacing weld — wavy line.
    Surfacing,
    /// Double-V weld (X): a V on each side of the datum line.
    DoubleV,
    /// Double single-V weld (K).
    DoubleSingleV,
    /// Double bevel-V weld (X with root face).
    DoubleBevelV,
    /// Double bevel single-V weld (K with root face).
    DoubleBevelSingleV,
    /// Double-U weld.
    DoubleU,
}

impl WeldKind {
    /// The basic symbol this combined (double-sided) kind is built from.
    fn base(&self) -> WeldKind {
        match self {
            WeldKind::DoubleV => WeldKind::V,
            WeldKind::DoubleSingleV => WeldKind::SingleV,
            WeldKind::DoubleBevelV => WeldKind::BevelV,
            WeldKind::DoubleBevelSingleV => WeldKind::BevelSingleV,
            WeldKind::DoubleU => WeldKind::U,
            other => *other,
        }
    }

    /// A combined symbol carries a basic symbol on both sides of the datum line.
    fn is_double(&self) -> bool {
        matches!(
            self,
            WeldKind::DoubleV
                | WeldKind::DoubleSingleV
                | WeldKind::DoubleBevelV
                | WeldKind::DoubleBevelSingleV
                | WeldKind::DoubleU
        )
    }
}

impl WeldKind {
    /// Parse a keyword or English kind name, case-insensitive.
    pub fn parse(s: &str) -> Option<WeldKind> {
        let k = s.trim().to_ascii_lowercase();
        Some(match k.as_str() {
            "fillet" | "角焊缝" | "角焊" => WeldKind::Fillet,
            "i" | "square" | "igroove" | "i形" | "i形焊缝" => WeldKind::Square,
            "v" | "vgroove" | "v形" | "v形焊缝" => WeldKind::V,
            "singlev" | "single_v" | "single" | "单边v" | "单边v形" => WeldKind::SingleV,
            "bevelv" | "bevel_v" | "bevel" | "y" | "带钝边v" => WeldKind::BevelV,
            "u" | "ugroove" | "u形" | "带钝边u" => WeldKind::U,
            "seal" | "封底" | "封底焊缝" => WeldKind::Seal,
            "plug" | "slot" | "塞焊" | "槽焊" | "塞槽" => WeldKind::Plug,
            "spot" | "点焊" | "点焊缝" => WeldKind::Spot,
            "seam" | "缝焊" | "缝焊缝" => WeldKind::Seam,
            "bevelsinglev" | "bevel_single_v" | "singlevbevel" | "带钝边单边v" => WeldKind::BevelSingleV,
            "j" | "jgroove" | "j形" | "带钝边j" => WeldKind::J,
            "edge" | "edgeweld" | "端焊缝" | "端焊" => WeldKind::Edge,
            "flange" | "flanged" | "卷边" | "卷边焊缝" => WeldKind::Flange,
            "surfacing" | "surfacingweld" | "堆焊" | "堆焊缝" => WeldKind::Surfacing,
            "x" | "doublev" | "double_v" | "双面v" | "x形" | "x焊缝" => WeldKind::DoubleV,
            "k" | "doublesinglev" | "double_single_v" | "双面单边v" | "k形" | "k焊缝" => WeldKind::DoubleSingleV,
            "doublebevelv" | "double_bevel_v" | "带钝边双面v" => WeldKind::DoubleBevelV,
            "doublebevelsinglev" | "double_bevel_single_v" | "带钝边双面单边v" => WeldKind::DoubleBevelSingleV,
            "doubleu" | "double_u" | "双面u" | "双面u形" => WeldKind::DoubleU,
            _ => return None,
        })
    }

    /// Command-line keyword for the interactive chooser.
    fn keyword(self) -> &'static str {
        match self {
            WeldKind::Fillet => "Fillet",
            WeldKind::Square => "Square",
            WeldKind::V => "V",
            WeldKind::SingleV => "SingleV",
            WeldKind::BevelV => "BevelV",
            WeldKind::U => "U",
            WeldKind::Seal => "Seal",
            WeldKind::Plug => "Plug",
            WeldKind::Spot => "Spot",
            WeldKind::Seam => "Seam",
            WeldKind::BevelSingleV => "BevelSingleV",
            WeldKind::J => "J",
            WeldKind::Edge => "Edge",
            WeldKind::Flange => "Flange",
            WeldKind::Surfacing => "Surfacing",
            WeldKind::DoubleV => "X",
            WeldKind::DoubleSingleV => "K",
            WeldKind::DoubleBevelV => "BevelX",
            WeldKind::DoubleBevelSingleV => "BevelK",
            WeldKind::DoubleU => "DoubleU",
        }
    }

    /// English menu label.
    pub fn label(self) -> &'static str {
        match self {
            WeldKind::Fillet => "Fillet Weld",
            WeldKind::Square => "Square Groove Weld",
            WeldKind::V => "V Groove Weld",
            WeldKind::SingleV => "Single V Weld",
            WeldKind::BevelV => "Bevel V Weld",
            WeldKind::U => "U Groove Weld",
            WeldKind::Seal => "Seal Weld",
            WeldKind::Plug => "Plug / Slot Weld",
            WeldKind::Spot => "Spot Weld",
            WeldKind::Seam => "Seam Weld",
            WeldKind::BevelSingleV => "Bevel Single V Weld",
            WeldKind::J => "J Groove Weld",
            WeldKind::Edge => "Edge Weld",
            WeldKind::Flange => "Flanged Weld",
            WeldKind::Surfacing => "Surfacing Weld",
            WeldKind::DoubleV => "Double V Weld (X)",
            WeldKind::DoubleSingleV => "Double Single V Weld (K)",
            WeldKind::DoubleBevelV => "Double Bevel V Weld",
            WeldKind::DoubleBevelSingleV => "Double Bevel Single V Weld",
            WeldKind::DoubleU => "Double U Weld",
        }
    }
}

/// Weld-face contour mark (GB/T 324 table 3, items 1–4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Contour {
    /// Flat face — a straight line across the weld face.
    Flat,
    /// Concave face — a shallow arc dipping toward the datum line.
    Concave,
    /// Convex face — a shallow arc bulging away from the datum line.
    Convex,
    /// Smooth transition at the weld toe.
    Smooth,
}

impl Contour {
    fn parse(s: &str) -> Option<Contour> {
        match s.trim().to_ascii_lowercase().as_str() {
            "flat" | "plane" | "平面" => Some(Contour::Flat),
            "concave" | "凹面" => Some(Contour::Concave),
            "convex" | "凸面" => Some(Contour::Convex),
            "smooth" | "smooth_transition" | "圆滑" | "圆滑过渡" => Some(Contour::Smooth),
            _ => None,
        }
    }

    fn keyword(self) -> &'static str {
        match self {
            Contour::Flat => "Flat",
            Contour::Concave => "Concave",
            Contour::Convex => "Convex",
            Contour::Smooth => "Smooth",
        }
    }
}

/// Backing mark (GB/T 324 table 3, items 5–6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backing {
    /// Filled rectangle — the backing stays in place.
    Permanent,
    /// Open rectangle — the backing is removed after welding.
    Temporary,
}

impl Backing {
    fn parse(s: &str) -> Option<Backing> {
        match s.trim().to_ascii_lowercase().as_str() {
            "permanent" | "perm" | "永久" | "永久衬垫" => Some(Backing::Permanent),
            "temporary" | "temp" | "临时" | "临时衬垫" => Some(Backing::Temporary),
            _ => None,
        }
    }

    fn keyword(self) -> &'static str {
        match self {
            Backing::Permanent => "Permanent",
            Backing::Temporary => "Temporary",
        }
    }
}

/// Arc running through `a` and `b`, bulging by `sag` toward the unit vector `dir`.
fn bulge_arc(a: Vec2, b: Vec2, sag: f64, dir: Vec2) -> cadcraft_geom::Arc {
    let chord = (b - a).len();
    let r = chord * chord / (8.0 * sag) + sag / 2.0;
    let mid = (a + b) * 0.5;
    let center = mid - dir * (r - sag);
    let ang = |p: Vec2| {
        let v = p - center;
        v.y.atan2(v.x)
    };
    let (s1, s2) = (ang(a), ang(b));
    let fwd = (s2 - s1).rem_euclid(std::f64::consts::TAU);
    if fwd <= std::f64::consts::PI {
        cadcraft_geom::Arc::new(center, r, s1, s2)
    } else {
        cadcraft_geom::Arc::new(center, r, s2, s1)
    }
}

/// A left-aligned note placed at `pos` with the symbol's text height.
fn note_text(s: &Session, pos: Vec2, value: &str, h: f64) -> EntityKind {
    EntityKind::Text(Text {
        insert: v3(pos),
        align_pt: Some(v3(pos)),
        height: h,
        value: value.trim().to_string(),
        rotation: 0.0,
        width_factor: 1.0,
        oblique: 0.0,
        style: s.doc().map(|d| d.header.str("TEXTSTYLE", "Standard")).unwrap_or_else(|_| "Standard".into()),
        halign: HAlign::Left,
        valign: VAlign::Middle,
        backwards: false,
        upside_down: false,
    })
}

fn common(linetype: &str) -> Common {
    Common { layer: WELD_LAYER.into(), color: WELD_COLOR, linetype: linetype.into(), lineweight: FINE_LW, ..Common::default() }
}

fn add(s: &mut Session, space: &Space, linetype: &str, kind: EntityKind) -> Result<Handle> {
    Ok(s.doc_mut()?.add(space, common(linetype), kind)?)
}

/// Build the basic weld symbol around `cx`, sitting on the datum line at `y0`. `side` is +1 for
/// the arrow side (above the line), -1 for the non-arrow side (below).
fn symbol_entities(kind: WeldKind, cx: f64, y0: f64, side: f64, h: f64) -> Vec<EntityKind> {
    let w = SYM_W;
    let half = w / 2.0;
    let dy = |t: f64| y0 + side * t;
    let mut out = Vec::new();
    // Combined symbols (GB/T 324 table 2) stack the basic symbol on both sides of the datum line.
    if kind.is_double() {
        let base = kind.base();
        out.extend(symbol_entities(base, cx, y0, 1.0, h));
        out.extend(symbol_entities(base, cx, y0, -1.0, h));
        return out;
    }
    match kind {
        WeldKind::Square => {
            out.push(line(Vec2::new(cx - half, y0), Vec2::new(cx - half, dy(h))));
            out.push(line(Vec2::new(cx + half, y0), Vec2::new(cx + half, dy(h))));
        }
        WeldKind::V => {
            out.push(line(Vec2::new(cx, y0), Vec2::new(cx - half, dy(h))));
            out.push(line(Vec2::new(cx, y0), Vec2::new(cx + half, dy(h))));
        }
        WeldKind::SingleV => {
            out.push(line(Vec2::new(cx - half, y0), Vec2::new(cx - half, dy(h))));
            out.push(line(Vec2::new(cx - half, dy(h)), Vec2::new(cx + half, y0)));
        }
        WeldKind::BevelV => {
            let p = 0.3 * h; // root face height
            out.push(line(Vec2::new(cx - half, dy(p)), Vec2::new(cx + half, dy(p))));
            out.push(line(Vec2::new(cx, dy(p)), Vec2::new(cx - half, dy(h))));
            out.push(line(Vec2::new(cx, dy(p)), Vec2::new(cx + half, dy(h))));
        }
        WeldKind::U => {
            let cy = dy(half);
            let a = cadcraft_geom::Arc::new(
                Vec2::new(cx, cy),
                half,
                if side > 0.0 { std::f64::consts::PI } else { 0.0 },
                if side > 0.0 { std::f64::consts::TAU } else { std::f64::consts::PI },
            );
            out.push(arc(&a));
            out.push(line(Vec2::new(cx - half, cy), Vec2::new(cx - half, dy(h))));
            out.push(line(Vec2::new(cx + half, cy), Vec2::new(cx + half, dy(h))));
        }
        WeldKind::Seal => {
            let cy = dy(half);
            let a = cadcraft_geom::Arc::new(
                Vec2::new(cx, cy),
                half,
                if side > 0.0 { std::f64::consts::PI } else { 0.0 },
                if side > 0.0 { std::f64::consts::TAU } else { std::f64::consts::PI },
            );
            out.push(arc(&a));
        }
        WeldKind::Fillet => {
            let pts = [
                Vec2::new(cx - half, y0),
                Vec2::new(cx - half, dy(h)),
                Vec2::new(cx + half, y0),
            ];
            out.push(lwpoly(pts.iter().map(|p| PolyVertex::new(*p)).collect(), true));
        }
        WeldKind::Plug => {
            let pts = [
                Vec2::new(cx - half, y0),
                Vec2::new(cx + half, y0),
                Vec2::new(cx + half, dy(h)),
                Vec2::new(cx - half, dy(h)),
            ];
            out.push(lwpoly(pts.iter().map(|p| PolyVertex::new(*p)).collect(), true));
        }
        WeldKind::Spot => {
            out.push(circle(Vec2::new(cx, dy(h / 2.0)), h / 2.0));
        }
        WeldKind::Seam => {
            let c = Vec2::new(cx, dy(h / 2.0));
            out.push(circle(c, h / 2.0));
            out.push(line(Vec2::new(c.x - h / 2.0, c.y), Vec2::new(c.x + h / 2.0, c.y)));
        }
        WeldKind::BevelSingleV => {
            let p = 0.3 * h; // root face height
            out.push(line(Vec2::new(cx - half, y0), Vec2::new(cx - half, dy(h))));
            out.push(line(Vec2::new(cx - half, dy(p)), Vec2::new(cx, dy(p))));
            out.push(line(Vec2::new(cx, dy(p)), Vec2::new(cx + half, dy(h))));
        }
        WeldKind::J => {
            let cy = dy(half);
            let a = cadcraft_geom::Arc::new(
                Vec2::new(cx, cy),
                half,
                if side > 0.0 { std::f64::consts::PI } else { 0.0 },
                if side > 0.0 { std::f64::consts::TAU } else { std::f64::consts::PI },
            );
            out.push(arc(&a));
            out.push(line(Vec2::new(cx - half, cy), Vec2::new(cx - half, dy(h))));
        }
        WeldKind::Edge => {
            for x in [cx - half, cx, cx + half] {
                out.push(line(Vec2::new(x, y0), Vec2::new(x, dy(h))));
            }
        }
        WeldKind::Flange => {
            let a = cadcraft_geom::Arc::new(
                Vec2::new(cx, y0),
                half,
                if side > 0.0 { 0.0 } else { std::f64::consts::PI },
                if side > 0.0 { std::f64::consts::PI } else { std::f64::consts::TAU },
            );
            out.push(arc(&a));
        }
        WeldKind::Surfacing => {
            let xs = [cx - half, cx - half / 2.0, cx, cx + half / 2.0, cx + half];
            let ys = [dy(0.3 * h), dy(0.7 * h), dy(0.3 * h), dy(0.7 * h), dy(0.3 * h)];
            let pts: Vec<Vec2> = xs.iter().zip(ys.iter()).map(|(x, y)| Vec2::new(*x, *y)).collect();
            out.push(lwpoly(pts.iter().map(|p| PolyVertex::new(*p)).collect(), false));
        }
        // Combined kinds are expanded on both sides before this match.
        WeldKind::DoubleV
        | WeldKind::DoubleSingleV
        | WeldKind::DoubleBevelV
        | WeldKind::DoubleBevelSingleV
        | WeldKind::DoubleU => {}
    }
    out
}

/// Draw one weld symbol and return its handles.
fn draw_weld_at(
    s: &mut Session,
    kind: WeldKind,
    attach: Vec2,
    base: Vec2,
    text: Option<&str>,
    text2: Option<&str>,
    tail: Option<&str>,
    other_side: bool,
    around: bool,
    three_side: bool,
    field: bool,
    contour: Option<Contour>,
    backing: Option<Backing>,
    h: f64,
) -> Result<Value> {
    if h <= 0.0 {
        return Err(bad("weld", "height must be positive"));
    }
    let side = if other_side { -1.0 } else { 1.0 };
    let space = s.space();
    let _ = s.doc_mut().map(|d| d.ensure_layer(WELD_LAYER));

    let p0 = base;
    let tail_note = tail.is_some_and(|t| !t.trim().is_empty());
    let base_len = BASE_LEN + if tail_note { 6.0 } else { 0.0 };
    let p1 = Vec2::new(p0.x + base_len, p0.y);

    // Leader with an arrowhead, from the weld point to the datum-line left end.
    let style = s.doc().map(|d| d.header.str("DIMSTYLE", "Standard")).unwrap_or_else(|_| "Standard".into());
    let leader = Leader { vertices: vec![v3(attach), v3(p0)], arrow: true, spline: false, style, overrides: Default::default() };
    let leader_h = add(s, &space, "ByLayer", EntityKind::Leader(leader))?;

    // Solid datum line. A dashed second line marks the non-arrow (other) side; a combined symbol
    // already fills both sides, so it needs no dashed line (GB/T 324 5.3).
    let _solid = add(s, &space, "ByLayer", line(p0, p1))?;
    if other_side && !kind.is_double() {
        let dash = Vec2::new(0.0, -1.0);
        let _ = add(s, &space, "DASHED", line(p0 + dash, p1 + dash))?;
    }

    // Basic symbol centred a gap from the left end, on the chosen side of the datum line.
    let cx = p0.x + GAP + SYM_W / 2.0;
    let mut handles = Vec::new();
    for ent in symbol_entities(kind, cx, p0.y, side, h) {
        handles.push(add(s, &space, "ByLayer", ent)?);
    }

    // Size note beside the symbol, on the same side. A combined symbol takes a second note for the
    // lower row.
    let mut text_h: Option<Handle> = None;
    if let Some(t) = text.filter(|t| !t.trim().is_empty()) {
        let pos = Vec2::new(cx + SYM_W / 2.0 + 1.0, p0.y + side * h / 2.0);
        text_h = Some(add(s, &space, "ByLayer", note_text(s, pos, t, h))?);
    }
    let mut text2_h: Option<Handle> = None;
    if let Some(t) = text2.filter(|t| !t.trim().is_empty()) {
        let pos = Vec2::new(cx + SYM_W / 2.0 + 1.0, p0.y - side * h / 2.0);
        text2_h = Some(add(s, &space, "ByLayer", note_text(s, pos, t, h))?);
    }

    // Weld-face contour mark (GB/T 324 table 3, items 1–4), drawn across the symbol's top.
    let mut contour_h: Vec<Handle> = Vec::new();
    if let Some(c) = contour {
        let y_top = p0.y + side * h;
        let mw = 0.75 * h;
        let a = Vec2::new(cx - mw, y_top);
        let b = Vec2::new(cx + mw, y_top);
        let upwards = Vec2::new(0.0, side);
        let ents: Vec<EntityKind> = match c {
            Contour::Flat => vec![line(a, b)],
            Contour::Concave => vec![arc(&bulge_arc(a, b, 0.45 * h, -upwards))],
            Contour::Convex => vec![arc(&bulge_arc(a, b, 0.45 * h, upwards))],
            Contour::Smooth => {
                // A small quarter hook at the left top corner, curving away from the weld toe.
                let r = 0.5 * h;
                let center = Vec2::new(a.x - r, y_top);
                let hook = if side > 0.0 {
                    cadcraft_geom::Arc::new(center, r, 0.0, std::f64::consts::FRAC_PI_2)
                } else {
                    cadcraft_geom::Arc::new(center, r, std::f64::consts::PI + std::f64::consts::FRAC_PI_2, 0.0)
                };
                vec![arc(&hook)]
            }
        };
        for e in ents {
            contour_h.push(add(s, &space, "ByLayer", e)?);
        }
    }

    // Backing mark (GB/T 324 table 3, items 5–6): a filled rectangle for permanent backing, an open
    // one for temporary backing, placed on the far side of the datum line under the symbol.
    let mut backing_h: Option<Handle> = None;
    if let Some(bk) = backing {
        let top = p0.y - side * 0.5 * h;
        let bot = p0.y - side * 1.2 * h;
        let mw = 0.75 * h;
        let corners = [
            Vec2::new(cx - mw, top),
            Vec2::new(cx + mw, top),
            Vec2::new(cx + mw, bot),
            Vec2::new(cx - mw, bot),
        ];
        match bk {
            Backing::Permanent => {
                let quad = EntityKind::Solid(Solid { corners: [v3(corners[0]), v3(corners[1]), v3(corners[2]), v3(corners[3])] });
                backing_h = Some(add(s, &space, "ByLayer", quad)?);
            }
            Backing::Temporary => {
                let outline = lwpoly(corners.iter().map(|p| PolyVertex::new(*p)).collect(), true);
                backing_h = Some(add(s, &space, "ByLayer", outline)?);
            }
        }
    }

    // Tail: a short jog off the datum-line right end, with an optional process note.
    let mut tail_h: Option<Handle> = None;
    if tail_note {
        let jog = Vec2::new(p1.x + 3.0, p1.y + side * 3.0);
        let _ = add(s, &space, "ByLayer", line(p1, jog))?;
        let note = tail.unwrap();
        let pos = Vec2::new(jog.x + 1.0, jog.y);
        let tail_kind = EntityKind::Text(Text {
            insert: v3(pos),
            align_pt: Some(v3(pos)),
            height: h,
            value: note.trim().to_string(),
            rotation: 0.0,
            width_factor: 1.0,
            oblique: 0.0,
            style: s.doc().map(|d| d.header.str("TEXTSTYLE", "Standard")).unwrap_or_else(|_| "Standard".into()),
            halign: HAlign::Left,
            valign: VAlign::Middle,
            backwards: false,
            upside_down: false,
        });
        tail_h = Some(add(s, &space, "ByLayer", tail_kind)?);
    }

    // Around-weld circle at the leader/datum junction.
    let mut around_h: Option<Handle> = None;
    if around {
        around_h = Some(add(s, &space, "ByLayer", circle(p0, 1.0))?);
    }

    // Three-side weld: a right-angle jog off the datum-line left end.
    let mut three_h: Option<Handle> = None;
    if three_side {
        let up = Vec2::new(p0.x, p0.y + side * 2.0);
        let left = Vec2::new(p0.x - 2.0, up.y);
        let _ = add(s, &space, "ByLayer", line(p0, up))?;
        three_h = Some(add(s, &space, "ByLayer", line(up, left))?);
    }

    // Field (site) weld: a pole with a solid triangular flag at the junction.
    let mut field_h: Option<Handle> = None;
    if field {
        let top = Vec2::new(p0.x, p0.y + side * 3.0);
        let _ = add(s, &space, "ByLayer", line(p0, top))?;
        let b = Vec2::new(p0.x + 3.0, top.y); // flag point to the right
        let c = Vec2::new(p0.x, top.y - side * 1.5); // lower point back on the pole
        let flag = EntityKind::Solid(Solid { corners: [v3(top), v3(b), v3(c), v3(c)] });
        let flag_common = Common {
            layer: WELD_LAYER.into(),
            color: cadcraft_color::Color::Index(7),
            linetype: "ByLayer".into(),
            lineweight: FINE_LW,
            ..Common::default()
        };
        field_h = Some(s.doc_mut()?.add(&space, flag_common, flag)?);
    }

    Ok(json!({
        "kind": kind.keyword(),
        "leader": leader_h.hex(),
        "symbol": handles.iter().map(|h| h.hex()).collect::<Vec<_>>(),
        "text": text_h.map(|h| h.hex()),
        "text2": text2_h.map(|h| h.hex()),
        "tail": tail_h.map(|h| h.hex()),
        "around": around_h.map(|h| h.hex()),
        "threeSide": three_h.map(|h| h.hex()),
        "field": field_h.map(|h| h.hex()),
        "contour": if contour_h.is_empty() { None } else { Some(contour_h.iter().map(|h| h.hex()).collect::<Vec<_>>()) },
        "backing": backing_h.map(|h| h.hex()),
    }))
}

/// Resolve the weld kind from params, defaulting to fillet.
fn kind_param(p: &Value) -> Result<WeldKind> {
    match str_param(p, "type").or_else(|| str_param(p, "kind")) {
        Some(s) => WeldKind::parse(s).ok_or_else(|| bad("weld", format!("unknown weld symbol `{s}`"))),
        None => Ok(WeldKind::Fillet),
    }
}

/// `weld`: programmatic entry.
fn run_weld(s: &mut Session, p: &Value) -> Result<Value> {
    let kind = kind_param(p)?;
    weld_from_params(s, kind, p)
}

/// Decode the shared JSON parameters for both the generic and the per-kind entry points.
fn weld_from_params(s: &mut Session, kind: WeldKind, p: &Value) -> Result<Value> {
    let attach = point_req("weld", p, "attach")?;
    let base = point_req("weld", p, "base")?;
    let text = str_param(p, "text");
    let text2 = str_param(p, "text2").or_else(|| str_param(p, "text_2"));
    let tail = str_param(p, "tail");
    let other_side = bool_or(p, "otherSide", false) || bool_or(p, "other_side", false);
    let around = bool_or(p, "around", false);
    let three_side = bool_or(p, "threeSide", false) || bool_or(p, "three_side", false);
    let field = bool_or(p, "field", false) || bool_or(p, "fieldWeld", false) || bool_or(p, "site", false);
    let contour = str_param(p, "contour").and_then(|s| Contour::parse(&s));
    let backing = str_param(p, "backing").and_then(|s| Backing::parse(&s));
    let h = f64_or(p, "height", SYM_H);
    draw_weld_at(
        s,
        kind,
        attach,
        base,
        text.as_deref(),
        text2.as_deref(),
        tail.as_deref(),
        other_side,
        around,
        three_side,
        field,
        contour,
        backing,
        h,
    )
}

/// Interactive weld symbol: choose the kind, pick the weld point, then the datum-line location,
/// optionally a size note and a tail note.
struct WeldM {
    stage: u8,
    kind: WeldKind,
    other_side: bool,
    around: bool,
    three_side: bool,
    field: bool,
    contour: Option<Contour>,
    backing: Option<Backing>,
    attach: Option<Vec2>,
    base: Option<Vec2>,
    text: String,
    text2: String,
    tail: String,
}

impl WeldM {
    fn new(kind: WeldKind) -> Self {
        WeldM {
            stage: 0,
            kind,
            other_side: false,
            around: false,
            three_side: false,
            field: false,
            contour: None,
            backing: None,
            attach: None,
            base: None,
            text: String::new(),
            text2: String::new(),
            tail: String::new(),
        }
    }

    /// Place the symbol once every prompt has been answered; empty notes are dropped by `draw_weld`.
    fn finish(&mut self, s: &mut Session) -> Result<Step> {
        let attach = self.attach.unwrap_or(Vec2::ZERO);
        let base = self.base.unwrap_or(Vec2::ZERO);
        draw_weld_at(
            s,
            self.kind,
            attach,
            base,
            Some(&self.text),
            Some(&self.text2),
            Some(&self.tail),
            self.other_side,
            self.around,
            self.three_side,
            self.field,
            self.contour,
            self.backing,
            SYM_H,
        )?;
        Ok(Step::Done)
    }
}

const KIND_KW: &[&str] = &[
    "Fillet", "Square", "V", "SingleV", "BevelV", "U", "Seal", "Plug", "Spot", "Seam",
    "BevelSingleV", "J", "Edge", "Flange", "Surfacing", "X", "K", "BevelX", "BevelK", "DoubleU",
];
const CONTOUR_KW: &[&str] = &["None", "Flat", "Concave", "Convex", "Smooth"];
const BACKING_KW: &[&str] = &["None", "Permanent", "Temporary"];
const SIDE_KW: &[&str] = &["ArrowSide", "OtherSide"];
const AROUND_KW: &[&str] = &["Yes", "No"];

/// Parse the side prompt: `true` = non-arrow (other) side.
fn parse_side(t: &str) -> Option<bool> {
    match t.trim().to_ascii_lowercase().as_str() {
        "arrow" | "arrowside" | "arrow side" | "箭头侧" => Some(false),
        "other" | "otherside" | "other side" | "nonarrow" | "非箭头侧" => Some(true),
        _ => None,
    }
}

/// Parse a Yes/No prompt.
fn parse_yesno(t: &str) -> Option<bool> {
    match t.trim().to_ascii_lowercase().as_str() {
        "yes" | "y" | "around" | "是" | "周围" => Some(true),
        "no" | "n" | "否" => Some(false),
        _ => None,
    }
}

impl Interactive for WeldM {
    fn name(&self) -> &'static str {
        "WELD"
    }
    fn begin(&mut self, _s: &mut Session) -> Result<Step> {
        self.stage = 0;
        self.other_side = false;
        self.around = false;
        self.three_side = false;
        self.field = false;
        self.contour = None;
        self.backing = None;
        self.attach = None;
        self.base = None;
        self.text.clear();
        self.text2.clear();
        self.tail.clear();
        Ok(Step::Continue)
    }
    fn prompt(&self, _s: &Session) -> Prompt {
        match self.stage {
            0 => Prompt::new("Enter weld symbol type", Accept::TEXT).kw(KIND_KW).default(self.kind.keyword()),
            1 => Prompt::new("Weld side [ArrowSide/OtherSide] <ArrowSide>", Accept::TEXT).kw(SIDE_KW).default("ArrowSide"),
            2 => Prompt::new("Weld all around? [Yes/No] <No>", Accept::TEXT).kw(AROUND_KW).default("No"),
            3 => Prompt::new("Weld on three sides? [Yes/No] <No>", Accept::TEXT).kw(AROUND_KW).default("No"),
            4 => Prompt::new("Field (site) weld? [Yes/No] <No>", Accept::TEXT).kw(AROUND_KW).default("No"),
            5 => Prompt::new("Weld face contour [None/Flat/Concave/Convex/Smooth] <None>", Accept::TEXT).kw(CONTOUR_KW).default("None"),
            6 => Prompt::new("Backing [None/Permanent/Temporary] <None>", Accept::TEXT).kw(BACKING_KW).default("None"),
            7 => Prompt::new("Specify weld point (arrow target)", Accept::POINT),
            8 => Prompt::new("Specify datum line location", Accept::POINT),
            9 => Prompt::new("Enter size note (e.g. K5, 50) or Enter for none", Accept::TEXT).default(""),
            10 if self.kind.is_double() => {
                Prompt::new("Enter size note for the other side or Enter for none", Accept::TEXT).default("")
            }
            _ => Prompt::new("Enter tail note (welding process / standard) or Enter for none", Accept::TEXT).default(""),
        }
    }
    fn input(&mut self, s: &mut Session, i: Input) -> Result<Step> {
        match self.stage {
            0 => match i {
                Input::Enter => { self.stage = 1; Ok(Step::Continue) }
                Input::Text(t) | Input::Keyword(t) => match WeldKind::parse(&t) {
                    Some(k) => { self.kind = k; self.stage = 1; Ok(Step::Continue) }
                    None => { s.echo("Unknown weld symbol type."); Ok(Step::Continue) }
                },
                Input::Cancel => Ok(Step::Cancel),
                _ => Ok(Step::Continue),
            },
            1 => match i {
                Input::Enter => { self.stage = 2; Ok(Step::Continue) }
                Input::Text(t) | Input::Keyword(t) => match parse_side(&t) {
                    Some(other) => { self.other_side = other; self.stage = 2; Ok(Step::Continue) }
                    None => { s.echo("Choose ArrowSide or OtherSide."); Ok(Step::Continue) }
                },
                Input::Cancel => Ok(Step::Cancel),
                _ => Ok(Step::Continue),
            },
            2 => match i {
                Input::Enter => { self.stage = 3; Ok(Step::Continue) }
                Input::Text(t) | Input::Keyword(t) => match parse_yesno(&t) {
                    Some(yes) => { self.around = yes; self.stage = 3; Ok(Step::Continue) }
                    None => { s.echo("Choose Yes or No."); Ok(Step::Continue) }
                },
                Input::Cancel => Ok(Step::Cancel),
                _ => Ok(Step::Continue),
            },
            3 => match i {
                Input::Enter => { self.stage = 4; Ok(Step::Continue) }
                Input::Text(t) | Input::Keyword(t) => match parse_yesno(&t) {
                    Some(yes) => { self.three_side = yes; self.stage = 4; Ok(Step::Continue) }
                    None => { s.echo("Choose Yes or No."); Ok(Step::Continue) }
                },
                Input::Cancel => Ok(Step::Cancel),
                _ => Ok(Step::Continue),
            },
            4 => match i {
                Input::Enter => { self.stage = 5; Ok(Step::Continue) }
                Input::Text(t) | Input::Keyword(t) => match parse_yesno(&t) {
                    Some(yes) => { self.field = yes; self.stage = 5; Ok(Step::Continue) }
                    None => { s.echo("Choose Yes or No."); Ok(Step::Continue) }
                },
                Input::Cancel => Ok(Step::Cancel),
                _ => Ok(Step::Continue),
            },
            5 => match i {
                Input::Enter => { self.stage = 6; Ok(Step::Continue) }
                Input::Text(t) | Input::Keyword(t) => {
                    if t.trim().eq_ignore_ascii_case("none") || t.trim() == "无" {
                        self.contour = None;
                        self.stage = 6;
                        Ok(Step::Continue)
                    } else {
                        match Contour::parse(&t) {
                            Some(c) => { self.contour = Some(c); self.stage = 6; Ok(Step::Continue) }
                            None => { s.echo("Choose None, Flat, Concave, Convex or Smooth."); Ok(Step::Continue) }
                        }
                    }
                }
                Input::Cancel => Ok(Step::Cancel),
                _ => Ok(Step::Continue),
            },
            6 => match i {
                Input::Enter => { self.stage = 7; Ok(Step::Continue) }
                Input::Text(t) | Input::Keyword(t) => {
                    if t.trim().eq_ignore_ascii_case("none") || t.trim() == "无" {
                        self.backing = None;
                        self.stage = 7;
                        Ok(Step::Continue)
                    } else {
                        match Backing::parse(&t) {
                            Some(b) => { self.backing = Some(b); self.stage = 7; Ok(Step::Continue) }
                            None => { s.echo("Choose None, Permanent or Temporary."); Ok(Step::Continue) }
                        }
                    }
                }
                Input::Cancel => Ok(Step::Cancel),
                _ => Ok(Step::Continue),
            },
            7 => match i {
                Input::Point(p) => { self.attach = Some(p); self.stage = 8; Ok(Step::Continue) }
                Input::Cancel => Ok(Step::Cancel),
                _ => Ok(Step::Continue),
            },
            8 => match i {
                Input::Point(base) => { self.base = Some(base); self.stage = 9; Ok(Step::Continue) }
                Input::Cancel => Ok(Step::Cancel),
                _ => Ok(Step::Continue),
            },
            9 => match i {
                Input::Enter => { self.stage = 10; Ok(Step::Continue) }
                Input::Text(t) | Input::Keyword(t) => { self.text = t.trim().to_string(); self.stage = 10; Ok(Step::Continue) }
                Input::Cancel => Ok(Step::Cancel),
                _ => Ok(Step::Continue),
            },
            10 if self.kind.is_double() => match i {
                Input::Enter => { self.stage = 11; Ok(Step::Continue) }
                Input::Text(t) | Input::Keyword(t) => { self.text2 = t.trim().to_string(); self.stage = 11; Ok(Step::Continue) }
                Input::Cancel => Ok(Step::Cancel),
                _ => Ok(Step::Continue),
            },
            _ => match i {
                Input::Enter => self.finish(s),
                Input::Text(t) | Input::Keyword(t) => { self.tail = t.trim().to_string(); self.finish(s) }
                Input::Cancel => Ok(Step::Cancel),
                _ => Ok(Step::Continue),
            },
        }
    }
    fn preview(&self, _s: &Session, cursor: Vec2) -> Vec<EntityKind> {
        if self.stage == 8 {
            if let Some(a) = self.attach {
                return vec![line(a, cursor)];
            }
        }
        Vec::new()
    }
}

/// Per-kind menu leaf entry: the kind is a compile-time literal written into the closure body,
/// so the closure coerces to the plain `fn` pointer the registry requires.
fn run_weld_kind(s: &mut Session, p: &Value, kind: WeldKind) -> Result<Value> {
    weld_from_params(s, kind, p)
}

pub fn specs() -> Vec<CommandSpec> {
    let mut v = Vec::new();
    // Generic command: interactive kind chooser.
    v.push(
        CommandSpec::new("weld", "Weld Symbol...", run_weld)
            .menu(&["Dimension", "Weld Symbol", "Weld Symbol..."])
            .alias(&["weldsym", "weld"])
            .params("{type?: fillet|square|v|singlev|bevelv|u|seal|plug|spot|seam|bevelsinglev|j|edge|flange|surfacing|x|k|bevelx|bevelk|doubleu, attach: [x,y], base: [x,y], text?, text2?, tail?, otherSide?, around?, threeSide?, field?, contour?: flat|concave|convex|smooth, backing?: permanent|temporary, height?}")
            .interactive(|_| Ok(Box::new(WeldM::new(WeldKind::Fillet)))),
    );
    // One menu leaf per basic symbol, preselected to that kind. Command ids are matched
    // case-insensitively against a lowercased registry, so the id segment must be lowercase; the
    // menu array must hold plain `'static` literals, so the leaf label is passed in too.
    macro_rules! leaf {
        ($k:ident, $id:literal, $menu:literal) => {
            v.push(
                CommandSpec::new(concat!("weld.", $id), WeldKind::$k.label(),
                    |s, p| run_weld_kind(s, p, WeldKind::$k))
                .menu(&["Dimension", "Weld Symbol", $menu])
                .params("{attach: [x,y], base: [x,y], text?, text2?, tail?, otherSide?, around?, threeSide?, field?, contour?, backing?, height?}")
                .interactive(|_| Ok(Box::new(WeldM::new(WeldKind::$k)))),
            );
        };
    }
    leaf!(Fillet, "fillet", "Fillet Weld");
    leaf!(Square, "square", "Square Groove Weld");
    leaf!(V, "v", "V Groove Weld");
    leaf!(SingleV, "singlev", "Single V Weld");
    leaf!(BevelV, "bevelv", "Bevel V Weld");
    leaf!(U, "u", "U Groove Weld");
    leaf!(Seal, "seal", "Seal Weld");
    leaf!(Plug, "plug", "Plug / Slot Weld");
    leaf!(Spot, "spot", "Spot Weld");
    leaf!(Seam, "seam", "Seam Weld");
    leaf!(BevelSingleV, "bevelsinglev", "Bevel Single V Weld");
    leaf!(J, "j", "J Groove Weld");
    leaf!(Edge, "edge", "Edge Weld");
    leaf!(Flange, "flange", "Flanged Weld");
    leaf!(Surfacing, "surfacing", "Surfacing Weld");
    leaf!(DoubleV, "doublev", "Double V Weld (X)");
    leaf!(DoubleSingleV, "doublesinglev", "Double Single V Weld (K)");
    leaf!(DoubleBevelV, "doublebevelv", "Double Bevel V Weld");
    leaf!(DoubleBevelSingleV, "doublebevelsinglev", "Double Bevel Single V Weld");
    leaf!(DoubleU, "doubleu", "Double U Weld");
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadcraft_doc::EntityKind as E;
    use serde_json::json;

    fn run(s: &mut Session, id: &str, params: Value) -> Value {
        s.execute(id, &params).unwrap()
    }

    #[test]
    fn fillet_draws_leader_datum_line_triangle_and_layer() {
        let mut s = Session::new();
        let v = run(&mut s, "weld", json!({"type": "fillet", "attach": [0.0, 0.0], "base": [10.0, 10.0]}));
        assert_eq!(v["kind"], "Fillet");

        let d = s.doc().unwrap();
        assert!(d.model.iter().all(|e| e.common.layer == WELD_LAYER));
        // Leader + solid datum line + 3 triangle edges.
        assert!(d.model.iter().any(|e| matches!(&e.kind, E::Leader(_))));
        assert_eq!(d.model.iter().filter(|e| matches!(&e.kind, E::LwPolyline(_))).count(), 1);
    }

    #[test]
    fn square_weld_draws_two_parallel_lines() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "square", "attach": [0.0, 0.0], "base": [10.0, 10.0]}));
        let d = s.doc().unwrap();
        let lines: Vec<_> = d.model.iter().filter(|e| matches!(&e.kind, E::Line(_))).collect();
        // datum line + two symbol lines.
        assert_eq!(lines.len(), 3);
    }

    #[test]
    fn spot_weld_draws_a_circle() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "spot", "attach": [0.0, 0.0], "base": [10.0, 10.0]}));
        let d = s.doc().unwrap();
        assert!(d.model.iter().any(|e| matches!(&e.kind, E::Circle(_))));
    }

    #[test]
    fn other_side_adds_a_dashed_datum_line() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "v", "attach": [0.0, 0.0], "base": [10.0, 10.0], "otherSide": true}));
        let d = s.doc().unwrap();
        assert!(d.model.iter().any(|e| e.common.linetype == "DASHED"));
    }

    #[test]
    fn size_note_and_tail_are_text() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "fillet", "attach": [0.0, 0.0], "base": [10.0, 10.0], "text": "K5", "tail": "135"}));
        let d = s.doc().unwrap();
        let texts: Vec<_> = d.model.iter().filter_map(|e| match &e.kind { E::Text(t) => Some(t.value.clone()), _ => None }).collect();
        assert!(texts.contains(&"K5".to_string()));
        assert!(texts.contains(&"135".to_string()));
    }

    #[test]
    fn unknown_type_is_rejected() {
        let mut s = Session::new();
        let r = s.execute("weld", &json!({"type": "nonsense", "attach": [0.0, 0.0], "base": [10.0, 10.0]}));
        assert!(r.is_err());
    }

    #[test]
    fn around_weld_adds_a_junction_circle() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "plug", "attach": [0.0, 0.0], "base": [10.0, 10.0], "around": true}));
        let d = s.doc().unwrap();
        assert_eq!(d.model.iter().filter(|e| matches!(&e.kind, E::Circle(_))).count(), 1);
    }

    #[test]
    fn u_groove_arc_sits_on_the_datum_line() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "u", "attach": [0.0, 0.0], "base": [10.0, 10.0]}));
        let d = s.doc().unwrap();
        let arc = d.model.iter().find_map(|e| match &e.kind { E::Arc(a) => Some(a), _ => None }).unwrap();
        let c = arc.center.xy();
        assert!((c.x - 14.0).abs() < 1e-9);
        // Arc centre one radius above the datum line, so the arc bottom touches y = 10.
        assert!((c.y - 12.0).abs() < 1e-9);
        assert_eq!(arc.radius, 2.0);
    }

    #[test]
    fn interactive_picks_other_side_and_around() {
        let mut s = Session::new();
        let mut m = WeldM::new(WeldKind::Fillet);
        m.begin(&mut s).unwrap();
        m.input(&mut s, Input::Enter).unwrap(); // type: default fillet
        m.input(&mut s, Input::Keyword("OtherSide".into())).unwrap(); // non-arrow side
        m.input(&mut s, Input::Keyword("Yes".into())).unwrap(); // all around
        m.input(&mut s, Input::Enter).unwrap(); // three sides: no
        m.input(&mut s, Input::Enter).unwrap(); // field weld: no
        m.input(&mut s, Input::Enter).unwrap(); // contour: none
        m.input(&mut s, Input::Keyword("Permanent".into())).unwrap(); // backing: permanent
        m.input(&mut s, Input::Point(Vec2::new(0.0, 0.0))).unwrap(); // attach
        m.input(&mut s, Input::Point(Vec2::new(10.0, 10.0))).unwrap(); // base
        m.input(&mut s, Input::Enter).unwrap(); // size note: none
        let step = m.input(&mut s, Input::Enter).unwrap(); // tail: none -> finish
        assert_eq!(step, Step::Done);

        let d = s.doc().unwrap();
        // Dashed datum line for the non-arrow side, plus the around-weld junction circle.
        assert!(d.model.iter().any(|e| e.common.linetype == "DASHED"));
        assert!(d.model.iter().any(|e| matches!(&e.kind, E::Circle(_))));
        // The permanent backing mark lands on the far side.
        assert!(d.model.iter().any(|e| matches!(&e.kind, E::Solid(_))));
    }

    #[test]
    fn edge_weld_draws_three_parallel_lines() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "edge", "attach": [0.0, 0.0], "base": [10.0, 10.0]}));
        let d = s.doc().unwrap();
        // datum line + three symbol lines.
        assert_eq!(d.model.iter().filter(|e| matches!(&e.kind, E::Line(_))).count(), 4);
    }

    #[test]
    fn flange_weld_draws_an_arch_arc() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "flange", "attach": [0.0, 0.0], "base": [10.0, 10.0]}));
        let d = s.doc().unwrap();
        assert!(d.model.iter().any(|e| matches!(&e.kind, E::Arc(_))));
    }

    #[test]
    fn surfacing_weld_draws_a_wavy_polyline() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "surfacing", "attach": [0.0, 0.0], "base": [10.0, 10.0]}));
        let d = s.doc().unwrap();
        assert_eq!(d.model.iter().filter(|e| matches!(&e.kind, E::LwPolyline(_))).count(), 1);
    }

    #[test]
    fn bevel_single_v_draws_three_lines() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "bevelsinglev", "attach": [0.0, 0.0], "base": [10.0, 10.0]}));
        let d = s.doc().unwrap();
        // datum line + three symbol lines.
        assert_eq!(d.model.iter().filter(|e| matches!(&e.kind, E::Line(_))).count(), 4);
    }

    #[test]
    fn j_groove_draws_an_arc_and_one_side_line() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "j", "attach": [0.0, 0.0], "base": [10.0, 10.0]}));
        let d = s.doc().unwrap();
        assert!(d.model.iter().any(|e| matches!(&e.kind, E::Arc(_))));
        // datum line + one symbol side line.
        assert_eq!(d.model.iter().filter(|e| matches!(&e.kind, E::Line(_))).count(), 2);
    }

    #[test]
    fn three_side_weld_adds_a_right_angle_jog() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "fillet", "attach": [0.0, 0.0], "base": [10.0, 10.0], "threeSide": true}));
        let d = s.doc().unwrap();
        // datum line + two jog lines (the fillet triangle is one closed polyline).
        assert_eq!(d.model.iter().filter(|e| matches!(&e.kind, E::Line(_))).count(), 3);
    }

    #[test]
    fn field_weld_adds_a_solid_flag() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "fillet", "attach": [0.0, 0.0], "base": [10.0, 10.0], "field": true}));
        let d = s.doc().unwrap();
        let solid = d.model.iter().find_map(|e| match &e.kind { E::Solid(s) => Some(s), _ => None }).unwrap();
        // Pole top at (10,13); flag point to the right, lower corner back on the pole.
        assert!((solid.corners[1].xy().x - 13.0).abs() < 1e-9);
        assert!((solid.corners[2].xy().x - 10.0).abs() < 1e-9);
    }

    #[test]
    fn double_v_draws_a_v_on_both_sides_and_no_dashed_line() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "x", "attach": [0.0, 0.0], "base": [10.0, 10.0], "otherSide": true}));
        let d = s.doc().unwrap();
        // datum line + two Vs of two lines each; a combined symbol needs no dashed datum line.
        assert_eq!(d.model.iter().filter(|e| matches!(&e.kind, E::Line(_))).count(), 5);
        assert!(!d.model.iter().any(|e| e.common.linetype == "DASHED"));
        let lines: Vec<_> = d.model.iter().filter_map(|e| match &e.kind { E::Line(l) => Some(l), _ => None }).collect();
        // Two arms end above the datum line and two below it.
        assert_eq!(lines.iter().filter(|l| l.b.xy().y > 10.0).count(), 2);
        assert_eq!(lines.iter().filter(|l| l.b.xy().y < 10.0).count(), 2);
    }

    #[test]
    fn double_u_draws_two_arcs() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "doubleu", "attach": [0.0, 0.0], "base": [10.0, 10.0]}));
        let d = s.doc().unwrap();
        assert_eq!(d.model.iter().filter(|e| matches!(&e.kind, E::Arc(_))).count(), 2);
    }

    #[test]
    fn double_symbol_takes_a_second_size_note() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"kind": "k", "attach": [0.0, 0.0], "base": [10.0, 10.0], "text": "K8", "text2": "K6"}));
        let d = s.doc().unwrap();
        let texts: Vec<_> = d.model.iter().filter_map(|e| match &e.kind { E::Text(t) => Some(t.value.clone()), _ => None }).collect();
        assert!(texts.contains(&"K8".to_string()) && texts.contains(&"K6".to_string()));
    }

    #[test]
    fn flat_contour_adds_a_line_across_the_face() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "v", "attach": [0.0, 0.0], "base": [10.0, 10.0], "contour": "flat"}));
        let d = s.doc().unwrap();
        // datum line + two V arms + the flat face line.
        assert_eq!(d.model.iter().filter(|e| matches!(&e.kind, E::Line(_))).count(), 4);
    }

    #[test]
    fn convex_contour_adds_an_arc() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "fillet", "attach": [0.0, 0.0], "base": [10.0, 10.0], "contour": "convex"}));
        let d = s.doc().unwrap();
        assert_eq!(d.model.iter().filter(|e| matches!(&e.kind, E::Arc(_))).count(), 1);
    }

    #[test]
    fn permanent_backing_is_a_filled_quad() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "v", "attach": [0.0, 0.0], "base": [10.0, 10.0], "backing": "permanent"}));
        let d = s.doc().unwrap();
        let quad = d.model.iter().find_map(|e| match &e.kind { E::Solid(s) => Some(s), _ => None }).unwrap();
        // Below the datum line, under the symbol.
        assert!(quad.corners.iter().all(|c| c.xy().y < 10.0));
    }

    #[test]
    fn temporary_backing_is_an_open_outline() {
        let mut s = Session::new();
        run(&mut s, "weld", json!({"type": "v", "attach": [0.0, 0.0], "base": [10.0, 10.0], "backing": "临时"}));
        let d = s.doc().unwrap();
        let outline = d.model.iter().find_map(|e| match &e.kind { E::LwPolyline(p) => Some(p), _ => None }).unwrap();
        assert!(outline.closed);
        assert_eq!(outline.vertices.len(), 4);
        assert!(!d.model.iter().any(|e| matches!(&e.kind, E::Solid(_))));
    }
}
