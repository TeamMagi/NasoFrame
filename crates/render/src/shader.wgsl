// Dünya -> kamera (R, t) -> OpenCV pinhole -> NDC.
// wgpu NDC: x sağa, y yukarı, z [0, 1]. Piksel v aşağı olduğundan y çevrilir.

struct Uniforms {
    r0: vec4<f32>,
    r1: vec4<f32>,
    r2: vec4<f32>,
    // xyz: dünya -> kamera ötelemesi, w kullanılmaz.
    t: vec4<f32>,
    // x: fx, y: fy, z: cx, w: cy (piksel).
    intrinsics: vec4<f32>,
    // x: genişlik, y: yükseklik, z: near, w: far (metre).
    viewport: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) face_id: u32,
    @location(4) bary: vec3<f32>,
};

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) bary: vec3<f32>,
    @location(3) cam_z: f32,
    @location(4) @interpolate(flat) face_id: u32,
};

@vertex
fn vs_main(in: VertexIn) -> VertexOut {
    let p_cam = vec3<f32>(
        dot(u.r0.xyz, in.position) + u.t.x,
        dot(u.r1.xyz, in.position) + u.t.y,
        dot(u.r2.xyz, in.position) + u.t.z,
    );

    let z = p_cam.z;
    let u_px = u.intrinsics.x * p_cam.x / z + u.intrinsics.z;
    let v_px = u.intrinsics.y * p_cam.y / z + u.intrinsics.w;

    let ndc_x = 2.0 * u_px / u.viewport.x - 1.0;
    let ndc_y = 1.0 - 2.0 * v_px / u.viewport.y;
    // Lineer ve monoton: z = near -> 0, z = far -> 1.
    let ndc_z = (z - u.viewport.z) / (u.viewport.w - u.viewport.z);

    var out: VertexOut;
    // w = kamera z: GPU'nun perspektif-doğru enterpolasyonu (λ_i / z_i)
    // CPU'daki normalize edilmiş barycentric ile aynı sonucu verir.
    out.clip = vec4<f32>(ndc_x * z, ndc_y * z, ndc_z * z, z);
    out.normal = in.normal;
    out.uv = in.uv;
    out.bary = in.bary;
    out.cam_z = z;
    out.face_id = in.face_id;
    return out;
}

struct FragOut {
    @location(0) face_id: u32,
    @location(1) bary: vec4<f32>,
    @location(2) cam_z: f32,
    @location(3) normal: vec4<f32>,
    @location(4) uv: vec2<f32>,
};

@fragment
fn fs_main(in: VertexOut) -> FragOut {
    var out: FragOut;
    out.face_id = in.face_id;
    // Varsayılan perspektif-doğru enterpolasyon CPU'daki λ_i / z_i
    // normalizasyonuyla aynı sonucu verir.
    out.bary = vec4<f32>(in.bary, 1.0);
    out.cam_z = in.cam_z;

    let len = length(in.normal);
    if len > 0.0 {
        out.normal = vec4<f32>(in.normal / len, 1.0);
    } else {
        out.normal = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    out.uv = in.uv;
    return out;
}
