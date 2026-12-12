use naso_contracts::{FaceBox, IngestedPhoto};

pub(crate) struct Quality {
    pub(crate) mean_luma: f64,
    pub(crate) clipped_fraction: f64,
    pub(crate) sharpness: f64,
    pub(crate) face_px: f64,
}

pub(crate) fn measure(photo: &IngestedPhoto, bbox: FaceBox) -> Option<Quality> {
    let width = photo.info.width as usize;
    let height = photo.info.height as usize;
    let expected = width.checked_mul(height)?.checked_mul(3)?;
    if width == 0
        || height == 0
        || photo.rgb.len() != expected
        || ![bbox.x_min, bbox.y_min, bbox.x_max, bbox.y_max]
            .iter()
            .all(|v| v.is_finite())
    {
        return None;
    }
    // Dışa yuvarlanan piksel aralığı görüntü sınırlarına kırpılır.
    let x0 = f64::from(bbox.x_min).floor().clamp(0.0, width as f64) as usize;
    let y0 = f64::from(bbox.y_min).floor().clamp(0.0, height as f64) as usize;
    let x1 = f64::from(bbox.x_max).ceil().clamp(0.0, width as f64) as usize;
    let y1 = f64::from(bbox.y_max).ceil().clamp(0.0, height as f64) as usize;
    let w = x1.checked_sub(x0)?;
    let h = y1.checked_sub(y0)?;
    if w < 3 || h < 3 || bbox.x_max <= bbox.x_min || bbox.y_max <= bbox.y_min {
        return None;
    }
    let scale = (256.0 / w.max(h) as f64).min(1.0);
    // İç Laplacian pikselleri için her kenar en az üçtür; kaynak büyütülmez.
    let dw = ((w as f64 * scale).round() as usize).max(3);
    let dh = ((h as f64 * scale).round() as usize).max(3);
    let mut gray = vec![0.0; dw * dh];
    let mut row = vec![0.0; w];
    let mut sum = 0.0;
    let mut clipped = 0usize;
    let mut first_y = 0usize;
    for y in 0..h {
        for (x, value) in row.iter_mut().enumerate() {
            let i = ((y0 + y) * width + x0 + x) * 3;
            let luma = 0.299 * f64::from(photo.rgb[i])
                + 0.587 * f64::from(photo.rgb[i + 1])
                + 0.114 * f64::from(photo.rgb[i + 2]);
            sum += luma;
            clipped += usize::from(luma >= 250.0);
            *value = luma;
        }
        accumulate_row(&mut gray, &row, y, w, h, dw, dh, &mut first_y);
    }
    normalize(&mut gray, w, h, dw, dh);
    let count = (w * h) as f64;
    let mut n = 0.0;
    let mut mean = 0.0;
    let mut m2 = 0.0;
    for y in 1..dh - 1 {
        for x in 1..dw - 1 {
            let i = y * dw + x;
            let lap = gray[i - 1] + gray[i + 1] + gray[i - dw] + gray[i + dw] - 4.0 * gray[i];
            n += 1.0;
            let delta = lap - mean;
            mean += delta / n;
            m2 += delta * (lap - mean);
        }
    }
    Some(Quality {
        mean_luma: sum / count,
        clipped_fraction: clipped as f64 / count,
        sharpness: m2 / n,
        face_px: w.max(h) as f64,
    })
}

// Her hedef pikselin kapladığı kaynak alanını kesirli kenarlarla ortalar.
#[allow(clippy::too_many_arguments)]
fn accumulate_row(
    dst: &mut [f64],
    row: &[f64],
    y: usize,
    w: usize,
    h: usize,
    dw: usize,
    dh: usize,
    first_y: &mut usize,
) {
    let sx = w as f64 / dw as f64;
    let sy = h as f64 / dh as f64;
    while *first_y < dh && ((*first_y + 1) as f64 * sy).min(h as f64) <= y as f64 {
        *first_y += 1;
    }
    let mut target_y = *first_y;
    while target_y < dh && (target_y as f64 * sy) < (y + 1) as f64 {
        let top = target_y as f64 * sy;
        let bottom = ((target_y + 1) as f64 * sy).min(h as f64);
        let wy = (bottom.min((y + 1) as f64) - top.max(y as f64)).max(0.0);
        for x in 0..dw {
            let left = x as f64 * sx;
            let right = ((x + 1) as f64 * sx).min(w as f64);
            for (i, value) in row
                .iter()
                .enumerate()
                .take((right.ceil() as usize).min(w))
                .skip(left.floor() as usize)
            {
                let wx = (right.min((i + 1) as f64) - left.max(i as f64)).max(0.0);
                dst[target_y * dw + x] += value * wx * wy;
            }
        }
        target_y += 1;
    }
}

fn normalize(dst: &mut [f64], w: usize, h: usize, dw: usize, dh: usize) {
    let sx = w as f64 / dw as f64;
    let sy = h as f64 / dh as f64;
    for y in 0..dh {
        let top = y as f64 * sy;
        let bottom = ((y + 1) as f64 * sy).min(h as f64);
        for x in 0..dw {
            let left = x as f64 * sx;
            let right = ((x + 1) as f64 * sx).min(w as f64);
            dst[y * dw + x] /= (right - left) * (bottom - top);
        }
    }
}

#[cfg(test)]
fn area_resize(src: &[f64], w: usize, h: usize, dw: usize, dh: usize) -> Vec<f64> {
    let sx = w as f64 / dw as f64;
    let sy = h as f64 / dh as f64;
    let mut dst = vec![0.0; dw * dh];
    for y in 0..dh {
        let top = y as f64 * sy;
        let bottom = ((y + 1) as f64 * sy).min(h as f64);
        for x in 0..dw {
            let left = x as f64 * sx;
            let right = ((x + 1) as f64 * sx).min(w as f64);
            let mut sum = 0.0;
            for j in top.floor() as usize..(bottom.ceil() as usize).min(h) {
                let wy = (bottom.min((j + 1) as f64) - top.max(j as f64)).max(0.0);
                for i in left.floor() as usize..(right.ceil() as usize).min(w) {
                    let wx = (right.min((i + 1) as f64) - left.max(i as f64)).max(0.0);
                    sum += src[j * w + i] * wx * wy;
                }
            }
            dst[y * dw + x] = sum / ((right - left) * (bottom - top));
        }
    }
    dst
}

#[cfg(test)]
#[path = "quality_tests.rs"]
mod tests;
