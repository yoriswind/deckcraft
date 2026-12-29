use super::{Affine, Hit, Point, Rect, Shape, ShapeId, ShapeKind, TextSel, Vec2, Xfrm, cmd, xfrm_of};

pub(super) fn is_text_first(st: &crate::DocState, id: ShapeId) -> bool {
    st.shape(id).is_some_and(|s| s.ph.is_some() || s.text_box)
}

/// The topmost text-holding shape under `p` inside group `sh`, recursing into nested groups.
/// Group children live in the group's child space (`ShapeKind::Group::child`), so the point is
/// mapped through `group_child_affine`, exactly as `hit_shape` does for group hit-testing.
pub(super) fn text_member_at(st: &crate::DocState, sh: &Shape, p: Point, tol: f64) -> Option<ShapeId> {
    let ShapeKind::Group { children, child } = &sh.kind else { return None };
    let x = xfrm_of(&st.doc, &st.selection, sh);
    let ch = Rect::new(child.x, child.y, child.x + child.w, child.y + child.h);
    member_at(children, deckcraft_geom::group_child_affine(&x, ch), p, tol)
}

/// Depth-first (topmost-first) search of `children` for a text-holding shape under `p`.
/// `to_abs` maps this level's child space to slide space.
fn member_at(children: &[Shape], to_abs: Affine, p: Point, tol: f64) -> Option<ShapeId> {
    let q = to_abs.inverse() * p;
    for c in children.iter().rev() {
        let Some(cx) = c.xfrm else { continue };
        let local = cx.affine().inverse() * q;
        if local.x < -tol || local.y < -tol || local.x > cx.w + tol || local.y > cx.h + tol {
            continue;
        }
        if let ShapeKind::Group { children: gc, child: gch } = &c.kind {
            let gch = Rect::new(gch.x, gch.y, gch.x + gch.w, gch.y + gch.h);
            let nested = to_abs * deckcraft_geom::group_child_affine(&cx, gch);
            if let Some(id) = member_at(gc, nested, p, tol) {
                return Some(id);
            }
        } else if matches!(c.kind, ShapeKind::Shape | ShapeKind::Connector { .. }) && !c.is_line() {
            return Some(c.id);
        }
    }
    None
}

/// The box whose text is being edited on the slide (not speaker notes, not a table cell).
pub(super) struct EditedBox {
    pub(super) id: ShapeId,
    pub(super) xfrm: Xfrm,
    /// Its frame can be grabbed to move it: not a line (no frame to grab) and not locked.
    pub(super) movable: bool,
}

/// Whether a visible shape drawn in front of `target` is under `p`: the shapes above it in its
/// list, topmost first, and inside a group that holds it, the members above it.
pub(super) fn shape_in_front(st: &crate::DocState, shapes: &[Shape], target: ShapeId, p: Point, tol: f64, depth: usize) -> bool {
    covered(st, shapes, target, p, tol, depth, None)
}

fn covered(st: &crate::DocState, shapes: &[Shape], target: ShapeId, p: Point, tol: f64, depth: usize, to_slide: Option<Affine>) -> bool {
    if depth > 64 {
        return false;
    }
    for s in shapes.iter().rev() {
        if s.id == target {
            return false;
        }
        if let ShapeKind::Group { children, child } = &s.kind
            && deckcraft_model::find_shape(children, target).is_some()
        {
            let nested = to_slide.map(|parent| {
                let x = xfrm_of(&st.doc, &st.selection, s);
                let ch = Rect::new(child.x, child.y, child.x + child.w, child.y + child.h);
                parent * deckcraft_geom::group_child_affine(&x, ch)
            });
            return covered(st, children, target, p, tol, depth + 1, nested);
        }
        if !s.hidden && hit_shape_in(st, s, p, tol, to_slide).is_some() {
            return true;
        }
    }
    false
}

