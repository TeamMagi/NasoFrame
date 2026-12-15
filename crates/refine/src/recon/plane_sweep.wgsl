// Plane-sweep stereo (CpuPlaneSweep ile aynı algoritma, f32).
//
// Üç compute aşaması:
//   pixel_info : piksel başına referans pencere ortalaması/normu ve geçerlilik
//   costs      : (piksel, ofset düzlemi) başına komşular arası birleşik maliyet
//   select     : piksel başına en iyi düzlem, güven, parabol alt-adım
//
// WGSL'de NaN/Inf'e güvenilmez: geçersiz maliyet 1e30, "sonsuz" 1e30 ile temsil edilir.

struct Params {
    w: u32,
    h: u32,
    hw: u32,
    side: u32,
    nd: u32,
    half: u32,
    n_nbr: u32,
    kept: u32,
    row0: u32,
    rows: u32,
    excl: u32,
    pad0: u32,
    step: f32,
    min_var: f32,
    min_conf: f32,
    pad1: f32,
    intr: vec4<f32>,
}

struct Nbr {
    off: u32,
    w: u32,
    h: u32,
    pad: u32,
    intr: vec4<f32>,
    r0: vec4<f32>,
    r1: vec4<f32>,
    r2: vec4<f32>,
    t: vec4<f32>,
}

@group(0) @binding(0) var<uniform> P: Params;
@group(0) @binding(1) var<storage, read> nbrs: array<Nbr>;
@group(0) @binding(2) var<storage, read> ref_img: array<f32>;
@group(0) @binding(3) var<storage, read> nbr_img: array<f32>;
// (öncül z, öncül normal xyz); z <= 0 = öncül yok.
@group(0) @binding(4) var<storage, read> prior: array<vec4<f32>>;
// (pencere ortalaması, pencere normu, geçerli, 0)
@group(0) @binding(5) var<storage, read_write> info: array<vec4<f32>>;
@group(0) @binding(6) var<storage, read_write> comb: array<f32>;
// (derinlik, güven); derinlik 0 = yok.
@group(0) @binding(7) var<storage, read_write> outp: array<vec2<f32>>;

const INVALID: f32 = 1e30;
const MAX_NBR: u32 = 16u;

fn flat_index(gid: vec3<u32>, nwg: vec3<u32>) -> u32 {
    return gid.y * nwg.x * 64u + gid.x;
}

@compute @workgroup_size(64)
fn pixel_info(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(num_workgroups) nwg: vec3<u32>,
) {
    let idx = flat_index(gid, nwg);
    if idx >= P.w * P.h {
        return;
    }
    let x = idx % P.w;
    let y = idx / P.w;
    let hw = P.hw;
    var res = vec4<f32>(0.0);
    if y >= hw && y + hw < P.h && x >= hw && x + hw < P.w && prior[idx].x > 0.0 {
        let side = P.side;
        let nw = f32(side * side);
        var mean = 0.0;
        for (var j = 0u; j < side; j++) {
            let row = (y + j - hw) * P.w + x - hw;
            for (var i = 0u; i < side; i++) {
                mean += ref_img[row + i];
            }
        }
        mean = mean / nw;
        var ss = 0.0;
        for (var j = 0u; j < side; j++) {
            let row = (y + j - hw) * P.w + x - hw;
            for (var i = 0u; i < side; i++) {
                let a = ref_img[row + i] - mean;
                ss += a * a;
            }
        }
        if !(ss / nw < P.min_var || ss <= 1e-12) {
            res = vec4<f32>(mean, sqrt(ss), 1.0, 0.0);
        }
    }
    info[idx] = res;
}

fn nbr_cost(
    nb: Nbr,
    x: u32,
    y: u32,
    z: f32,
    mean: f32,
    norm_a: f32,
    nrm: vec3<f32>,
    nd0: f32,
    slant_ok: bool,
) -> f32 {
    let hw = P.hw;
    let side = P.side;
    let fx = P.intr.x;
    let fy = P.intr.y;
    let cx = P.intr.z;
    let cy = P.intr.w;
    let wmax = f32(nb.w - 1u);
    let hmax = f32(nb.h - 1u);
    var sb = 0.0;
    var sbb = 0.0;
    var sab = 0.0;
    for (var j = 0u; j < side; j++) {
        let yy = i32(y) + i32(j) - i32(hw);
        let ry = (f32(yy) + 0.5 - cy) / fy;
        let row = u32(yy) * P.w + x - hw;
        for (var i = 0u; i < side; i++) {
            let xx = i32(x) + i32(i) - i32(hw);
            let dx = (f32(xx) + 0.5 - cx) / fx;
            let dy = ry;
            let nn = nrm.x * dx + nrm.y * dy + nrm.z;
            var rho = 1.0;
            if slant_ok && abs(nn) > 1e-6 {
                rho = clamp(nd0 / nn, 0.5, 2.0);
            }
            let m0 = rho * (nb.r0.x * dx + nb.r0.y * dy + nb.r0.z);
            let m1 = rho * (nb.r1.x * dx + nb.r1.y * dy + nb.r1.z);
            let m2 = rho * (nb.r2.x * dx + nb.r2.y * dy + nb.r2.z);
            let x2 = z * m2 + nb.t.z;
            if x2 <= 1e-4 {
                return INVALID;
            }
            let inv = 1.0 / x2;
            let u = nb.intr.x * (z * m0 + nb.t.x) * inv + nb.intr.z - 0.5;
            let v = nb.intr.y * (z * m1 + nb.t.y) * inv + nb.intr.w - 0.5;
            if !(u >= 0.0 && v >= 0.0) {
                return INVALID;
            }
            if u >= wmax || v >= hmax {
                return INVALID;
            }
            let x0 = u32(u);
            let y0 = u32(v);
            let fu = u - f32(x0);
            let fv = v - f32(y0);
            let i0 = nb.off + y0 * nb.w + x0;
            let top = nbr_img[i0] * (1.0 - fu) + nbr_img[i0 + 1u] * fu;
            let bot = nbr_img[i0 + nb.w] * (1.0 - fu) + nbr_img[i0 + nb.w + 1u] * fu;
            let b = top * (1.0 - fv) + bot * fv;
            let am = ref_img[row + i] - mean;
            sb += b;
            sbb += b * b;
            sab += am * b;
        }
    }
    let n = f32(side * side);
    let var_b = sbb - sb * sb / n;
    if var_b < 1e-6 {
        return 1.0;
    }
    return 1.0 - sab / (norm_a * sqrt(var_b));
}

