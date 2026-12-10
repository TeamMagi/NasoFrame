//! Sağ el model sistemi: +Y yukarı, +Z ileri (yüzün baktığı yön), +X kişinin solu.
//! Geometri metre; arayüz ve EditDocument mm/derece kullanır.
//! Sağ el kuralıyla yaw +Y etrafındadır: pozitif yaw yüzü kişinin soluna döndürür.
//! Pitch +X etrafındadır: pozitif pitch yüzü aşağı döndürür.
//! Roll +Z etrafındadır: pozitif roll başı kişinin sağ omzuna eğer.
//! Sol profil yaw yaklaşık -90, sağ profil +90; alttan görünüm pitch negatiftir.
//! Kamera OpenCV pinhole kuralındadır (docs/adr/0002): +x sağ, +y aşağı, +z ileri.
//! Dünya → kamera p_c = R p_w + t; u = fx x/z + cx, v = fy y/z + cy.
//! Piksel merkezi (i+0.5, j+0.5) konumundadır.

/// Bir metredeki milimetre sayısı.
pub const MM_PER_M: f64 = 1000.0;
/// Modelde kişinin solunu gösteren +X birim vektörü.
pub const MODEL_LEFT: [f64; 3] = [1.0, 0.0, 0.0];
/// Modelde yukarıyı gösteren +Y birim vektörü.
pub const MODEL_UP: [f64; 3] = [0.0, 1.0, 0.0];
/// Modelde yüzün baktığı +Z birim vektörü.
pub const MODEL_FORWARD: [f64; 3] = [0.0, 0.0, 1.0];