pub(super) fn edited_box(st: &crate::DocState) -> Option<EditedBox> {
    let t = st.selection.text.as_ref()?;
    if t.notes || t.cell.is_some() {
        return None;
    }
    let sh = st.shape(t.shape)?;
    Some(EditedBox { id: t.shape, xfrm: xfrm_of(&st.doc, &st.selection, sh), movable: !sh.is_line() && !sh.locked })
}

/// Only a copy gesture resolves a grouped frame here. Ordinary text presses must use
/// the same coordinate space as caret placement.
pub(super) fn frame_hit(st: &crate::DocState, p: Point, tol: f64, axis_copy: bool) -> Option<Hit> {
    let e = edited_box(st).filter(|e| e.movable)?;
    let zone = if axis_copy {
        let (_, to_slide) = crate::connect::locate(&st.doc, &st.selection, st.shapes(), e.id)?;
        slide_zone(to_slide * e.xfrm.affine(), p, e.xfrm.w, e.xfrm.h, tol)
    } else {
        edit_zone(&e.xfrm, p, tol)
    };
    let root = axis_copy.then_some(Affine::IDENTITY);
    (zone == EditZone::Frame && !covered(st, st.shapes(), e.id, p, tol, 0, root)).then_some(Hit::Frame { id: e.id })
}

fn slide_zone(to_slide: Affine, p: Point, w: f64, h: f64, tol: f64) -> EditZone {
    let back = to_slide.inverse();
    let local = back * p;
    // Each row of the inverse maps a slide displacement onto one local axis.
    // Divide by its length to measure perpendicular distance to that pair of edges.
    let [a, b, c, d, _, _] = back.as_coeffs();
    let (sx, sy) = (a.hypot(c), b.hypot(d));
    let zone = box_zone(Point::new(local.x / sx, local.y / sy), w / sx, h / sy, tol);
    if zone != EditZone::Frame || ((0.0..=w).contains(&local.x) && (0.0..=h).contains(&local.y)) {
        return zone;
    }
    // Outside, the nearest point on a supporting line can lie past the end of
    // the edge, especially when a stretched group skews a rotated rectangle.
    let a = to_slide * Point::ZERO;
    let b = to_slide * Point::new(w, 0.0);
    let c = to_slide * Point::new(w, h);
    let d = to_slide * Point::new(0.0, h);
    if [(a, b), (b, c), (c, d), (d, a)].iter().any(|&(u, v)| deckcraft_geom::dist_to_segment(p, u, v) <= tol) {
        EditZone::Frame
    } else {
        EditZone::Outside
    }
}

/// Where a point falls against the box of the text being edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EditZone {
    /// Well inside: the caret goes there.
    Inside,
    /// On the frame: a band `tol` wide on either side of the box edge.
    Frame,
    Outside,
}

/// Classify slide point `p` against box `x`, in the box's own (rotated, flipped) frame. Inside
/// small boxes the band narrows to a quarter of the box so their text stays reachable.
pub(super) fn edit_zone(x: &Xfrm, p: Point, tol: f64) -> EditZone {
    box_zone(x.affine().inverse() * p, x.w, x.h, tol)
}

fn box_zone(l: Point, w: f64, h: f64, tol: f64) -> EditZone {
    let (w, h) = (w.max(0.0), h.max(0.0));
    let tol = if tol.is_finite() { tol.max(0.0) } else { 0.0 };
    if !(l.x.is_finite() && l.y.is_finite()) || l.x < -tol || l.y < -tol || l.x > w + tol || l.y > h + tol {
        return EditZone::Outside;
    }
    let inner = tol.min(w / 4.0).min(h / 4.0);
    if l.x > inner && l.y > inner && l.x < w - inner && l.y < h - inner { EditZone::Inside } else { EditZone::Frame }
}

pub(super) fn contains_rect(outer: Rect, inner: Rect) -> bool {
    inner.x0 >= outer.x0 && inner.y0 >= outer.y0 && inner.x1 <= outer.x1 && inner.y1 <= outer.y1
}

