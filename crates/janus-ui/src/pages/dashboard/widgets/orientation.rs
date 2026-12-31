//! The 3-axis view requires explicit Euler angles. The 6-axis view receives
//! either measured vectors, or an immutable snapshot of the stateful estimator
//! owned outside paint. A renderer never integrates by repaint cadence.
use super::*;
use gpui_kit::{
    Bounds, ClipboardItem, PathBuilder, Pixels, Point as GpuiPoint, RenderImage, canvas,
    component::tooltip::Tooltip, fill, point, rgba, size,
};

#[path = "orientation_math.rs"]
pub(super) mod math;
#[path = "orientation_raster.rs"]
mod raster;
use crate::pages::dashboard::orientation_model::Model;
use math::{Estimate, Quaternion, Vec3};

// Three label/value pairs plus gravity and drift status take eight lines.
const ROW: f32 = 18.;
const ESTIMATE_ROWS: usize = 8;
const MAX_GRAPH: f32 = 256.;
const MAX_EXPANDED_GRAPH: f32 = 560.;
const MIN_GRAPH: f32 = 76.;
// A stable, centered block: live data never controls the slot widths. Leave
// room for longer labels than the cube itself without stretching out to the
// edges of a wide card.
fn readout_width(width: f32) -> f32 {
    width.max(0.).min(MAX_GRAPH + 2. * space::XXL)
}
fn status_hint(text: impl Into<gpui_kit::SharedString>, t: Tokens) -> Div {
    hint(text, t).w_full().min_w_0().text_center().truncate()
}
fn graph_size(width: f32, height: f32, rows: usize, expanded: bool) -> f32 {
    width
        .max(0.)
        .min((height - rows as f32 * (ROW + space::XS)).max(MIN_GRAPH))
        .min(if expanded {
            MAX_EXPANDED_GRAPH
        } else {
            MAX_GRAPH
        })
}
fn pose_stack(height: f32, expanded: bool) -> Div {
    stack()
        .w_full()
        .items_center()
        .gap(px(space::XS))
        // Center the combined model + readout block only in single-card
        // mode. Its intrinsic height can still grow into the scroll area
        // if the window is too small, so the indicators cannot be clipped.
        .when(expanded, |panel| {
            panel.min_h(px(height.max(0.))).justify_center()
        })
}
fn screen(b: Bounds<Pixels>, v: Vec3, scale: f32) -> GpuiPoint<Pixels> {
    let (x, y, _) = math::project(v);
    point(
        b.origin.x + b.size.width * 0.5 + px(scale * x as f32),
        b.origin.y + b.size.height * 0.5 - px(scale * y as f32),
    )
}
fn basis(b: Bounds<Pixels>, scale: f32, t: Tokens, win: &mut Window, mesh: bool) {
    let screen = |b: Bounds<Pixels>, v: Vec3, scale: f32| {
        let (x, y, _) = if mesh {
            raster::mesh_project(v)
        } else {
            math::project(v)
        };
        point(
            b.origin.x + b.size.width * 0.5 + px(scale * x as f32),
            b.origin.y + b.size.height * 0.5 - px(scale * y as f32),
        )
    };
    let palette = t.channel_palette();
    for i in 0..3 {
        let mut axis = [0.; 3];
        axis[i] = 1.8;
        let mut line = PathBuilder::stroke(px(space::HAIRLINE));
        line.move_to(screen(b, axis.map(|x| -x), scale));
        line.line_to(screen(b, axis, scale));
        if let Ok(path) = line.build() {
            win.paint_path(path, rgb(t.line));
        }
        let mut positive = PathBuilder::stroke(px(1.5));
        positive.move_to(screen(b, [0.; 3], scale));
        positive.line_to(screen(b, axis, scale));
        if let Ok(path) = positive.build() {
            win.paint_path(path, rgb(palette[i].0));
        }
    }
}

