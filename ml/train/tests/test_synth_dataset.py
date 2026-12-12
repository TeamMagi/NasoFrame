import hashlib
import json
import tempfile
import unittest
from dataclasses import replace
from pathlib import Path

import numpy as np
import torch
from PIL import Image

from ml.train.synth_dataset import (
    SynthM1Dataset,
    SynthM6Dataset,
    compute_face_crop,
    crop_and_resize,
    load_synth_snapshot,
)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class SynthDatasetTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        rows, files = [], []
        yy, xx = np.mgrid[:64, :64]
        mask = (((xx - 32) ** 2 + (yy - 32) ** 2) < 24 ** 2).astype(np.uint8)
        normal = np.zeros((64, 64, 3), np.float32)
        normal[..., 2] = -mask
        uv = np.stack([xx / 63, yy / 63], axis=-1).astype(np.float32) * mask[..., None]
        for i in range(8):
            frame = self.root / 'frames' / f'synthetic-{i:05d}'
            frame.mkdir(parents=True)
            rgb = np.stack([xx * 3, yy * 3, mask * 180], axis=-1).astype(np.uint8)
            Image.fromarray(rgb).save(frame / 'rgb.jpg')
            np.savez(frame / 'labels.npz', cam_normal=normal, uv=uv, depth=mask.astype(np.float32),
                     mask=mask, region_seg=mask * 2)
            paths = {k: str((frame / name).relative_to(self.root)).replace('\\', '/')
                     for k, name in [('rgb', 'rgb.jpg'), ('labels', 'labels.npz')]}
            hashes = {k: digest(self.root / p) for k, p in paths.items()}
            for p in paths.values():
                files.append({'path': p, 'sha256': digest(self.root / p), 'bytes': (self.root / p).stat().st_size})
            rows.append({'sample_id': frame.name, 'split': 'train', 'source': 'synthetic', 'consent_ref': None,
                         'camera': {}, 'params': {}, 'landmarks_2d': {'a': [10, 10, True], 'b': [52, 52, True]},
                         'paths': paths, 'sha256': hashes})
        self.rows = rows
        self.write_rows()
        samples_file = self.root / 'samples.jsonl'
        files.append({'path': 'samples.jsonl', 'sha256': digest(samples_file), 'bytes': samples_file.stat().st_size})
        self.manifest = {'schema_version': 1, 'generator': 'nasoframe.gor4.synth.v1', 'sample_count': 8,
                         'seed': 0, 'splits': {'train': 8, 'validation': 0}, 'model': {},
                         'image_size': {'width': 64, 'height': 64}, 'config': {}, 'files': sorted(files, key=lambda f: f['path'])}
        canonical = json.dumps(self.manifest, sort_keys=True, separators=(',', ':')).encode()
        self.manifest['version'] = hashlib.sha256(canonical).hexdigest()
        (self.root / 'manifest.json').write_text(json.dumps(self.manifest), encoding='utf-8')

    def write_rows(self):
        (self.root / 'samples.jsonl').write_text(''.join(json.dumps(r) + '\n' for r in self.rows), encoding='utf-8')

    def test_loading_and_corruption(self):
        manifest, samples = load_synth_snapshot(self.root)
        self.assertEqual((manifest['sample_count'], len(samples)), (8, 8))
        path = samples[0].rgb_path
        content = bytearray(path.read_bytes())
        content[10] ^= 1
        path.write_bytes(content)
        with self.assertRaises(ValueError):
            load_synth_snapshot(self.root)

    def test_reject_source_and_consent(self):
        for field, value in [('source', 'photo'), ('consent_ref', 'consent')]:
            old = self.rows[0][field]
            self.rows[0][field] = value
            self.write_rows()
            with self.assertRaises(ValueError):
                load_synth_snapshot(self.root, verify_hashes=False)
            self.rows[0][field] = old

    def test_crop_and_resize(self):
        _, samples = load_synth_snapshot(self.root)
        with np.load(samples[0].labels_path) as archive:
            labels = dict(archive)
        rgb = np.asarray(Image.open(samples[0].rgb_path).convert('RGB'))
        box = compute_face_crop({'edge': [0, 0, True], 'other': [40, 40, True]}, labels['mask'], 64, 64)
        self.assertEqual(box[2] - box[0], box[3] - box[1])
        self.assertLess(box[0], 0)
        result = crop_and_resize(rgb, labels, box, 48)
        self.assertEqual(set(np.unique(result['mask'])), {0, 1})
        norms = np.linalg.norm(result['cam_normal'], axis=-1)
        np.testing.assert_allclose(norms[result['mask'] == 1], 1, atol=1e-4)
        fallback = compute_face_crop({}, labels['mask'], 64, 64)
        self.assertEqual(fallback[2] - fallback[0], fallback[3] - fallback[1])

    def test_datasets(self):
        _, samples = load_synth_snapshot(self.root)
        m1 = SynthM1Dataset(samples, size=32, seed=7)
        item = m1[0]
        for key, shape, dtype in [('rgb', (3, 32, 32), torch.float32), ('normal', (3, 32, 32), torch.float32),
                                  ('uv', (2, 32, 32), torch.float32), ('mask', (1, 32, 32), torch.float32),
                                  ('region', (32, 32), torch.int64)]:
            self.assertEqual(tuple(item[key].shape), shape)
            self.assertEqual(item[key].dtype, dtype)
        self.assertTrue(torch.equal(item['rgb'], SynthM1Dataset(samples, size=32, seed=7)[0]['rgb']))
        m1.set_epoch(1)
        self.assertFalse(torch.equal(item['rgb'], m1[0]['rgb']))
        seen = []
        def labels(sample, meta):
            seen.append(meta.copy())
            return (2 if meta['mirrored'] else 3, 0)
        m6 = SynthM6Dataset(samples, size=32, seed=7, label_fn=labels)
        first = m6[0]
        self.assertEqual(first['rgb'].shape, (3, 32, 32))
        self.assertEqual(first['pose'].dtype, torch.int64)
        self.assertTrue(torch.equal(first['rgb'], m6[0]['rgb']))
        self.assertEqual(seen[-1], seen[-2])
        m6.set_epoch(1)
        self.assertFalse(torch.equal(first['rgb'], m6[0]['rgb']))
        for i in range(8):
            m6[i]
        for meta in seen:
            self.assertIn(meta['distortion'], [None, 'blur', 'overexposed', 'underexposed'])
            if meta['distortion'] == 'blur':
                self.assertTrue(1.8 <= meta['blur_sigma'] <= 3.5)
            elif meta['distortion'] == 'overexposed':
                self.assertTrue(1.6 <= meta['exposure_factor'] <= 2.2)
            elif meta['distortion'] == 'underexposed':
                self.assertTrue(0.25 <= meta['exposure_factor'] <= 0.45)

    def test_m6_preserves_mask_silhouette_with_sparse_visible_landmarks(self):
        _, samples = load_synth_snapshot(self.root)
        sample = samples[0]
        with np.load(sample.labels_path) as archive:
            labels = dict(archive)
        rgb = np.asarray(Image.open(sample.rgb_path).convert('RGB'))
        mask_box = compute_face_crop({}, labels['mask'], 64, 64)
        expected = crop_and_resize(rgb, labels, mask_box, 32)['rgb']
        for landmarks in ({}, {'nose': [32, 32, True]},
                          {'nose': [32, 32, True], 'eye': [34, 30, True]}):
            with self.subTest(landmarks=landmarks):
                sparse = replace(sample, landmarks_2d=landmarks)
                m6 = SynthM6Dataset([sparse], size=32, train=False,
                                    quality_augmentation=False, label_fn=lambda s, m: (0, 0))
                np.testing.assert_array_equal(m6[0]['rgb'].permute(1, 2, 0), expected)
                m1 = SynthM1Dataset([sparse], size=32, train=False)
                np.testing.assert_array_equal(m1[0]['rgb'].permute(1, 2, 0), expected)

    def test_m1_falls_back_to_landmarks_when_mask_is_empty(self):
        _, samples = load_synth_snapshot(self.root)
        sample = samples[0]
        with np.load(sample.labels_path) as archive:
            labels = dict(archive)
        zero_mask = np.zeros_like(labels['mask'])
        labels['mask'] = zero_mask
        empty_labels = self.root / 'empty_mask_labels.npz'
        np.savez(empty_labels, **labels)

        rgb = np.asarray(Image.open(sample.rgb_path).convert('RGB'))
        landmarks = {'a': [4, 6, True], 'b': [20, 22, True]}
        fallback_box = compute_face_crop(landmarks, zero_mask, 64, 64)
        self.assertNotEqual(fallback_box, compute_face_crop({}, zero_mask, 64, 64))
        expected = crop_and_resize(rgb, labels, fallback_box, 32)['rgb']

        sparse = replace(sample, labels_path=empty_labels, landmarks_2d=landmarks)
        m1 = SynthM1Dataset([sparse], size=32, train=False)
        np.testing.assert_array_equal(m1[0]['rgb'].permute(1, 2, 0), expected)

    def test_compute_face_crop_policy_and_double_fallback(self):
        _, samples = load_synth_snapshot(self.root)
        with np.load(samples[0].labels_path) as archive:
            mask = archive['mask']
        sparse_landmarks = {'nose': [32, 32, True], 'eye': [34, 30, True]}
        self.assertEqual(
            compute_face_crop(sparse_landmarks, mask, 64, 64, policy='mask_first'),
            compute_face_crop({}, mask, 64, 64, policy='mask_first'),
        )
        self.assertNotEqual(
            compute_face_crop(sparse_landmarks, mask, 64, 64, policy='landmark_first'),
            compute_face_crop({}, mask, 64, 64, policy='mask_first'),
        )
        with self.assertRaises(ValueError):
            compute_face_crop(sparse_landmarks, mask, 64, 64, policy='invalid')

        zero_mask = np.zeros_like(mask)
        invisible_landmarks = {'nose': [12, 14, False], 'bad': [float('nan'), 10, True]}
        for landmarks in ({}, invisible_landmarks):
            with self.subTest(landmarks=landmarks):
                self.assertEqual(
                    compute_face_crop(landmarks, zero_mask, 64, 64, margin=0, policy='mask_first'),
                    (0, 0, 64, 64),
                )
                self.assertEqual(
                    compute_face_crop(landmarks, zero_mask, 64, 64, margin=0, policy='landmark_first'),
                    (0, 0, 64, 64),
                )
                self.assertEqual(
                    compute_face_crop(landmarks, zero_mask, 64, 64, policy='mask_first'),
                    (-16, -16, 80, 80),
                )

    def test_m6_falls_back_to_landmarks_when_mask_is_empty(self):
        _, samples = load_synth_snapshot(self.root)
        sample = samples[0]
        with np.load(sample.labels_path) as archive:
            labels = dict(archive)
        zero_mask = np.zeros_like(labels['mask'])
        labels['mask'] = zero_mask
        empty_labels = self.root / 'empty_mask_m6_labels.npz'
        np.savez(empty_labels, **labels)

        rgb = np.asarray(Image.open(sample.rgb_path).convert('RGB'))
        landmarks = {'a': [4, 6, True], 'b': [20, 22, True]}
        fallback_box = compute_face_crop(landmarks, zero_mask, 64, 64, policy='mask_first')
        self.assertNotEqual(fallback_box, compute_face_crop({}, zero_mask, 64, 64, policy='mask_first'))
        expected = crop_and_resize(rgb, labels, fallback_box, 32)['rgb']

        sparse = replace(sample, labels_path=empty_labels, landmarks_2d=landmarks)
        m6 = SynthM6Dataset([sparse], size=32, train=False, quality_augmentation=False,
                            label_fn=lambda s, m: (0, 0))
        np.testing.assert_array_equal(m6[0]['rgb'].permute(1, 2, 0), expected)

        double_fallback_box = compute_face_crop({}, zero_mask, 64, 64, policy='mask_first')
        expected_full = crop_and_resize(rgb, labels, double_fallback_box, 32)['rgb']
        no_hints = replace(sample, labels_path=empty_labels, landmarks_2d={'nose': [10, 10, False]})
        m1_full = SynthM1Dataset([no_hints], size=32, train=False)
        m6_full = SynthM6Dataset([no_hints], size=32, train=False, quality_augmentation=False,
                                 label_fn=lambda s, m: (0, 0))
        np.testing.assert_array_equal(m1_full[0]['rgb'].permute(1, 2, 0), expected_full)
        np.testing.assert_array_equal(m6_full[0]['rgb'].permute(1, 2, 0), expected_full)

    def test_negative_indexing(self):
        _, samples = load_synth_snapshot(self.root)
        m1 = SynthM1Dataset(samples, size=32, train=True, seed=7)
        m1.set_epoch(2)
        last_m1 = m1[len(m1) - 1]
        neg_m1 = m1[-1]
        for key in ('rgb', 'normal', 'uv', 'mask', 'region'):
            self.assertTrue(torch.equal(neg_m1[key], last_m1[key]))

        for train in (True, False):
            with self.subTest(train=train):
                m6 = SynthM6Dataset(samples, size=32, train=train, seed=7,
                                    label_fn=lambda s, m: (2 if m['mirrored'] else 3, 0))
                m6.set_epoch(2)
                last_m6 = m6[len(m6) - 1]
                neg_m6 = m6[-1]
                for key in ('rgb', 'pose', 'quality'):
                    self.assertTrue(torch.equal(neg_m6[key], last_m6[key]))

    def test_m6_validation_quality_is_fixed_across_epochs_and_read_order(self):
        _, samples = load_synth_snapshot(self.root)
        seen = []

        def labels(sample, meta):
            seen.append(meta.copy())
            return 2, [None, 'blur', 'overexposed', 'underexposed'].index(meta['distortion'])

        dataset = SynthM6Dataset(samples * 32, size=16, train=False, seed=7, label_fn=labels)
        first = [dataset[i] for i in range(len(dataset))]
        metadata = seen.copy()
        counts = np.bincount([int(item['quality']) for item in first], minlength=4)
        self.assertTrue(np.all(counts > 0), counts)
        self.assertTrue(0.4 < counts[1:].sum() / len(dataset) < 0.6)
        self.assertTrue(all(not meta['mirrored'] for meta in metadata))
        dataset.set_epoch(99)
        for i in reversed(range(len(dataset))):
            repeated = dataset[i]
            self.assertTrue(torch.equal(first[i]['rgb'], repeated['rgb']))
            self.assertEqual(int(first[i]['quality']), int(repeated['quality']))
            self.assertEqual(metadata[i], seen[-1])
        for i, meta in enumerate(metadata):
            if meta['distortion'] is not None:
                clean = SynthM6Dataset(samples * 32, size=16, train=False, seed=7,
                                       quality_augmentation=False, label_fn=labels)[i]
                self.assertFalse(torch.equal(first[i]['rgb'], clean['rgb']))
                break


if __name__ == '__main__':
    unittest.main()