pub(super) fn constrain_45(a: Point, b: Point) -> Point {
    let d = b - a;
    let ang = d.y.atan2(d.x);
    let snapped = (ang / std::f64::consts::FRAC_PI_4).round() * std::f64::consts::FRAC_PI_4;
    let len = d.hypot();
    a + Vec2::new(snapped.cos(), snapped.sin()) * len
}

/// A line-like shape's box for endpoints `a` → `b` (flips encode direction).
pub fn line_xfrm(a: Point, b: Point, _rot: f64) -> Xfrm {
    let r = Rect::from_points(a, b);
    Xfrm { x: r.x0, y: r.y0, w: r.width(), h: r.height(), rot: 0.0, flip_h: b.x < a.x, flip_v: b.y < a.y }
}

/// New box when dragging resize handle `h` by `d` (slide space), keeping the shape's rotation.
pub fn resize_box(o: &Xfrm, h: u8, d: Vec2, keep_aspect: bool, from_center: bool) -> Xfrm {
    // Work in the shape's rotated frame.
    let rot = Affine::rotate(-o.rot.to_radians());
    let ld = rot * Point::new(d.x, d.y);
    let (mut l, mut t, mut r, mut b) = (0.0, 0.0, o.w, o.h);
    let (sx, sy) = (if o.flip_h { -1.0 } else { 1.0 }, if o.flip_v { -1.0 } else { 1.0 });
    let (dx, dy) = (ld.x * sx, ld.y * sy);
    match h {
        0 => {
            l += dx;
            t += dy;
        }
        1 => t += dy,
        2 => {
            r += dx;
            t += dy;
        }
        3 => r += dx,
        4 => {
            r += dx;
            b += dy;
        }
        5 => b += dy,
        6 => {
            l += dx;
            b += dy;
        }
        _ => l += dx,
    }
    if from_center {
        // Symmetric growth about the centre.
        let gw = match h {
            0 | 6 | 7 => -dx,
            2..=4 => dx,
            _ => 0.0,
        };
        let gh = match h {
            0..=2 => -dy,
            4..=6 => dy,
            _ => 0.0,
        };
        l = -gw;
        r = o.w + gw;
        t = -gh;
        b = o.h + gh;
    }
    let mut w = r - l;
    let mut hh = b - t;
    if keep_aspect && o.w > 1e-9 && o.h > 1e-9 && !matches!(h, 1 | 3 | 5 | 7) {
        let ar = o.w / o.h;
        if (w / ar).abs() > hh.abs() {
            hh = w.abs() / ar * hh.signum().max(if hh == 0.0 { 1.0 } else { hh.signum() });
        } else {
            w = hh.abs() * ar * w.signum().max(if w == 0.0 { 1.0 } else { w.signum() });
        }
        if matches!(h, 0 | 6) {
            l = r - w;
        } else {
            r = l + w;
        }
        if matches!(h, 0 | 2) {
            t = b - hh;
        } else {
            b = t + hh;
        }
        if from_center {
            let (cx, cy) = (o.w / 2.0, o.h / 2.0);
            l = cx - w / 2.0;
            r = cx + w / 2.0;
            t = cy - hh / 2.0;
            b = cy + hh / 2.0;
        }
    }
    // Dragging past the opposite edge flips.
    let (mut fh, mut fv) = (o.flip_h, o.flip_v);
    if r < l {
        std::mem::swap(&mut l, &mut r);
        fh = !fh;
    }
    if b < t {
        std::mem::swap(&mut t, &mut b);
        fv = !fv;
    }
    let (nw, nh) = (r - l, b - t);
    // New centre in slide space: old centre + rotated offset of the local centre change.
    let local_c = Point::new((l + r) / 2.0 * sx + if sx < 0.0 { o.w } else { 0.0 }, (t + b) / 2.0 * sy + if sy < 0.0 { o.h } else { 0.0 });
    let c = o.affine() * Point::new(if o.flip_h { o.w - local_c.x } else { local_c.x }, if o.flip_v { o.h - local_c.y } else { local_c.y });
    Xfrm { x: c.x - nw / 2.0, y: c.y - nh / 2.0, w: nw, h: nh, rot: o.rot, flip_h: fh, flip_v: fv }
}

