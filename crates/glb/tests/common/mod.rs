//! GLB testleri için ortak yardımcılar.

#![allow(dead_code)]

use naso_glb::Texture;
use naso_mesh::{TriMesh, Vec2, Vec3};

/// Geçerli PNG olmayan küçük sahte görüntü baytları (PNG imzasıyla başlar).
pub const PNG_BYTES: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R',
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00,
];

/// Gömülü doku örneği.
pub fn texture() -> Texture {
    Texture {
        mime_type: "image/png".to_string(),
        bytes: PNG_BYTES.to_vec(),
    }
}

/// Birim vektöre normalize eder; sıfır vektörü olduğu gibi bırakır.
pub fn normalize(vector: Vec3) -> Vec3 {
    let length = (vector[0] * vector[0] + vector[1] * vector[1] + vector[2] * vector[2]).sqrt();
    if length > 0.0 {
        [vector[0] / length, vector[1] / length, vector[2] / length]
    } else {
        [0.0; 3]
    }
}

/// 8 köşeli, 12 yüzlü küp; normaller ve UV'ler dolu.
pub fn cube() -> TriMesh {
    let positions: Vec<Vec3> = vec![
        [-0.5, -0.5, -0.5],
        [0.5, -0.5, -0.5],
        [0.5, 0.5, -0.5],
        [-0.5, 0.5, -0.5],
        [-0.5, -0.5, 0.5],
        [0.5, -0.5, 0.5],
        [0.5, 0.5, 0.5],
        [-0.5, 0.5, 0.5],
    ];
    let faces: Vec<[u32; 3]> = vec![
        [0, 2, 1],
        [0, 3, 2],
        [4, 5, 6],
        [4, 6, 7],
        [0, 1, 5],
        [0, 5, 4],
        [3, 7, 6],
        [3, 6, 2],
        [0, 4, 7],
        [0, 7, 3],
        [1, 2, 6],
        [1, 6, 5],
    ];
    let normals: Vec<Vec3> = positions
        .iter()
        .map(|&position| normalize(position))
        .collect();
    let uvs: Vec<Vec2> = positions
        .iter()
        .map(|position| [position[0] + 0.5, position[1] + 0.5])
        .collect();

    let mut mesh = TriMesh::new(positions, faces).expect("küp geçerli olmalı");
    mesh.normals = Some(normals);
    mesh.uvs = Some(uvs);
    mesh
}

/// Sabit tohumlu basit doğrusal eşlemeli üreteç.
pub struct Lcg(u64);

impl Lcg {
    /// Tohumla yeni üreteç.
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// `[0, 1)` aralığında sözde rastgele sayı.
    pub fn next_f64(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 11) as f64) / ((1_u64 << 53) as f64)
    }
}

/// `rows x cols` köşeli, hafif gürültülü ızgara mesh; normaller ve UV'ler dolu.
pub fn grid_mesh(rows: usize, cols: usize) -> TriMesh {
    assert!(rows > 1 && cols > 1);
    let mut lcg = Lcg::new(0x5EED_1234);
    let mut positions = Vec::with_capacity(rows * cols);
    let mut uvs = Vec::with_capacity(rows * cols);

    for row in 0..rows {
        for col in 0..cols {
            let u = col as f64 / (cols - 1) as f64;
            let v = row as f64 / (rows - 1) as f64;
            let jitter = (lcg.next_f64() - 0.5) * 0.002;
            positions.push([u, v, jitter]);
            uvs.push([u, v]);
        }
    }

    let mut faces = Vec::with_capacity((rows - 1) * (cols - 1) * 2);
    for row in 0..rows - 1 {
        for col in 0..cols - 1 {
            let a = (row * cols + col) as u32;
            let b = a + 1;
            let d = ((row + 1) * cols + col) as u32;
            let e = d + 1;
            faces.push([a, b, e]);
            faces.push([a, e, d]);
        }
    }

    let mut mesh = TriMesh::new(positions, faces).expect("ızgara geçerli olmalı");
    mesh.uvs = Some(uvs);
    let normals = mesh.compute_vertex_normals();
    mesh.normals = Some(normals);
    mesh
}

/// JSON'dan (BIN'siz) GLB kabı üretir.
pub fn glb_with_json(json: &str) -> Vec<u8> {
    glb_with_json_and_bin(json, &[])
}

/// JSON ve isteğe bağlı BIN içeriğinden GLB kabı üretir.
pub fn glb_with_json_and_bin(json: &str, binary: &[u8]) -> Vec<u8> {
    const MAGIC: u32 = 0x4654_6C67;
    const CHUNK_JSON: u32 = 0x4E4F_534A;
    const CHUNK_BIN: u32 = 0x004E_4942;

    let mut json_chunk = json.as_bytes().to_vec();
    while !json_chunk.len().is_multiple_of(4) {
        json_chunk.push(b' ');
    }
    let mut bin_chunk = binary.to_vec();
    while !bin_chunk.len().is_multiple_of(4) {
        bin_chunk.push(0);
    }

    let total = 12
        + 8
        + json_chunk.len()
        + if bin_chunk.is_empty() {
            0
        } else {
            8 + bin_chunk.len()
        };
    let mut bytes = Vec::with_capacity(total);
    bytes.extend_from_slice(&MAGIC.to_le_bytes());
    bytes.extend_from_slice(&2_u32.to_le_bytes());
    bytes.extend_from_slice(&(total as u32).to_le_bytes());
    bytes.extend_from_slice(&(json_chunk.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&CHUNK_JSON.to_le_bytes());
    bytes.extend_from_slice(&json_chunk);
    if !bin_chunk.is_empty() {
        bytes.extend_from_slice(&(bin_chunk.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&CHUNK_BIN.to_le_bytes());
        bytes.extend_from_slice(&bin_chunk);
    }
    bytes
}

/// Üç köşeli, 36 baytlık BIN içeriği (3 x VEC3 FLOAT).
pub fn triangle_bin() -> Vec<u8> {
    let values: [f32; 9] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}