const VERTICES: [Vec3; 8] = [
    [-1., -1., -1.],
    [1., -1., -1.],
    [1., 1., -1.],
    [-1., 1., -1.],
    [-1., -1., 1.],
    [1., -1., 1.],
    [1., 1., 1.],
    [-1., 1., 1.],
];
const FACES: [([usize; 4], Vec3, usize); 6] = [
    ([1, 2, 6, 5], [1., 0., 0.], 0),
    ([0, 4, 7, 3], [-1., 0., 0.], 0),
    ([3, 7, 6, 2], [0., 1., 0.], 1),
    ([0, 1, 5, 4], [0., -1., 0.], 1),
    ([4, 5, 6, 7], [0., 0., 1.], 2),
    ([0, 3, 2, 1], [0., 0., -1.], 2),
];
fn visible_faces(q: Quaternion) -> Vec<([usize; 4], usize)> {
    let mut faces: Vec<_> = FACES
        .into_iter()
        .filter_map(|(idx, normal, color)| {
            let depth = math::project(q.rotate(normal)).2;
            (depth > 1e-9).then_some((depth, idx, color))
        })
        .collect();
    faces.sort_by(|a, b| a.0.total_cmp(&b.0));
    faces
        .into_iter()
        .map(|(_, idx, color)| (idx, color))
        .collect()
}
fn cube_view(q: Option<Quaternion>, d: f32, t: Tokens) -> Div {
    let q = q.filter(|q| q.valid());
    let palette = t.channel_palette();
    div().size(px(d)).flex_none().child(
        canvas(
            |_, _, _| (),
            move |b, _, win, _| {
                let scale = f32::from(b.size.width.min(b.size.height)) * 0.24;
                if scale < 6. {
                    return;
                }
                // Fixed reference axes remain visible even with no valid body
                // pose. The solid 3D object appears only for a valid rotation.
                basis(b, scale, t, win, false);
                let Some(q) = q else {
                    return;
                };
                let vertices = VERTICES.map(|v| q.rotate(v));
                for (indices, axis) in visible_faces(q) {
                    let mut face = PathBuilder::fill();
                    let mut edge = PathBuilder::stroke(px(1.5));
                    for (i, j) in indices.into_iter().enumerate() {
                        let pos = screen(b, vertices[j], scale);
                        if i == 0 {
                            face.move_to(pos);
                            edge.move_to(pos);
                        } else {
                            face.line_to(pos);
                            edge.line_to(pos);
                        }
                    }
                    face.close();
                    edge.close();
                    if let Ok(path) = face.build() {
                        // Tint uses exactly the current channel palette and
                        // preserves the chosen application material beneath.
                        win.paint_path(path, rgba((palette[axis].0 << 8) | 0x55));
                    }
                    if let Ok(path) = edge.build() {
                        win.paint_path(path, rgb(palette[axis].0));
                    }
                }
            },
        )
        .size(px(d))
        .flex_none(),
    )
}

