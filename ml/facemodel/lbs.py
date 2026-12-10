"""FLAME tarzı doğrusal karma harmanlama (LBS) numpy referansı.

Rust tarafındaki ``naso-facemodel`` değerlendiricisinden bağımsız yazılmıştır;
matematik aynıdır ve ``make_parity_fixture.py`` ile üretilen referans çıktılar
Rust testinde 1e-9 m toleransla karşılaştırılır.

Adımlar (FLAME/SMPL standardı):

1. ``v_shaped = v_template + shapedirs·β + exprdirs·ψ``
2. ``J = j_regressor · v_shaped``
3. ``pose_feature = concat_{i=1..J-1} (R_i − I)``, satır ana 9 değer
4. ``v_posed = v_shaped + posedirs·pose_feature``
5. İleri kinematik: ``G_0 = [R_0 | J_0]``, ``G_i = G_parent · [R_i | J_i − J_parent]``
6. ``A_i = G_i · [I | −J_i]``
7. ``v_out = Σ_j w_{v,j} · A_j · v_posed + t``, ``joints_out = eklem konumları + t``
"""

from __future__ import annotations

import numpy as np

SMALL_ANGLE = 1e-8


def rodrigues(r) -> np.ndarray:
    """Eksen-açı vektörünü 3×3 dönüş matrisine çevirir.

    Çok küçük açıda (``|r| < 1e-8``) Taylor açılımı kullanılır.
    """
    r = np.asarray(r, dtype=np.float64).reshape(3)
    theta = float(np.linalg.norm(r))
    skew = np.array(
        [[0.0, -r[2], r[1]], [r[2], 0.0, -r[0]], [-r[1], r[0], 0.0]],
        dtype=np.float64,
    )
    skew_sq = skew @ skew
    if theta < SMALL_ANGLE:
        return np.eye(3) + skew + 0.5 * skew_sq
    return (
        np.eye(3)
        + (np.sin(theta) / theta) * skew
        + ((1.0 - np.cos(theta)) / (theta * theta)) * skew_sq
    )


def pose_feature(rotations) -> np.ndarray:
    """Eklem dönüşlerinden (kök hariç) düzleştirilmiş ``(R − I)`` vektörü."""
    blocks = [(rotation - np.eye(3)).reshape(-1) for rotation in rotations[1:]]
    if not blocks:
        return np.zeros(0, dtype=np.float64)
    return np.concatenate(blocks)


def evaluate_arrays(
    arrays: dict[str, np.ndarray],
    shape=None,
    expression=None,
    pose=None,
    translation=None,
) -> dict[str, np.ndarray]:
    """Model dizileri ve parametrelerle köşeleri/eklemleri hesaplar."""
    template = np.asarray(arrays["v_template"], dtype=np.float64)
    shapedirs = np.asarray(arrays["shapedirs"], dtype=np.float64)
    exprdirs = np.asarray(arrays["exprdirs"], dtype=np.float64)
    posedirs = np.asarray(arrays["posedirs"], dtype=np.float64)
    regressor = np.asarray(arrays["j_regressor"], dtype=np.float64)
    parents = np.asarray(arrays["parents"], dtype=np.int64)
    weights = np.asarray(arrays["weights"], dtype=np.float64)

    vertex_count = template.shape[0]
    joint_count = parents.shape[0]
    shape_count = shapedirs.shape[2]
    expr_count = exprdirs.shape[2]
    posedir_count = posedirs.shape[2]

    beta = np.zeros(shape_count) if shape is None else np.asarray(shape, dtype=np.float64)
    psi = (
        np.zeros(expr_count)
        if expression is None
        else np.asarray(expression, dtype=np.float64)
    )
    if beta.shape[0] > shape_count:
        raise ValueError(f"şekil vektörü çok uzun: en fazla {shape_count}, {beta.shape[0]}")
    if psi.shape[0] > expr_count:
        raise ValueError(f"ifade vektörü çok uzun: en fazla {expr_count}, {psi.shape[0]}")
    if pose is None:
        rotations = [np.eye(3) for _ in range(joint_count)]
    else:
        pose = np.asarray(pose, dtype=np.float64).reshape(joint_count, 3)
        rotations = [rodrigues(row) for row in pose]
    offset = np.zeros(3) if translation is None else np.asarray(translation, dtype=np.float64)

    # 1. Şekillenmiş köşeler
    v_shaped = template.copy()
    if beta.shape[0] > 0:
        v_shaped += np.einsum("nck,k->nc", shapedirs[:, :, : beta.shape[0]], beta)
    if psi.shape[0] > 0:
        v_shaped += np.einsum("nck,k->nc", exprdirs[:, :, : psi.shape[0]], psi)

    # 2. Dinlenme duruşu eklemleri
    joints = regressor @ v_shaped

    # 3. Poz özellik vektörü
    feature = pose_feature(rotations)
    if feature.shape[0] != posedir_count:
        raise ValueError(
            f"poz özelliği uzunluğu {feature.shape[0]}, model {posedir_count} bekliyor"
        )

    # 4. Pozlanmış köşeler
    v_posed = v_shaped
    if posedir_count > 0:
        v_posed = v_posed + np.einsum("ncp,p->nc", posedirs, feature)

    # 5. İleri kinematik
    world_rot = []
    world_pos = []
    for joint in range(joint_count):
        parent = int(parents[joint])
        if parent < 0:
            world_rot.append(rotations[joint])
            world_pos.append(joints[joint])
        else:
            world_rot.append(world_rot[parent] @ rotations[joint])
            world_pos.append(world_rot[parent] @ (joints[joint] - joints[parent]) + world_pos[parent])
    world_pos = np.asarray(world_pos, dtype=np.float64)

    # 6. Deri dönüşümleri: A_i = [R_i | t_i], t_i = G_i ötelemesi − R_i·J_i
    skin_rotation = np.asarray(world_rot, dtype=np.float64)
    skin_translation = world_pos - np.einsum("jab,jb->ja", skin_rotation, joints)

    # 7. Harmanlama
    vertices = np.zeros((vertex_count, 3), dtype=np.float64)
    for joint in range(joint_count):
        rotated = v_posed @ skin_rotation[joint].T + skin_translation[joint]
        vertices += weights[:, joint : joint + 1] * rotated
    vertices += offset

    return {"vertices": vertices, "joints": world_pos + offset}
