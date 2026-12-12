import numpy as np

from ml.synth.lighting import (
    EnvLighting,
    FlashLight,
    LightingRig,
    PointAreaLight,
    eval_sh_irradiance,
    sample_lighting_rig,
    shade_surface,
)


def test_direct_light_visibility_and_orientation():
    env = EnvLighting(np.zeros((9, 3)), "dark")
    light = PointAreaLight(np.array([0., 0., 1.]), np.ones(3), 0.)
    rig = LightingRig(env, (light,), FlashLight(False, 0., np.ones(3), 8.))
    points = np.zeros((2, 3))
    normals = np.array([[0., 0., 1.], [0., 0., -1.]])
    args = (points, normals, np.array([0., 0., 1.]), np.ones((2, 3)), 0.5, rig)
    lit = shade_surface(*args)
    dark = shade_surface(*args, shadow_vis=np.zeros((2, 1)))
    assert np.isfinite(lit).all() and (lit >= 0).all()
    assert lit[0].mean() > lit[1].mean()
    assert lit[0].mean() > dark[0].mean()


def test_flash_position_beam_and_determinism():
    cam = np.array([0., 0., 1.])
    forward = np.array([0., 0., -1.])
    params = {"n_lights": 2, "flash_enabled": True, "flash_intensity": 0.3}
    env = EnvLighting(np.zeros((9, 3)), "dark")
    a = sample_lighting_rig(np.random.default_rng(12), cam, forward, env, params)
    b = sample_lighting_rig(np.random.default_rng(12), cam, forward, env, params)
    np.testing.assert_array_equal(a.flash.position_world, cam)
    for x, y in zip(a.lights, b.lights):
        np.testing.assert_array_equal(x.position_world, y.position_world)
        np.testing.assert_array_equal(x.color_rgb, y.color_rgb)
        assert 0.5 <= np.linalg.norm(x.position_world) <= 2
        assert 0 <= x.radius_m <= 0.2
    points = np.array([[0., 0., 0.], [0., 0., 2.]])
    normals = np.array([[0., 0., 1.], [0., 0., -1.]])
    result = shade_surface(points, normals, normals, np.ones(3), 0.5, a)
    assert np.isfinite(result).all() and (result >= 0).all()
    assert result[0].mean() > result[1].mean()
    np.testing.assert_array_equal(result, shade_surface(points, normals, normals, np.ones(3), 0.5, b))


def test_v1_environment_shading_scale():
    coeffs = np.zeros((9, 3))
    coeffs[0] = 2
    env = EnvLighting(coeffs, "constant")
    rig = LightingRig(env, (), FlashLight(False, 0., np.ones(3), 8.))
    normal = np.array([0., 0., -1.])
    albedo = np.array([0.2, 0.4, 0.6])
    actual = shade_surface(np.zeros(3), normal, normal, albedo, 0.5, rig)
    np.testing.assert_allclose(actual, albedo * eval_sh_irradiance(normal, coeffs))