fn pose_color(material: u8, diffuse: f64, accent: u32) -> u32 {
    let base = match material {
        // These are physical materials of the authored geometric asset,
        // not UI surfaces. The authored watch has neutral actual materials.
        1 => 0xbdbab2,  // natural titanium housing
        2 => 0x101214,  // ceramic sensor back
        3 => 0x626568,  // bezel and sensor trim
        4 => 0x838589,  // metallic crown
        5 => 0xd8dadd,  // pale-silver minute numerals
        6 => 0x284139,  // muted sensor glass
        7 => 0x36383a,  // graphite button and crown cap
        8 => 0xc8f000,  // lime hour panel
        9 => 0x5b75ef,  // indigo minute panel
        10 => 0x050709, // black hour numerals
        11 => 0x080b10, // polished black curved front glass
        12 => 0x20252d, // inset rear optical cover
        _ => accent,    // theme-colored user-imported mesh
    };
    // Narrower highlights and a deeper dark-side response on polished metal
    // and curved glass than on the flat illustrative digital graphic.
    if matches!(material, 1 | 3 | 4) {
        let metal = if diffuse >= 0.5 {
            ui::mix_rgb(base, 0xffffff, ((diffuse - 0.5) * 56.).round() as u32)
        } else {
            ui::mix_rgb(base, 0x000000, ((0.5 - diffuse) * 95.).round() as u32)
        };
        return ui::mix_rgb(metal, 0xffffff, (diffuse.powi(14) * 62.).round() as u32);
    }
    // High-gloss front glass and matte rear ceramic are distinct materials.
    // The broad, continuous lobe on curved normals is a studio-light model,
    // not a photograph or a painted strip baked into the geometry.
    if material == 11 {
        let reflection = (diffuse.powi(6) * 62. + diffuse.powi(20) * 26.).round() as u32;
        return ui::mix_rgb(base, 0xe4e9f1, reflection);
    }
    if material == 12 {
        return ui::mix_rgb(base, 0xa9b2c0, (diffuse.powi(8) * 34.).round() as u32);
    }
    if material == 2 {
        return ui::mix_rgb(base, 0xa9b2c0, (diffuse.powi(8) * 24.).round() as u32);
    }
    if material >= 8 || material == 5 {
        // Screen colors remain bright and readable even on a tilted display.
        return if diffuse >= 0.5 {
            ui::mix_rgb(base, 0xffffff, ((diffuse - 0.5) * 12.).round() as u32)
        } else {
            ui::mix_rgb(base, 0x000000, ((0.5 - diffuse) * 24.).round() as u32)
        };
    }
    if diffuse >= 0.5 {
        ui::mix_rgb(base, 0xffffff, ((diffuse - 0.5) * 40.).round() as u32)
    } else {
        ui::mix_rgb(base, 0x000000, ((0.5 - diffuse) * 55.).round() as u32)
    }
}

// Display geometry shares exactly the same quaternion, fixed axes and
// orthographic projection as the original cube. The mesh never invents pose.
fn pose_view(q: Option<Quaternion>, d: f32, t: Tokens, model: &Model) -> Div {
    let Some(mesh) = model.mesh() else {
        return cube_view(q, d, t);
    };
    let q = q.filter(|q| q.valid());
    let authored = matches!(model, Model::Watch);
    div().size(px(d)).flex_none().child(
        canvas(
            |_, _, _| (),
            move |b, _, win, _| {
                let side = f32::from(b.size.width.min(b.size.height));
                let scale = side * 0.24;
                if scale < 6. {
                    return;
                }
                basis(b, scale, t, win, true);
                let Some(q) = q else {
                    return;
                };
                let points = mesh
                    .vertices()
                    .map(|v| {
                        let (x, y, z) = raster::mesh_project(q.rotate(v));
                        [x, y, z]
                    })
                    .collect::<Vec<_>>();
                let samples = ((side * 1.25).ceil() as usize).clamp(1, raster::MAX_SIDE);
                let lighting = mesh.smooth().map(|smooth| raster::CornerLight {
                    // Sculta exports per-corner normals with crease-aware
                    // smoothing. A normal is a vector: project it directly
                    // (do not repeat the geometric cross-product sign fix).
                    values: smooth
                        .directions()
                        .map(|v| {
                            let (x, y, z) = raster::mesh_project(q.rotate(v));
                            (x * 0.28 + y * 0.43 + z * 0.86).clamp(0., 1.)
                        })
                        .collect(),
                    indices: &smooth.corners,
                });
                let Some(r) = raster::rasterize_lit(
                    &points,
                    mesh.faces(),
                    samples,
                    authored,
                    lighting.as_ref(),
                    |material, diffuse| pose_color(material, diffuse, t.accent),
                ) else {
                    return;
                };
                let bounds = Bounds {
                    origin: point(
                        b.origin.x + (b.size.width - px(side)) * 0.5,
                        b.origin.y + (b.size.height - px(side)) * 0.5,
                    ),
                    size: size(px(side), px(side)),
                };
                // One texture samples across the entire already-occluded
                // color raster; independent path antialiasing on neighboring
                // 1px color bands would otherwise leak the glass background.
                let image =
                    std::sync::Arc::new(RenderImage::new(vec![image::Frame::new(r.bgra_image())]));
                let _ = win.paint_image(bounds, bounds, px(0.).into(), image.clone(), 0, false);
                // GPUI 0.3 tracks current and next-frame painted image IDs.
                // A drop requested after paint marks the atlas tile for
                // eviction only once neither frame uses it. Thus dynamic
                // poses never accumulate a persistent CPU cache or stale
                // GPU assets, including after navigating away.
                let _ = win.drop_image(image);
            },
        )
        .size(px(d))
        .flex_none(),
    )
}

