#![allow(dead_code)]

use naso_mesh::TriMesh;
use naso_render::Camera;

/// Kimlik rotasyonlu, dünya = kamera koordinatlı test kamerası.
pub fn direct_camera(fx: f64, fy: f64, cx: f64, cy: f64, width: u32, height: u32) -> Camera {
    Camera {
        fx,
        fy,
        cx,
        cy,
        width,
        height,
        rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        translation: [0.0, 0.0, 0.0],
    }
}

/// `z` düzleminde, kameraya bakan (normal `-z`) 1x1 kare; iki üçgen.
pub fn square(z: f64) -> TriMesh {
    let positions = vec![
        [-0.5, -0.5, z],
        [0.5, -0.5, z],
        [0.5, 0.5, z],
        [-0.5, 0.5, z],
    ];
    TriMesh::new(positions, vec![[0, 2, 1], [0, 3, 2]]).expect("kare mesh geçerli")
}

/// Köşe UV'si `(x + 0.5, y + 0.5)` olan kare.
pub fn uv_square(z: f64) -> TriMesh {
    let mut mesh = square(z);
    mesh.uvs = Some(vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
    mesh
}

/// `[-1, 1]^3` küpü; 12 üçgen, dış normaller sağ el kuralıyla.
pub fn cube() -> TriMesh {
    let positions = vec![
        [-1.0, -1.0, -1.0],
        [1.0, -1.0, -1.0],
        [1.0, 1.0, -1.0],
        [-1.0, 1.0, -1.0],
        [-1.0, -1.0, 1.0],
        [1.0, -1.0, 1.0],
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, 1.0],
    ];
    let faces = vec![
        [0, 3, 2],
        [0, 2, 1],
        [4, 5, 6],
        [4, 6, 7],
        [0, 4, 7],
        [0, 7, 3],
        [1, 2, 6],
        [1, 6, 5],
        [0, 1, 5],
        [0, 5, 4],
        [3, 7, 6],
        [3, 6, 2],
    ];
    TriMesh::new(positions, faces).expect("küp mesh geçerli")
}