/// Whether `p` lies in a cell of table `id`, not in the grab band around it (`cell_at` would take
/// the nearest cell).
pub(super) fn in_table_cell(st: &crate::DocState, id: ShapeId, p: Point) -> bool {
    st.shape(id).and_then(|sh| cmd::table::table_frame(st, sh)).is_some_and(|f| {
        let q = f.local(p);
        (0.0..=f.width()).contains(&q.x) && (0.0..=f.height()).contains(&q.y) && f.cell_at(q).is_some()
    })
}

/// Resolve a shape's target at slide point `p`, using its effective fill for interior hits.
pub(super) fn hit_shape(st: &crate::DocState, sh: &Shape, p: Point, tol: f64) -> Option<Hit> {
    hit_shape_in(st, sh, p, tol, None)
}

/// `Some(identity)` still means a copy press: a foreground group can stretch its own children.
fn hit_shape_in(st: &crate::DocState, sh: &Shape, p: Point, tol: f64, to_slide: Option<Affine>) -> Option<Hit> {
    let x = xfrm_of(&st.doc, &st.selection, sh);
    let parent = to_slide.unwrap_or(Affine::IDENTITY);
    let frame = parent * x.affine();
    let q = if to_slide.is_some() { p } else { frame.inverse() * p };
    let near = if to_slide.is_some() {
        slide_zone(frame, p, x.w, x.h, tol) != EditZone::Outside
    } else {
        q.x >= -tol && q.y >= -tol && q.x <= x.w + tol && q.y <= x.h + tol
    };
    // A table's entire box already blocks a frame. Only direct hits need border handles.
    if to_slide.is_none() && near && let Some(f) = cmd::table::table_frame(st, sh) {
        match f.border_at(f.local(p), tol) {
            Some(cmd::table::TableBorder::Column(col)) => return Some(Hit::TableColumn { id: sh.id, col }),
            Some(cmd::table::TableBorder::Row(row)) => return Some(Hit::TableRow { id: sh.id, row }),
            None => {}
        }
    }
    match &sh.kind {
        ShapeKind::Group { children, child } => {
            // A group is hit when any child is hit; the group is what gets selected.
            let ch = Rect::new(child.x, child.y, child.x + child.w, child.y + child.h);
            let m = deckcraft_geom::group_child_affine(&x, ch);
            let ordinary = to_slide.is_none().then(|| m.inverse() * p);
            for c in children.iter().rev() {
                let Some(cx) = c.xfrm else { continue };
                let hit = if let Some(local) = ordinary {
                    // Ordinary group selection historically measures tolerance in child space.
                    let cl = cx.affine().inverse() * local;
                    cl.x >= -tol && cl.y >= -tol && cl.x <= cx.w + tol && cl.y <= cx.h + tol
                } else {
                    !c.hidden && slide_zone(parent * m * cx.affine(), p, cx.w, cx.h, tol) != EditZone::Outside
                };
                if hit {
                    return Some(Hit::Shape { id: sh.id, text: false });
                }
            }
            None
        }
        ShapeKind::Ink { strokes } => {
            for s in strokes {
                if s.points.iter().any(|(px, py, _)| (parent * Point::new(*px, *py) - p).hypot() <= tol + s.width) {
                    return Some(Hit::Shape { id: sh.id, text: false });
                }
            }
            None
        }
        _ => {
            if sh.is_line() {
                let geo = deckcraft_render::shape_geometry(sh, x.w, x.h);
                let lw = sh.line.as_ref().and_then(|l| l.width).unwrap_or(1.0);
                let mut outline = geo.outline();
                if to_slide.is_some() {
                    outline.apply_affine(frame);
                }
                if deckcraft_geom::near_path(&outline, q, tol.max(lw)) {
                    return Some(Hit::Shape { id: sh.id, text: false });
                }
                return None;
            }
            if !near {
                return None;
            }
            let has_text = matches!(sh.kind, ShapeKind::Shape) && (sh.text.as_ref().is_some_and(|t| !t.is_empty()) || sh.ph.is_some() || sh.text_box);
            // Match rendering: an explicit No Fill overrides the style, and style/theme fills
            // can themselves be No Fill. Empty, text-less interiors then let clicks through.
            let fill =
                cmd::text::ctx_for(&st.doc, &st.selection).map(|ctx| deckcraft_model::resolve::fill(&ctx, sh).0).unwrap_or_else(|| sh.fill.clone());
            let filled = !matches!(fill, None | Some(deckcraft_model::Fill::None));
            let geo = deckcraft_render::shape_geometry(sh, x.w, x.h);
            let mut outline = geo.outline();
            if to_slide.is_some() {
                outline.apply_affine(frame);
            }
            let in_geo = {
                use deckcraft_geom::KurboShape;
                outline.winding(q) != 0
            };
            if has_text
                || sh.ph.is_some()
                || matches!(
                    sh.kind,
                    ShapeKind::Picture { .. }
                        | ShapeKind::Table(_)
                        | ShapeKind::Chart(_)
                        | ShapeKind::Media(_)
                        | ShapeKind::Model3d { .. }
                        | ShapeKind::Opaque { .. }
                )
                || (filled && in_geo)
                || deckcraft_geom::near_path(&outline, q, tol)
            {
                return Some(Hit::Shape { id: sh.id, text: has_text || matches!(sh.kind, ShapeKind::Shape) });
            }
            None
        }
    }
}