@compute @workgroup_size(64)
fn costs(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(num_workgroups) nwg: vec3<u32>,
) {
    let t = flat_index(gid, nwg);
    let nd = P.nd;
    if t >= P.rows * P.w * nd {
        return;
    }
    let k = t % nd;
    let pl = t / nd;
    let x = pl % P.w;
    let y = P.row0 + pl / P.w;
    let pidx = y * P.w + x;
    let pin = info[pidx];
    if pin.z < 0.5 {
        return;
    }
    let pr = prior[pidx];
    let zp = pr.x;
    let nrm = pr.yzw;
    let fx = P.intr.x;
    let fy = P.intr.y;
    let d0x = (f32(x) + 0.5 - P.intr.z) / fx;
    let d0y = (f32(y) + 0.5 - P.intr.w) / fy;
    let d0n = sqrt(d0x * d0x + d0y * d0y + 1.0);
    let nd0 = nrm.x * d0x + nrm.y * d0y + nrm.z;
    let slant_ok = abs(nd0) / d0n >= 0.3;
    let z = zp + (f32(k) - f32(P.half)) * P.step;

    var tmp: array<f32, 16>;
    var cnt = 0u;
    for (var n = 0u; n < P.n_nbr; n++) {
        let c = nbr_cost(nbrs[n], x, y, z, pin.x, pin.y, nrm, nd0, slant_ok);
        if c < 1e29 {
            tmp[cnt] = c;
            cnt += 1u;
        }
    }
    var res = 2.0;
    if cnt >= P.kept {
        // Ekleme sıralaması (artan).
        for (var a = 1u; a < cnt; a++) {
            let key = tmp[a];
            var b = a;
            while b > 0u && tmp[b - 1u] > key {
                tmp[b] = tmp[b - 1u];
                b -= 1u;
            }
            tmp[b] = key;
        }
        var s = 0.0;
        for (var a = 0u; a < P.kept; a++) {
            s += tmp[a];
        }
        res = s / f32(P.kept);
    }
    comb[t] = res;
}

@compute @workgroup_size(64)
fn select_plane(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(num_workgroups) nwg: vec3<u32>,
) {
    let pl = flat_index(gid, nwg);
    if pl >= P.rows * P.w {
        return;
    }
    let nd = P.nd;
    let x = pl % P.w;
    let y = P.row0 + pl / P.w;
    let pidx = y * P.w + x;
    if info[pidx].z < 0.5 {
        return;
    }
    let base = pl * nd;
    var kb = 0u;
    var best = comb[base];
    for (var k = 1u; k < nd; k++) {
        let c = comb[base + k];
        if c < best {
            best = c;
            kb = k;
        }
    }
    if kb == 0u || kb + 1u >= nd {
        return;
    }
    if best >= 2.0 {
        return;
    }
    var second = INVALID;
    for (var k = 0u; k < nd; k++) {
        var dk = kb - k;
        if k > kb {
            dk = k - kb;
        }
        if dk <= P.excl {
            continue;
        }
        var left = INVALID;
        if k > 0u {
            left = comb[base + k - 1u];
        }
        var right = INVALID;
        if k + 1u < nd {
            right = comb[base + k + 1u];
        }
        let c = comb[base + k];
        if c <= left && c <= right {
            second = min(second, c);
        }
    }
    var ratio = 0.0;
    if second < 1e29 && second > 1e-6 {
        ratio = clamp(max(best, 0.0) / second, 0.0, 1.0);
    }
    let confidence = clamp(1.0 - best, 0.0, 1.0) * (1.0 - ratio);
    if confidence < P.min_conf {
        return;
    }
    let c0 = comb[base + kb - 1u];
    let c1 = comb[base + kb];
    let c2 = comb[base + kb + 1u];
    let denom = c0 - 2.0 * c1 + c2;
    var off = 0.0;
    if denom > 1e-9 {
        off = clamp(0.5 * (c0 - c2) / denom, -0.5, 0.5);
    }
    let z = prior[pidx].x + ((f32(kb) - f32(P.half)) + off) * P.step;
    if z > 0.0 {
        outp[pidx] = vec2<f32>(z, confidence);
    }
}
