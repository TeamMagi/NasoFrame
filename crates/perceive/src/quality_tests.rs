use super::*;
use crate::geometry_tests::photo;

fn bbox(size: f32) -> FaceBox {
    FaceBox {
        x_min: 0.0,
        y_min: 0.0,
        x_max: size,
        y_max: size,
    }
}

#[test]
fn luma_kirpma_ve_gecersiz_girdiler() {
    let mut p = photo(4, 4);
    p.rgb = [255, 0, 0].repeat(16);
    let q = measure(&p, bbox(10.0)).unwrap();
    assert!((q.mean_luma - 76.245).abs() < 1e-8);
    assert_eq!(q.face_px, 4.0);
    assert_eq!(q.sharpness, 0.0);
    assert_eq!(q.clipped_fraction, 0.0);
    p.rgb.fill(255);
    assert_eq!(measure(&p, bbox(4.0)).unwrap().clipped_fraction, 1.0);
    assert!(measure(&p, bbox(2.0)).is_none());
    assert!(measure(&p, bbox(-1.0)).is_none());
    assert!(measure(&p, bbox(f32::NAN)).is_none());
    p.rgb.pop();
    assert!(measure(&p, bbox(4.0)).is_none());
    assert!(measure(&photo(0, 4), bbox(4.0)).is_none());
    let outside = FaceBox {
        x_min: 5.0,
        y_min: 5.0,
        ..bbox(8.0)
    };
    assert!(measure(&photo(4, 4), outside).is_none());
}

#[test]
fn laplacian_pienennetaan_aluekeskiarvolla_eika_suurenneta() {
    let mut p = photo(512, 512);
    for y in 0..512usize {
        for x in 0..512usize {
            let value = if (x + y).is_multiple_of(2) { 64 } else { 192 };
            p.rgb[(y * 512 + x) * 3..(y * 512 + x) * 3 + 3].fill(value);
        }
    }
    // 2x2 blokların alan ortalaması sabittir; küçültme dokuyu kaldırır.
    assert!(measure(&p, bbox(512.0)).unwrap().sharpness < 1e-8);
    assert!(measure(&p, bbox(128.0)).unwrap().sharpness > 30.0);
    let reduced = area_resize(&[0.0, 60.0, 120.0], 3, 1, 2, 1);
    assert!((reduced[0] - 20.0).abs() < 1e-8);
    assert!((reduced[1] - 100.0).abs() < 1e-8);
}

#[test]
fn ince_bolgede_laplacian_icin_ic_pikseller_korunur() {
    let mut p = photo(1024, 3);
    p.rgb.fill(128);
    let q = measure(&p, bbox(1024.0)).unwrap();
    assert_eq!(q.face_px, 1024.0);
    assert!(q.sharpness < 1e-8);
    assert!((q.mean_luma - 128.0).abs() < 1e-8);
}

#[test]
fn satir_birikimi_eski_alan_ortalamasiyla_eslesir() {
    let (w, h, dw, dh) = (7, 5, 4, 3);
    let src: Vec<f64> = (0..w * h).map(|i| ((i * 37) % 251) as f64).collect();
    let expected = area_resize(&src, w, h, dw, dh);
    let mut actual = vec![0.0; dw * dh];
    let mut first_y = 0;
    for (y, row) in src.chunks_exact(w).enumerate() {
        accumulate_row(&mut actual, row, y, w, h, dw, dh, &mut first_y);
    }
    normalize(&mut actual, w, h, dw, dh);
    for (actual, expected) in actual.iter().zip(expected) {
        assert!((actual - expected).abs() < 1e-10);
    }
}