/// Text position under slide point `p` in shape `sh`.
pub fn text_pos(st: &crate::DocState, sh: &Shape, p: Point) -> (usize, usize) {
    cmd::text::text_pos_at(st, &TextSel { shape: sh.id, ..Default::default() }, p)
}

/// Row heights of table `t` as drawn: rows grow to fit their text.
pub fn table_rows(st: &crate::DocState, t: &deckcraft_model::Table) -> Vec<f64> {
    cmd::table_drawn_heights(&st.doc, &st.selection, t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::{Mods, PointerEvent, PointerKind};
    use serde_json::json;

    fn blank() -> crate::Session {
        let mut s = crate::Session::with_new();
        s.execute("slide.new", &json!({"layout": "blank"})).unwrap();
        s
    }

    fn boxes(s: &mut crate::Session, width: f64) -> (u64, u64) {
        let ids = [[100.0, 100.0, 100.0, 80.0], [120.0, 100.0, width, 80.0]].map(|rect| {
            s.execute("shape.insert", &json!({"preset": "rect", "rect": rect, "text": "Box"})).unwrap()["id"].as_u64().unwrap()
        });
        s.execute("edit.select", &json!({"ids": ids})).unwrap();
        let group = s.execute("arrange.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("shape.resize", &json!({"id": group, "w": 1000, "h": 160})).unwrap();
        (ids[0], group)
    }

    fn press() -> PointerEvent {
        PointerEvent { kind: PointerKind::Down, x: 1099.0, y: 175.0, mods: Mods::default(), tol: 3.0, pressure: None }
    }

    fn copy_press(s: &mut crate::Session, edited: u64, expected: u64) {
        s.pointer(PointerEvent { kind: PointerKind::DoubleClick, x: 200.0, ..press() }).unwrap();
        let mods = Mods { cmd: true, shift: true, alt: false };
        let down = s.pointer(PointerEvent { mods, ..press() }).unwrap();
        assert_eq!(down["hit"]["kind"], if expected == edited { "frame" } else { "shape" });
        assert_eq!(down["hit"]["id"], expected);
    }

    #[test]
    fn stretched_sibling_covers_copy_frame_only_within_slide_tolerance() {
        // The edited box ends at 1100. Press one point inside, with the sibling
        // 21 points away, one point away, or overlapping it.
        for (width, blocked) in [(77.8, false), (79.8, true), (80.0, true)] {
            let mut s = blank();
            let (edited, group) = boxes(&mut s, width);
            copy_press(&mut s, edited, if blocked { group } else { edited });
        }
    }

    // Place a foreground box with its leftmost corner directly to the right of
    // the press. The other member stays far below it.
    fn foreground(s: &mut crate::Session, scale: f64, gap: f64, angle: f64, hidden: bool) -> u64 {
        let (_, group) = boxes(s, 10.0);
        let mut face = Xfrm::new(100.0, 100.0, 40.0, 20.0);
        face.rot = angle;
        let corner = face.affine() * Point::new(0.0, 20.0);
        let left = press().x + gap - scale * (corner.x - 100.0);
        let top = press().y - 2.0 * (corner.y - 100.0);
        s.edit(|doc, sel| {
            let front = crate::shapes_mut(doc, sel).unwrap().last_mut().unwrap();
            front.xfrm = Some(Xfrm::new(left, top, 100.0 * scale, 160.0));
            let ShapeKind::Group { children, .. } = &mut front.kind else { unreachable!() };
            children[0].xfrm = Some(face);
            children[0].hidden = hidden;
            children[1].xfrm = Some(Xfrm::new(100.0, 160.0, 10.0, 20.0));
            sel.shapes.clear();
            sel.text = None;
            Ok(())
        })
        .unwrap();
        group
    }

    #[test]
    fn ordinary_group_press_keeps_child_space_tolerance() {
        for (scale, gap, selected) in [(10.0, 21.0, true), (0.5, 2.0, false), (1.0, 2.0, true), (1.0, 4.0, false)] {
            let mut s = blank();
            let group = foreground(&mut s, scale, gap, 0.0, false);
            let down = s.pointer(press()).unwrap();
            assert_eq!(down["hit"]["id"].as_u64(), selected.then_some(group), "scale {scale}, gap {gap}");
        }
    }

    #[test]
    fn foreground_group_blocks_copy_only_at_visible_edges_in_slide_space() {
        for (gap, hidden, blocked) in [(10.0, false, false), (1.0, false, true), (1.0, true, false)] {
            let mut s = blank();
            let (edited, _) = boxes(&mut s, 10.0);
            let front = foreground(&mut s, 10.0, gap, 45.0, hidden);
            copy_press(&mut s, edited, if blocked { front } else { edited });
        }
    }

    #[test]
    fn copy_press_checks_foreground_group_in_slide_space_even_at_root() {
        for (scale, gap, blocked) in [(10.0, 21.0, false), (0.5, 2.0, true)] {
            let mut s = blank();
            let (edited, behind) = boxes(&mut s, 10.0);
            foreground(&mut s, scale, gap, 0.0, false);
            // Once blocked, normal picking uses child space and hits the group behind.
            copy_press(&mut s, edited, if blocked { behind } else { edited });
        }
    }

    #[test]
    fn stretched_text_corner_blocks_copy_only_near_its_finite_edges() {
        for (gap, blocked) in [(1.0, true), (2.99, true), (3.01, false), (10.0, false)] {
            let mut s = blank();
            let (edited, group) = boxes(&mut s, 10.0);
            // The child plane starts at (100,100) and scales by (10,2).
            let mut face = Xfrm::new(0.0, 0.0, 40.0, 20.0);
            face.rot = 45.0;
            let corner = face.affine() * Point::new(0.0, 20.0);
            face.x = 100.0 + (press().x + gap - 100.0) / 10.0 - corner.x;
            face.y = 100.0 + (press().y - 100.0) / 2.0 - corner.y;
            let st = s.doc_mut().unwrap();
            let shapes = crate::shapes_mut(std::sync::Arc::make_mut(&mut st.doc), &st.selection).unwrap();
            let ShapeKind::Group { children, .. } = &mut shapes[0].kind else { unreachable!() };
            children[1].xfrm = Some(face);
            copy_press(&mut s, edited, if blocked { group } else { edited });
        }
    }
}
