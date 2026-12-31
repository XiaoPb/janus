//! Bounded, immutable model assets for the orientation widget. The model is
//! purely a display choice; no imported geometry influences pose estimation.
//! OBJ input is local, Z-up and geometry-only. Never follow mtllib, texture,
//! network or executable references. A normalized mesh is embedded in the
//! dashboard file so viewing/loading a board never reopens the original file.
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{
    fs,
    io::Read,
    path::Path,
    sync::{Arc, OnceLock},
};

const MAX_FILE: usize = 1024 * 1024;
const MAX_VERTICES: usize = 2048;
const MAX_FACES: usize = 1024;
const MAX_FACE_LEN: usize = 64;
const MAX_INDICES: usize = 8192;
// The only authored input is the embedded, repo-owned watch model. It has
// an independent finite budget for smooth curves; external imports, packed
// payloads and board-wide limits retain the original stricter bounds.
const AUTHORED_VERTICES: usize = 4096;
const AUTHORED_FACES: usize = 3072;
const AUTHORED_FACE_LEN: usize = 128;
const AUTHORED_INDICES: usize = 24576;
fn mesh_limits(authored: bool) -> (usize, usize, usize, usize) {
    if authored {
        (
            AUTHORED_VERTICES,
            AUTHORED_FACES,
            AUTHORED_FACE_LEN,
            AUTHORED_INDICES,
        )
    } else {
        (MAX_VERTICES, MAX_FACES, MAX_FACE_LEN, MAX_INDICES)
    }
}
// Built-in authored palette only; imported OBJ geometry remains material zero.
pub(super) const MATERIAL_COUNT: usize = 13;
const QUANT: f64 = 16_384.;
const TARGET_RADIUS: f64 = 1.68;
// Preserve room for layout metadata in the existing 512 KiB V2 file limit.
pub(super) const BOARD_MESH_BYTES: usize = 144 * 1024;
pub(super) const BOARD_MESH_FACES: usize = 4096;
const MAX_PACKED: usize = 5 + 6 * MAX_VERTICES + 2 * MAX_INDICES + 2 * MAX_FACES;
pub(super) type Vec3 = [f64; 3];

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "mesh",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(super) enum Model {
    // Serialized layouts prior to the model selector omitted this field.
    // Keep this compatibility default; new orientation cards explicitly
    // choose Watch at creation rather than changing serde's interpretation.
    #[default]
    Cube,
    Watch,
    Custom(Mesh),
}
impl Model {
    pub(super) fn is_default(&self) -> bool {
        matches!(self, Self::Cube)
    }
    pub(super) fn mesh(&self) -> Option<Mesh> {
        match self {
            Self::Cube => None,
            Self::Watch => {
                static WATCH: OnceLock<Option<Mesh>> = OnceLock::new();
                WATCH
                    .get_or_init(|| {
                        parse_obj(
                            include_str!("../../../../../assets/models/orientation/smartwatch.obj"),
                            true,
                        )
                        .ok()
                    })
                    .clone()
            }
            Self::Custom(mesh) => Some(mesh.clone()),
        }
    }
    pub(super) fn custom_budget(&self) -> (usize, usize) {
        match self {
            Self::Custom(mesh) => (mesh.packed_len(), mesh.faces().len()),
            _ => (0, 0),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Mesh(Arc<MeshData>);
#[derive(Debug, PartialEq, Eq)]
struct MeshData {
    vertices: Vec<[i16; 3]>,
    faces: Vec<Face>,
    // The private authored watch has Sculta's angle-limited smooth corner
    // normals. Custom imports keep the original geometry-only contract and
    // serialized payload. Normals are never read from external materials.
    smooth: Option<AuthoredNormals>,
}
#[derive(Debug, PartialEq, Eq)]
pub(super) struct AuthoredNormals {
    normals: Vec<[i16; 3]>,
    pub(super) corners: Vec<Vec<u16>>,
}
impl AuthoredNormals {
    pub(super) fn directions(&self) -> impl Iterator<Item = Vec3> + '_ {
        self.normals.iter().map(|v| v.map(|x| f64::from(x) / QUANT))
    }
}
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Face {
    pub(super) indices: Vec<u16>,
    // Only the bundled, authored model uses multiple material roles. User OBJ
    // imports are shaded in the current theme color, not arbitrary materials.
    pub(super) material: u8,
}
impl Mesh {
    pub(super) fn vertices(&self) -> impl Iterator<Item = Vec3> + '_ {
        self.0
            .vertices
            .iter()
            .map(|v| v.map(|x| f64::from(x) / QUANT))
    }
    pub(super) fn faces(&self) -> &[Face] {
        &self.0.faces
    }
    pub(super) fn smooth(&self) -> Option<&AuthoredNormals> {
        self.0.smooth.as_ref()
    }
    fn packed_len(&self) -> usize {
        5 + self.0.vertices.len() * 6
            + self
                .0
                .faces
                .iter()
                .map(|f| 2 + f.indices.len() * 2)
                .sum::<usize>()
    }
    fn validate(data: MeshData, custom: bool) -> Result<Self, &'static str> {
        let (max_vertices, max_faces, max_face_len, max_indices) = mesh_limits(!custom);
        if !(3..=max_vertices).contains(&data.vertices.len())
            || data.faces.is_empty()
            || data.faces.len() > max_faces
        {
            return Err("Mesh exceeds geometry limits");
        }
        if custom != data.smooth.is_none() {
            return Err("Invalid authored normals");
        }
        if let Some(smooth) = &data.smooth {
            if smooth.normals.is_empty()
                || smooth.normals.len() > max_indices
                || smooth.corners.len() != data.faces.len()
                || smooth
                    .directions()
                    .any(|v| (v.iter().map(|x| x * x).sum::<f64>().sqrt() - 1.).abs() > 0.001)
            {
                return Err("Invalid authored normals");
            }
        }
        let mut used = vec![false; data.vertices.len()];
        let mut total = 0usize;
        for (face_index, f) in data.faces.iter().enumerate() {
            total += f.indices.len();
            if total > max_indices
                || !(3..=max_face_len).contains(&f.indices.len())
                || usize::from(f.material) >= MATERIAL_COUNT
                || (custom && f.material != 0)
                || f.indices
                    .iter()
                    .any(|i| usize::from(*i) >= data.vertices.len())
                || f.indices
                    .iter()
                    .enumerate()
                    .any(|(i, v)| f.indices[..i].contains(v))
            {
                return Err("Invalid face indices");
            }
            for i in &f.indices {
                used[*i as usize] = true;
            }
            let points = f
                .indices
                .iter()
                .map(|i| data.vertices[*i as usize].map(|x| f64::from(x) / QUANT))
                .collect::<Vec<_>>();
            let face_normal = normal(&points).ok_or("Degenerate face")?;
            if let Some(smooth) = &data.smooth {
                let indices = &smooth.corners[face_index];
                if indices.len() != f.indices.len()
                    || indices.iter().any(|&index| {
                        smooth.normals.get(usize::from(index)).is_none_or(|v| {
                            // Ensure authored directions face the same surface;
                            // a backwards or unrelated normal cannot light it.
                            v.iter()
                                .zip(face_normal)
                                .map(|(x, y)| f64::from(*x) / QUANT * y)
                                .sum::<f64>()
                                <= 0.
                        })
                    })
                {
                    return Err("Invalid authored corner normal");
                }
            }
        }
        if data.vertices.iter().enumerate().any(|(i, p)| {
            !used[i]
                || p.iter()
                    .map(|x| (f64::from(*x) / QUANT).powi(2))
                    .sum::<f64>()
                    .sqrt()
                    > TARGET_RADIUS + 0.001
        }) {
            return Err("Unnormalized or unused vertex");
        }
        Ok(Self(Arc::new(data)))
    }
    fn pack(&self) -> Vec<u8> {
        let mut data = Vec::with_capacity(self.packed_len());
        data.push(1); // version of this private packed geometry payload
        data.extend_from_slice(&(self.0.vertices.len() as u16).to_le_bytes());
        data.extend_from_slice(&(self.0.faces.len() as u16).to_le_bytes());
        for v in &self.0.vertices {
            for value in v {
                data.extend_from_slice(&value.to_le_bytes());
            }
        }
        for face in &self.0.faces {
            data.push(face.material);
            data.push(face.indices.len() as u8);
            for index in &face.indices {
                data.extend_from_slice(&index.to_le_bytes());
            }
        }
        data
    }
    fn unpack(raw: &[u8]) -> Result<Self, &'static str> {
        if raw.len() > MAX_PACKED || raw.first() != Some(&1) {
            return Err("Invalid mesh payload");
        }
        let mut cursor = 1;
        let mut take = |n: usize| {
            let slice = raw
                .get(cursor..cursor + n)
                .ok_or("Truncated mesh payload")?;
            cursor += n;
            Ok::<_, &'static str>(slice)
        };
        let n = u16::from_le_bytes(take(2)?.try_into().unwrap()) as usize;
        let m = u16::from_le_bytes(take(2)?.try_into().unwrap()) as usize;
        if !(3..=MAX_VERTICES).contains(&n) || !(1..=MAX_FACES).contains(&m) {
            return Err("Mesh exceeds geometry limits");
        }
        let mut vertices = Vec::with_capacity(n);
        for _ in 0..n {
            let b = take(6)?;
            vertices.push([
                i16::from_le_bytes([b[0], b[1]]),
                i16::from_le_bytes([b[2], b[3]]),
                i16::from_le_bytes([b[4], b[5]]),
            ]);
        }
        let mut faces = Vec::with_capacity(m);
        let mut total = 0;
        for _ in 0..m {
            let header = take(2)?;
            let len = header[1] as usize;
            total += len;
            if !(3..=MAX_FACE_LEN).contains(&len) || total > MAX_INDICES {
                return Err("Mesh exceeds geometry limits");
            }
            let indices = take(2 * len)?
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect();
            faces.push(Face {
                material: header[0],
                indices,
            });
        }
        if cursor != raw.len() {
            return Err("Trailing mesh payload");
        }
        Self::validate(
            MeshData {
                vertices,
                faces,
                smooth: None,
            },
            true,
        )
    }
}
impl Serialize for Mesh {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD_NO_PAD.encode(self.pack()))
    }
}
impl<'de> Deserialize<'de> for Mesh {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let data = String::deserialize(d)?;
        if data.len() > (MAX_PACKED * 4).div_ceil(3) {
            return Err(serde::de::Error::custom("Mesh payload too large"));
        }
        let bytes = STANDARD_NO_PAD
            .decode(data)
            .map_err(serde::de::Error::custom)?;
        Self::unpack(&bytes).map_err(serde::de::Error::custom)
    }
}
fn material(name: &str) -> u8 {
    match name {
        "body" | "crown_cap" => 1,
        "back" => 2,
        "back_glass" => 12,
        "glass" => 11,
        "bezel" | "sensor_core" => 3,
        "crown" | "crown_base" | "crown_ring" => 4,
        "key" => 7,
        "time_2" | "time_4" | "time_1_lower" => 5,
        name if name.starts_with("optical_") => 6,
        "face_top" => 8,
        "face_bottom" => 9,
        name if name.starts_with("time_") => 10,
        _ => 0,
    }
}
/// Unit normal for any simple polygon using Newell's method. Coordinates in
/// bounded display units avoid overflow, including imported huge nominal units.
pub(super) fn normal(points: &[Vec3]) -> Option<Vec3> {
    let mut n = [0.; 3];
    for (a, b) in points.iter().zip(points.iter().cycle().skip(1)) {
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    let len = n.iter().map(|x| x * x).sum::<f64>().sqrt();
    (len.is_finite() && len > 1e-9).then(|| n.map(|x| x / len))
}
fn parse_obj(text: &str, authored: bool) -> Result<Mesh, &'static str> {
    if text.len() > MAX_FILE {
        return Err("OBJ file too large");
    }
    let (max_vertices, max_faces, max_face_len, max_indices) = mesh_limits(authored);
    let mut input = Vec::<Vec3>::new();
    let mut faces = Vec::<Face>::new();
    let mut normals = Vec::new();
    let mut corners = Vec::new();
    let mut role = 0;
    let mut total = 0;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let mut words = line
            .split('#')
            .next()
            .unwrap_or("")
            .split_ascii_whitespace();
        match words.next() {
            Some("v") => {
                if input.len() >= max_vertices {
                    return Err("Too many vertices");
                }
                let mut point = [0.; 3];
                for x in &mut point {
                    *x = words
                        .next()
                        .and_then(|s| s.parse::<f64>().ok())
                        .filter(|x| x.is_finite())
                        .ok_or("Invalid vertex")?;
                }
                // Reject optional homogeneous or colored vertices instead of
                // mistaking them for Cartesian coordinates.
                if words.next().is_some() {
                    return Err("Expected XYZ vertices");
                }
                input.push(point);
            }
            Some("vn") if authored => {
                if normals.len() >= max_indices {
                    return Err("Too many authored normals");
                }
                let mut v = [0.; 3];
                for x in &mut v {
                    *x = words
                        .next()
                        .and_then(|s| s.parse::<f64>().ok())
                        .filter(|x| x.is_finite() && x.abs() <= 1.001)
                        .ok_or("Invalid authored normal")?;
                }
                if words.next().is_some() {
                    return Err("Invalid authored normal");
                }
                let len = v.iter().map(|x| x * x).sum::<f64>().sqrt();
                if !(0.999..=1.001).contains(&len) {
                    return Err("Non-unit authored normal");
                }
                normals.push(v.map(|x| (x / len * QUANT).round() as i16));
            }
            Some("f") => {
                if faces.len() >= max_faces {
                    return Err("Too many faces");
                }
                let mut indices = Vec::new();
                let mut corner = Vec::new();
                for w in words {
                    if indices.len() == max_face_len || total == max_indices {
                        return Err("Too many face indices");
                    }
                    let token = w.split('/').next().ok_or("Invalid OBJ index")?;
                    let i = token.parse::<isize>().map_err(|_| "Invalid OBJ index")?;
                    let i = if i > 0 {
                        i - 1
                    } else if i < 0 {
                        (input.len() as isize)
                            .checked_add(i)
                            .ok_or("Invalid OBJ index")?
                    } else {
                        return Err("Zero OBJ index");
                    };
                    if !(0..input.len() as isize).contains(&i) {
                        return Err("OBJ index out of range");
                    }
                    indices.push(i as u16);
                    if authored {
                        let n = w
                            .split('/')
                            .nth(2)
                            .and_then(|s| s.parse::<usize>().ok())
                            .and_then(|n| n.checked_sub(1))
                            .filter(|&n| n < normals.len())
                            .ok_or("Invalid authored normal index")?;
                        corner.push(n as u16);
                    }
                    total += 1;
                }
                if indices.len() < 3 {
                    return Err("Face needs at least three vertices");
                }
                faces.push(Face {
                    material: role,
                    indices,
                });
                if authored {
                    corners.push(corner);
                }
            }
            Some("o") => {
                if authored {
                    role = material(words.next().unwrap_or(""));
                }
            }
            // Geometry-only import: never resolve any filename or external URI.
            Some("vt" | "vn" | "g" | "s" | "mtllib" | "usemtl") | None => (),
            _ => return Err("Unsupported OBJ directive"),
        }
    }
    if faces.is_empty() {
        return Err("No polygonal geometry");
    }
    // Normalize based on referenced vertices only; a discarded helper point
    // cannot shrink the otherwise visible model. Scale first to avoid overflow
    // when subtracting opposite very large coordinates.
    let mut used = vec![false; input.len()];
    for idx in faces.iter().flat_map(|f| f.indices.iter()) {
        used[*idx as usize] = true;
    }
    let max = input
        .iter()
        .zip(&used)
        .filter(|(_, u)| **u)
        .flat_map(|(p, _)| p)
        .map(|v| v.abs())
        .fold(0., f64::max);
    if !max.is_finite() || max == 0. {
        return Err("Empty geometry bounds");
    }
    let mut points = Vec::new();
    let mut remap = vec![0u16; input.len()];
    for (i, p) in input.into_iter().enumerate() {
        if used[i] {
            remap[i] = points.len() as u16;
            points.push(p.map(|v| v / max));
        }
    }
    let center: Vec3 = std::array::from_fn(|i| {
        let min = points.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min);
        let max = points
            .iter()
            .map(|p| p[i])
            .fold(f64::NEG_INFINITY, f64::max);
        (min + max) * 0.5
    });
    for p in &mut points {
        *p = std::array::from_fn(|i| p[i] - center[i]);
    }
    let radius = points
        .iter()
        .map(|p| p.iter().map(|v| v * v).sum::<f64>().sqrt())
        .fold(0., f64::max);
    if !radius.is_finite() || radius <= f64::EPSILON {
        return Err("Empty geometry bounds");
    }
    let vertices = points
        .into_iter()
        .map(|p| p.map(|v| (v / radius * TARGET_RADIUS * QUANT).round() as i16))
        .collect();
    for f in &mut faces {
        for index in &mut f.indices {
            *index = remap[*index as usize];
        }
    }
    let smooth = authored.then_some(AuthoredNormals { normals, corners });
    Mesh::validate(
        MeshData {
            vertices,
            faces,
            smooth,
        },
        !authored,
    )
}
fn plain(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    m.is_file() && !m.file_type().is_symlink()
}
pub(super) fn load(path: &Path) -> Result<Model, &'static str> {
    use crate::pages::protocols::local_path;
    if !local_path(path)
        || !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("obj"))
        || !path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| !s.contains(':'))
        || !fs::symlink_metadata(path).is_ok_and(|m| plain(&m) && m.len() <= MAX_FILE as u64)
        || !path.canonicalize().is_ok_and(|p| local_path(&p))
    {
        return Err("Choose a local, regular OBJ file");
    }
    let file = fs::File::open(path).map_err(|_| "Cannot open OBJ")?;
    if !file
        .metadata()
        .is_ok_and(|m| plain(&m) && m.len() <= MAX_FILE as u64)
    {
        return Err("OBJ file too large or invalid");
    }
    let mut text = String::new();
    file.take(MAX_FILE as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| "Invalid UTF-8 OBJ")?;
    Ok(Model::Custom(parse_obj(&text, false)?))
}
#[cfg(test)]
mod tests {
    use super::*;
    const TRI: &str = "v -3 0 0\nv 3 0 0\nv 0 3 2\nf 1 2 3\n";
    #[test]
    fn bundled_model_is_fully_contained_and_material_roles_are_distinct() {
        let mesh = Model::Watch.mesh().unwrap();
        assert_eq!(mesh.vertices().count(), 3756);
        assert_eq!(mesh.faces().len(), 3046);
        let smooth = mesh.smooth().unwrap();
        assert_eq!(smooth.directions().count(), 3088);
        assert_eq!(smooth.corners.len(), mesh.faces().len());
        assert!(
            mesh.faces()
                .iter()
                .zip(&smooth.corners)
                .any(|(f, n)| { f.material == 1 && n.iter().any(|index| *index != n[0]) }),
            "the authored titanium shell must actually have interpolable corner normals"
        );
        for material in 1..MATERIAL_COUNT as u8 {
            assert!(mesh.faces().iter().any(|f| f.material == material));
        }
        for p in mesh.vertices() {
            assert!(p.iter().map(|x| x * x).sum::<f64>().sqrt() <= TARGET_RADIUS + 0.001);
        }
    }
    #[test]
    fn authored_watch_thickness_preserves_circular_crown_and_connected_layers() {
        // OBJ vertices are in millimeters before the display normalization.
        // Guard the physical design, not a screen-space scale or camera trick.
        let obj = include_str!("../../../../../assets/models/orientation/smartwatch.obj");
        let mut bounds = std::collections::BTreeMap::<&str, (Vec3, Vec3)>::new();
        let mut object = "";
        for line in obj.lines() {
            if let Some(name) = line.strip_prefix("o ") {
                object = name;
            }
            if let Some(rest) = line.strip_prefix("v ") {
                let values = rest
                    .split_whitespace()
                    .map(|v| v.parse::<f64>().unwrap())
                    .collect::<Vec<_>>();
                let (lo, hi) = bounds
                    .entry(object)
                    .or_insert(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]));
                for k in 0..3 {
                    lo[k] = lo[k].min(values[k]);
                    hi[k] = hi[k].max(values[k]);
                }
            }
        }
        let min_z = bounds
            .values()
            .map(|(lo, _)| lo[2])
            .fold(f64::INFINITY, f64::min);
        let max_z = bounds
            .values()
            .map(|(_, hi)| hi[2])
            .fold(f64::NEG_INFINITY, f64::max);
        assert!((8.85..=9.15).contains(&(max_z - min_z)));
        let (lo, hi) = bounds["body"];
        assert!((hi[2] - lo[2] - 5.9).abs() < 0.001);
        let (lo, hi) = bounds["crown"];
        let (dy, dz) = (hi[1] - lo[1], hi[2] - lo[2]);
        assert!((5.3..=5.6).contains(&dy));
        assert!((dy - dz).abs() < 0.001, "crown must remain circular");
        let (lo, hi) = bounds["glass"];
        assert!((hi[2] - lo[2] - 1.54).abs() < 0.001);
        let overlap = |a: &str, b: &str| {
            let (al, ah) = bounds[a];
            let (bl, bh) = bounds[b];
            assert!(
                ah[2].min(bh[2]) > al[2].max(bl[2]),
                "floating layer {a}/{b}"
            );
        };
        for (a, b) in [
            ("body", "bezel"),
            ("bezel", "glass"),
            ("glass", "face_top"),
            ("glass", "face_bottom"),
            ("face_top", "time_0_left"),
            ("face_bottom", "time_2"),
            ("body", "back"),
            ("back", "back_glass"),
            ("back_glass", "sensor_core"),
            ("back_glass", "optical_0"),
        ] {
            overlap(a, b);
        }
    }
    #[test]
    fn authored_watch_middle_frame_has_continuous_convex_barrel() {
        let obj = include_str!("../../../../../assets/models/orientation/smartwatch.obj");
        let mut body = false;
        let mut profile = std::collections::BTreeMap::<i32, f64>::new();
        for line in obj.lines() {
            if let Some(name) = line.strip_prefix("o ") {
                body = name == "body";
            }
            if body && let Some(rest) = line.strip_prefix("v ") {
                let v = rest
                    .split_whitespace()
                    .map(|n| n.parse::<f64>().unwrap())
                    .collect::<Vec<_>>();
                let z = (v[2] * 100000.).round() as i32;
                let x = profile.entry(z).or_insert(0.0);
                *x = x.max(v[0].abs());
            }
        }
        let profile = profile.into_iter().collect::<Vec<_>>();
        assert_eq!(profile.len(), 23);
        let (middle, &(z, radius)) = profile
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.1.total_cmp(&b.1.1))
            .unwrap();
        assert_eq!(radius, 19.5);
        assert!((z as f64 / 100000.).abs() <= 0.2);
        assert!(profile[..=middle].windows(2).all(|p| p[1].1 > p[0].1));
        assert!(profile[middle..].windows(2).all(|p| p[1].1 < p[0].1));
        // The mid-wall itself tapers, not just the top and bottom chamfer.
        let lower = profile
            .iter()
            .find(|(z, _)| (-235000..=-225000).contains(z))
            .unwrap()
            .1;
        let upper = profile
            .iter()
            .find(|(z, _)| (205000..=220000).contains(z))
            .unwrap()
            .1;
        assert!((0.5..=0.8).contains(&(radius - lower)));
        assert!((0.5..=0.8).contains(&(radius - upper)));
    }
    #[test]
    fn authored_watch_body_glass_joint_has_shared_position_and_tangent() {
        let obj = include_str!("../../../../../assets/models/orientation/smartwatch.obj");
        let mut object = "";
        let mut profiles = std::collections::BTreeMap::<(&str, i32), [f64; 2]>::new();
        for line in obj.lines() {
            if let Some(name) = line.strip_prefix("o ") {
                object = name;
            }
            if matches!(object, "body" | "bezel" | "glass")
                && let Some(rest) = line.strip_prefix("v ")
            {
                let v = rest
                    .split_whitespace()
                    .map(|n| n.parse::<f64>().unwrap())
                    .collect::<Vec<_>>();
                let z = (v[2] * 100000.).round() as i32;
                let r = profiles.entry((object, z)).or_insert([0.; 2]);
                for axis in 0..2 {
                    r[axis] = r[axis].max(v[axis].abs());
                }
            }
        }
        // Body, silver join and glass share one sampled chord in both X and
        // Y. Position and slope coincide at the material boundaries rather
        // than hiding an actual step with paint or antialiasing.
        let radius = |name, z| profiles[&(name, z)];
        let body_end = radius("body", 270000);
        let bezel_start = radius("bezel", 270000);
        let bezel_end = radius("bezel", 277000);
        let glass_start = radius("glass", 277000);
        assert_eq!(body_end, bezel_start);
        assert_eq!(bezel_end, glass_start);
        for axis in 0..2 {
            let slope = (body_end[axis] - radius("body", 260000)[axis]) / 0.10;
            let bezel_slope = (bezel_end[axis] - bezel_start[axis]) / 0.07;
            let glass_slope = (radius("glass", 285000)[axis] - glass_start[axis]) / 0.08;
            assert!((slope - bezel_slope).abs() < 0.0001);
            assert!((slope - glass_slope).abs() < 0.0001);
            // The overlap rings are hidden 0.10 mm inside the same outline;
            // no silver rim or black glass sticks out beyond the other.
            let line_at = |z: f64| body_end[axis] + (z - 2.70) * slope;
            for (part, z_key, z) in [
                ("bezel", 266000, 2.66),
                ("glass", 275000, 2.75),
                ("bezel", 280000, 2.80),
            ] {
                assert!((line_at(z) - radius(part, z_key)[axis] - 0.10).abs() < 0.0001);
            }
        }
        let (lo, hi) = (radius("glass", 429000), radius("glass", 429000));
        assert!((lo[0] * 2. - 34.9).abs() < 0.0001 && (hi[1] * 2. - 40.9).abs() < 0.0001);
    }
    #[test]
    fn authored_watch_rear_sensor_island_is_low_smooth_and_flush() {
        let obj = include_str!("../../../../../assets/models/orientation/smartwatch.obj");
        let mut object = "";
        let mut radii = std::collections::BTreeMap::<(&str, i32), f64>::new();
        let mut z_ranges = std::collections::BTreeMap::<&str, (f64, f64)>::new();
        for line in obj.lines() {
            if let Some(name) = line.strip_prefix("o ") {
                object = name;
            }
            if let Some(rest) = line.strip_prefix("v ") {
                let v = rest
                    .split_whitespace()
                    .map(|n| n.parse::<f64>().unwrap())
                    .collect::<Vec<_>>();
                let z = (v[2] * 100000.).round() as i32;
                let r = radii.entry((object, z)).or_insert(0.);
                *r = r.max(v[0].hypot(v[1]));
                let range = z_ranges
                    .entry(object)
                    .or_insert((f64::INFINITY, f64::NEG_INFINITY));
                range.0 = range.0.min(v[2]);
                range.1 = range.1.max(v[2]);
            }
        }
        let radius = |name, z| radii[&(name, z)];
        let back_z = z_ranges["body"].0;
        let lowest = z_ranges["sensor_core"].0;
        assert!((lowest + 4.64).abs() < 0.00001);
        assert!((back_z - lowest - 1.44).abs() < 0.00001);
        assert!((radius("back", -320000) - 12.5).abs() < 0.00001);
        // No stack of exposed vertical rims: shoulder radius decreases
        // continuously as the island projects out from the flat back.
        let rings = radii
            .iter()
            .filter(|((part, z), _)| *part == "back" && *z <= -320000)
            .map(|(_, r)| *r)
            .collect::<Vec<_>>();
        assert!(rings.windows(2).all(|w| w[1] > w[0]));
        let ceramic = radius("back", -452000);
        let cover = radius("back_glass", -452000);
        assert!((ceramic - cover).abs() < 0.00001);
        let ceramic_slope = (radius("back", -449000) - ceramic) / 0.03;
        let glass_slope = (cover - radius("back_glass", -463000)) / 0.11;
        assert!((ceramic_slope - glass_slope).abs() < 0.001);
        assert!(radius("back_glass", -449500) < cover + glass_slope * 0.025 - 0.1);
        // Optical dots barely break the smooth glass plane, with no separate
        // 0.2–0.3 mm raised lenses or additional protruding sensor caps.
        let glass_z = z_ranges["back_glass"].0;
        for part in [
            "sensor_core",
            "optical_0",
            "optical_1",
            "optical_2",
            "optical_3",
        ] {
            let (lo, hi) = z_ranges[part];
            assert!((glass_z - lo - 0.01).abs() < 0.00001 && hi > glass_z);
        }
    }
    #[test]
    fn custom_geometry_roundtrips_without_filename_or_external_dependency() {
        let obj = format!("mtllib https://invalid.example/texture.mtl\no body\n{TRI}");
        let model = Model::Custom(parse_obj(&obj, false).unwrap());
        let json = serde_json::to_string(&model).unwrap();
        assert!(!json.contains("http") && !json.contains("mtllib"));
        assert_eq!(model, serde_json::from_str(&json).unwrap());
        assert_eq!(model.mesh().unwrap().faces()[0].material, 0);
        assert!(model.mesh().unwrap().smooth().is_none());
        assert_eq!(
            parse_obj(
                "v 0 0 0\nv 1 0 0\nv 0 1 0\nf -3/-1/-1 -2/-1/-1 -1/-1/-1",
                false
            )
            .unwrap()
            .faces()
            .len(),
            1
        );
    }
    #[test]
    fn invalid_and_unbounded_geometry_is_rejected() {
        for text in [
            "v NaN 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3",
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 4",
            "v 0 0 0\nv 1 0 0\nv 2 0 0\nf 1 2 3",
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 1 3",
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 0 2 3",
            "v 0 0 0\nv 1 0 0\nv 0 1 0\ncall other.obj\nf 1 2 3",
        ] {
            assert!(parse_obj(text, false).is_err(), "{text}");
        }
        assert!(parse_obj(&"v 0 0 0\n".repeat(MAX_VERTICES + 1), false).is_err());
        assert!(parse_obj(&format!("{TRI}{}", "f 1 2 3\n".repeat(MAX_FACES)), false).is_err());
        assert!(parse_obj(&" ".repeat(MAX_FILE + 1), false).is_err());
        let mesh = parse_obj(TRI, false).unwrap();
        let mut bytes = mesh.pack();
        bytes.pop();
        assert!(Mesh::unpack(&bytes).is_err());
        let mut bytes = mesh.pack();
        bytes.extend_from_slice(&[0]);
        assert!(Mesh::unpack(&bytes).is_err());
    }
    #[test]
    fn file_selection_rejects_non_obj_and_keeps_data_after_removal() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("piece.obj");
        fs::write(&p, TRI).unwrap();
        let m = load(&p).unwrap();
        fs::remove_file(p).unwrap();
        assert!(m.mesh().is_some());
        let p = dir.path().join("piece.txt");
        fs::write(&p, TRI).unwrap();
        assert!(load(&p).is_err());
    }
}