fn triad_values(
    values: &[Option<Value<'_>>],
    units: &[&str],
    convert_unit: fn(&str) -> Option<f64>,
) -> Option<Vec3> {
    let [x, y, z] = values else { return None };
    let [a, b, c] = units else { return None };
    Some([
        math::convert(fields::numeric(*x)?, convert_unit(a)?)?,
        math::convert(fields::numeric(*y)?, convert_unit(b)?)?,
        math::convert(fields::numeric(*z)?, convert_unit(c)?)?,
    ])
}
/// The caller has already selected six same-record fields in ACC X,Y,Z;
/// GYRO X,Y,Z order. Convert only declared units; never infer raw/register units.
#[cfg(test)]
pub(super) fn six_si(values: &[Option<Value<'_>>], units: &[&str]) -> Option<(Vec3, Vec3)> {
    if values.len() != 6 || units.len() != 6 {
        return None;
    }
    Some((
        triad_values(&values[..3], &units[..3], math::acceleration_per_unit)?,
        triad_values(&values[3..], &units[3..], math::radians_per_unit)?,
    ))
}
fn explicit_euler(values: &[Option<Value<'_>>], units: &[&str]) -> Option<Quaternion> {
    let [r, p, y] = triad_values(values, units, math::angle_per_unit)?;
    Quaternion::euler_deg(r, p, y)
}
pub(super) fn is_acceleration_unit(unit: &str) -> bool {
    math::acceleration_per_unit(unit).is_some()
}
fn acceleration_mode(units: &[&str]) -> bool {
    units.len() == 3 && units.iter().all(|u| is_acceleration_unit(u))
}
fn angle_mode(units: &[&str]) -> bool {
    units.len() == 3 && units.iter().all(|u| math::angle_per_unit(u).is_some())
}
fn tilt(values: &[Option<Value<'_>>], units: &[&str]) -> Option<Quaternion> {
    math::static_tilt(
        triad_values(values, units, math::acceleration_per_unit)?,
        math::Config::default(),
    )
}
fn physical_conversion(prefix: &str, unit: &str) -> Option<(f64, &'static str)> {
    if !math::is_lsb_unit(unit) {
        return None;
    }
    match prefix {
        "acc" => Some((math::acceleration_per_unit(unit)? / math::G0, "g")),
        "gyro" => Some((math::radians_per_unit(unit)?.to_degrees(), "°/s")),
        "euler" => Some((math::angle_per_unit(unit)?, "°")),
        _ => None,
    }
}
fn displayed_value(
    raw: Option<Value<'_>>,
    converted: Option<(f64, &str)>,
    unit: &str,
    key: String,
    t: Tokens,
    en: bool,
) -> Div {
    let Some((factor, _)) = converted else {
        return format::value(raw, key, t, en, crate::theme::typography::FONT_SIZE_BASE);
    };
    let Some(raw) = raw else {
        return format::value(None, key, t, en, crate::theme::typography::FONT_SIZE_BASE);
    };
    let exact = format::raw(raw);
    let readout = fields::numeric(Some(raw)).and_then(|v| math::convert(v, factor));
    let detail = format!(
        "{}: {} ({}) · {}",
        word(en, "完整数值", "Full value"),
        exact,
        unit,
        word(en, "点击复制", "Click to copy")
    );
    div().w_full().min_w_0().child(
        div()
            .id(key)
            .cursor_pointer()
            .truncate()
            .text_size(px(crate::theme::typography::FONT_SIZE_BASE))
            .text_color(rgb(if readout.is_some() {
                t.ink
            } else {
                t.ink_muted
            }))
            .child(readout.map_or_else(|| "—".to_owned(), format::compact))
            .tooltip(move |win, cx| Tooltip::new(detail.clone()).build(win, cx))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(exact.clone()))
            }),
    )
}
fn value_row(
    prefix: &str,
    roles: [&str; 3],
    values: &[Option<Value<'_>>],
    units: &[&str],
    t: Tokens,
    en: bool,
    width: f32,
) -> Div {
    let p = t.channel_palette();
    let block = readout_width(width);
    let mut out = row()
        .w(px(block))
        .max_w_full()
        .min_w_0()
        .justify_center()
        .line_height(px(ROW))
        .gap(px(space::SM.min(block / 2.)))
        .flex_none();
    for i in 0..3 {
        let value = values.get(i).copied().flatten();
        let unit = units.get(i).copied().unwrap_or_default();
        let conversion = physical_conversion(prefix, unit);
        let displayed_unit = conversion.map_or(unit, |(_, u)| u);
        let label = if displayed_unit.is_empty() {
            roles[i].to_owned()
        } else {
            format!("{} ({displayed_unit})", roles[i])
        };
        out = out.child(
            stack()
                .flex_1()
                .min_w_0()
                .text_center()
                .gap(px(space::XS))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(px(crate::theme::typography::FONT_SIZE_SM))
                        .text_color(rgb(p[i].0))
                        .truncate()
                        .child(label),
                )
                .child(displayed_value(
                    value,
                    conversion,
                    unit,
                    format!("orientation-{prefix}-{i}"),
                    t,
                    en,
                )),
        );
    }
    out
}
fn raw_rows(values: &[Option<Value<'_>>], units: &[&str], t: Tokens, en: bool, width: f32) -> Div {
    let (a, b) = (
        values.get(..3).unwrap_or(&[]),
        values.get(3..6).unwrap_or(&[]),
    );
    let (au, bu) = (
        units.get(..3).unwrap_or(&[]),
        units.get(3..6).unwrap_or(&[]),
    );
    stack()
        .gap(px(space::XS))
        .w_full()
        .items_center()
        .child(value_row("acc", ["AX", "AY", "AZ"], a, au, t, en, width))
        .child(value_row("gyro", ["GX", "GY", "GZ"], b, bu, t, en, width))
}
#[test]
fn explicit_orientation_mode_never_infers_another_physical_quantity() {
    let acc = ["512LSB/G"; 3];
    let angles = ["deg"; 3];
    assert!(use_acceleration(None, &acc));
    assert!(!use_acceleration(None, &angles));
    assert!(!use_acceleration(Some(Orientation3Mode::Euler), &acc));
    assert!(use_acceleration(
        Some(Orientation3Mode::Acceleration),
        &angles
    ));
    // The matching render path must reject incompatible units rather than
    // silently changing modes or constructing a quaternion.
    let values = [
        Some(Value::Number(0.)),
        Some(Value::Number(0.)),
        Some(Value::Number(512.)),
    ];
    assert!(explicit_euler(&values, &acc).is_none());
    assert!(tilt(&values, &angles).is_none());
    assert!(tilt(&values, &acc).is_some());
}
fn use_acceleration(mode: Option<Orientation3Mode>, units: &[&str]) -> bool {
    match mode {
        Some(Orientation3Mode::Acceleration) => true,
        Some(Orientation3Mode::Euler) => false,
        // V2 boards without an explicit mode keep the legacy unit-driven
        // behavior, including an incomplete configuration needing attention.
        None => units.iter().any(|unit| is_acceleration_unit(unit)),
    }
}
pub(super) fn render_euler(
    values: &[Option<Value<'_>>],
    units: &[&str],
    mode: Option<Orientation3Mode>,
    model: &Model,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
    expanded: bool,
) -> Div {
    if use_acceleration(mode, units) {
        let q = tilt(values, units);
        // Gravity supplies two tilt degrees of freedom only. A zero yaw
        // reference is used for projection, never emitted as a measurement.
        let angles = q.map_or([None; 3], |q| {
            let [roll, pitch, _] = q.euler_angles_deg();
            [Some(Value::Number(roll)), Some(Value::Number(pitch)), None]
        });
        let status = if !acceleration_mode(units) {
            word(
                en,
                "请设置全部加速度单位",
                "Use acceleration units for all axes",
            )
        } else if q.is_some() {
            word(en, "重力倾角 · 航向未知", "Gravity tilt · yaw unknown")
        } else if values.len() != 3 || values.iter().any(|v| fields::numeric(*v).is_none()) {
            word(en, "当前缺测", "Current missing")
        } else {
            word(en, "加速度偏离重力", "Acceleration outside gravity")
        };
        return pose_stack(height, expanded)
            .child(pose_view(
                q,
                graph_size(width, height, 5, expanded),
                t,
                model,
            ))
            .child(value_row(
                "tilt",
                ["Roll", "Pitch", "Yaw"],
                &angles,
                &["°", "°", ""],
                t,
                en,
                width,
            ))
            .child(value_row(
                "acc",
                ["AX", "AY", "AZ"],
                values,
                units,
                t,
                en,
                width,
            ))
            .child(status_hint(status, t));
    }
    let q = explicit_euler(values, units);
    let status = if !angle_mode(units) {
        word(en, "请设置全部角度单位", "Use angle units for all axes")
    } else if q.is_none() {
        word(en, "当前缺测", "Current missing")
    } else {
        word(en, "右手角 · Rz·Ry·Rx", "Right-hand · Rz·Ry·Rx")
    };
    pose_stack(height, expanded)
        .child(pose_view(
            q,
            graph_size(width, height, 3, expanded),
            t,
            model,
        ))
        .child(value_row(
            "euler",
            ["Roll", "Pitch", "Yaw"],
            values,
            units,
            t,
            en,
            width,
        ))
        .child(status_hint(status, t))
}
fn vector_view(value: Option<Vec3>, d: f32, color: u32, t: Tokens) -> Div {
    let direction = value.and_then(math::direction);
    div().size(px(d)).flex_none().child(
        canvas(
            |_, _, _| (),
            move |b, _, win, _| {
                let scale = f32::from(b.size.width.min(b.size.height)) * 0.22;
                if scale < 4. {
                    return;
                }
                basis(b, scale, t, win, false);
                let Some(dir) = direction else {
                    return;
                };
                let center = screen(b, [0.; 3], scale);
                let tip = screen(b, dir.map(|v| v * 1.55), scale);
                let dx = f32::from(tip.x - center.x);
                let dy = f32::from(tip.y - center.y);
                let length = dx.hypot(dy);
                if length < 2. {
                    // A vector along the view axis projects to the center dot;
                    // magnitude remains visible as a separate dimensional value.
                    win.paint_quad(
                        fill(
                            Bounds {
                                origin: point(center.x - px(3.), center.y - px(3.)),
                                size: size(px(6.), px(6.)),
                            },
                            rgb(color),
                        )
                        .corner_radii(px(3.)),
                    );
                    return;
                }
                let mut shaft = PathBuilder::stroke(px(2.5));
                shaft.move_to(center);
                shaft.line_to(tip);
                if let Ok(p) = shaft.build() {
                    win.paint_path(p, rgb(color));
                }
                let (ux, uy) = (dx / length, dy / length);
                let back = length.min(8.);
                let wing = back * 0.5;
                let mut head = PathBuilder::fill();
                head.move_to(tip);
                head.line_to(point(
                    tip.x - px(ux * back + uy * wing),
                    tip.y - px(uy * back - ux * wing),
                ));
                head.line_to(point(
                    tip.x - px(ux * back - uy * wing),
                    tip.y - px(uy * back + ux * wing),
                ));
                head.close();
                if let Ok(p) = head.build() {
                    win.paint_path(p, rgb(color));
                }
            },
        )
        .size(px(d))
        .flex_none(),
    )
}

/// Without a verified estimator snapshot, display raw vectors and their
/// physical magnitudes, never substitute an arbitrary orientation cube.
pub(super) fn render_motion6(
    values: &[Option<Value<'_>>],
    units: &[&str],
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
    expanded: bool,
) -> Div {
    let acc = values
        .get(..3)
        .zip(units.get(..3))
        .and_then(|(v, u)| triad_values(v, u, math::acceleration_per_unit));
    let gyro = values
        .get(3..6)
        .zip(units.get(3..6))
        .and_then(|(v, u)| triad_values(v, u, math::radians_per_unit));
    let d = graph_size((width - space::SM) * 0.5, height, 7, expanded);
    let panel = |label: &'static str, value: Option<Vec3>, unit: &'static str, color: u32| {
        stack()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(space::XS))
            .child(hint(label, t))
            .child(vector_view(value, d, color, t))
            .child(status_hint(
                value
                    .and_then(math::magnitude)
                    .map_or_else(|| "—".into(), |n| format!("{} {unit}", format::compact(n))),
                t,
            ))
    };
    pose_stack(height, expanded)
        .line_height(px(ROW))
        .child(
            row()
                .w_full()
                .gap(px(space::SM))
                .child(panel("ACC", acc, "m/s²", t.accent))
                .child(panel("GYRO", gyro, "rad/s", t.ink_muted)),
        )
        .child(raw_rows(values, units, t, en, width))
        .child(status_hint(
            word(en, "六轴原值 · 未融合", "Six raw axes · no fusion"),
            t,
        ))
}

/// Paint an immutable orientation estimate from an exact source/group/record.
/// Missing/invalid snapshots render raw vectors instead of a false zero pose.
pub(super) fn render_estimated(
    estimate: Option<Estimate>,
    values: &[Option<Value<'_>>],
    units: &[&str],
    model: &Model,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
    expanded: bool,
) -> Div {
    let Some(estimate) = estimate.filter(|q| q.orientation.valid()) else {
        return render_motion6(values, units, t, en, width, height, expanded);
    };
    let angles = estimate
        .orientation
        .euler_angles_deg()
        .map(|n| Some(Value::Number(n)));
    let status = if estimate.gravity_corrected {
        word(
            en,
            "重力校正 · 航向相对",
            "Gravity corrected · relative yaw",
        )
    } else {
        word(
            en,
            "角速度积分 · 航向相对",
            "Gyro integration · relative yaw",
        )
    };
    pose_stack(height, expanded)
        .line_height(px(ROW))
        .child(pose_view(
            Some(estimate.orientation),
            graph_size(width, height, ESTIMATE_ROWS, expanded),
            t,
            model,
        ))
        .child(value_row(
            "estimated",
            ["Roll", "Pitch", "Yaw"],
            &angles,
            &["°"; 3],
            t,
            en,
            width,
        ))
        .child(raw_rows(values, units, t, en, width))
        .child(status_hint(status, t))
        .child(status_hint(
            word(en, "相对航向可能漂移", "Relative yaw may drift"),
            t,
        ))
}

#[test]
fn enlarged_pose_scales_to_viewport_without_overlapping_readouts() {
    for rows in [3, 5, 7, ESTIMATE_ROWS] {
        assert_eq!(graph_size(2200., 1150., rows, false), MAX_GRAPH);
        let large = graph_size(2200., 1150., rows, true);
        assert_eq!(large, MAX_EXPANDED_GRAPH);
        let short = graph_size(720., 510., rows, true);
        assert!(short + rows as f32 * (ROW + space::XS) <= 510.);
        assert!(short <= MAX_EXPANDED_GRAPH);
        assert_eq!(graph_size(180., 600., rows, true), 180.);
    }
}

#[test]
fn readout_block_uses_viewport_only_and_stays_bounded() {
    let max = MAX_GRAPH + 2. * space::XXL;
    for width in [0., 1., 120., 180., 256., max, 720., 1200.] {
        let block = readout_width(width);
        assert_eq!(block, width.min(max));
        assert!(block >= 0. && block <= width);
    }
    assert_eq!(readout_width(-1.), 0.);
}

#[test]
fn estimated_pose_leaves_room_for_both_status_lines() {
    for rows in 8..=12 {
        let (_, body) = content_size(
            720.,
            rows as f32 * crate::pages::dashboard::layout::STEP - space::SM,
        );
        let graph = graph_size(720., body, ESTIMATE_ROWS, false);
        assert!(graph >= MIN_GRAPH && graph + 8. * (ROW + space::XS) <= body);
    }
}
#[test]
fn explicit_euler_never_guesses_rates_or_missing_axes() {
    let n = [Some(Value::Number(0.)); 3];
    assert!(explicit_euler(&n, &["°", "deg", "degree"]).is_some());
    assert!(explicit_euler(&n, &["°", "°", "°/s"]).is_none());
    assert!(explicit_euler(&n, &["", "°", "°"]).is_none());
    assert!(explicit_euler(&n[..2], &["°", "°"]).is_none());
    let mut missing = n;
    missing[1] = None;
    assert!(explicit_euler(&missing, &["°"; 3]).is_none());
}
#[test]
fn lsb_display_converts_counts_without_mislabelling_and_tilt_has_no_yaw() {
    let n = [
        Some(Value::Number(0.)),
        Some(Value::Number(512.)),
        Some(Value::Number(0.)),
    ];
    assert!(acceleration_mode(&["512LSB/G"; 3]));
    assert!(!acceleration_mode(&["512LSB/G", "deg", "512LSB/G"]));
    assert!(!angle_mode(&["512LSB/G", "deg", "512LSB/G"]));
    let q = tilt(&n, &["512LSB/G"; 3]).unwrap();
    let [r, p, _] = q.euler_angles_deg();
    assert!((r - 90.).abs() < 1e-9 && p.abs() < 1e-9);
    let factor = physical_conversion("acc", "512LSB/G").unwrap();
    assert!((512. * factor.0 - 1.).abs() < 1e-12 && factor.1 == "g");
    let gyro = physical_conversion("gyro", "16LSB/dps").unwrap();
    assert!((16. * gyro.0 - 1.).abs() < 1e-12 && gyro.1 == "°/s");
    let angle = physical_conversion("euler", "512LSB/deg").unwrap();
    assert_eq!(512. * angle.0, 1.);
    assert!(
        (explicit_euler(&n, &["512LSB/deg"; 3])
            .unwrap()
            .euler_angles_deg()[1]
            - 1.)
            .abs()
            < 1e-9
    );
    let dynamic = [
        Some(Value::Number(0.)),
        Some(Value::Number(1024.)),
        Some(Value::Number(0.)),
    ];
    assert!(tilt(&dynamic, &["512LSB/G"; 3]).is_none());
}
#[test]
fn six_axes_convert_only_declared_physical_units() {
    let n = [Some(Value::Number(1.)); 6];
    let (a, g) = six_si(&n, &["g", "mg", "m/s²", "deg/s", "rad/s", "mdps"]).unwrap();
    assert_eq!(a, [math::G0, math::G0 / 1000., 1.]);
    assert_eq!(
        g,
        [
            std::f64::consts::PI / 180.,
            1.,
            std::f64::consts::PI / 180_000.
        ]
    );
    assert!(six_si(&n, &["g", "g", "g", "°", "°/s", "°/s"]).is_none());
    assert!(six_si(&n[..5], &["g", "g", "g", "°/s", "°/s"]).is_none());
    let mut missing = n;
    missing[5] = None;
    assert!(six_si(&missing, &["g", "g", "g", "°/s", "°/s", "°/s"]).is_none());
}
#[test]
fn cube_has_only_camera_facing_surfaces_and_bounded_projection() {
    for angles in [
        [0., 0., 0.],
        [15., -30., 90.],
        [180., 0., 0.],
        [35., 45., 75.],
    ] {
        let q = Quaternion::euler_deg(angles[0], angles[1], angles[2]).unwrap();
        let faces = visible_faces(q);
        assert!((1..=3).contains(&faces.len()));
        assert!(faces.iter().all(|(_, i)| *i < 3));
        for v in VERTICES {
            let (x, y, _) = math::project(q.rotate(v));
            assert!(x.abs() <= 3f64.sqrt() + 1e-9 && y.abs() <= 3f64.sqrt() + 1e-9);
        }
    }
    assert!(graph_size(320., 300., 3, false) <= MAX_GRAPH);
}
