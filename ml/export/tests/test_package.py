import copy
import hashlib
import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import numpy as np
import onnx
import onnxruntime as ort
import torch
from torch import nn

from ml.export.package import (
    PackageSpec,
    _extract_vertex_count,
    _reference,
    build_contract_manifest,
    export_onnx_with_parity,
    resolve_template_metadata,
    write_model_package,
)


class TinyConv(nn.Module):
    def __init__(self):
        super().__init__()
        self.conv = nn.Conv2d(3, 2, 3, padding=1)

    def forward(self, rgb):
        result = self.conv(rgb)
        return result, result.mean(dim=(2, 3))


class ExportTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.previous_threads = torch.get_num_threads()
        torch.set_num_threads(2)

    @classmethod
    def tearDownClass(cls):
        torch.set_num_threads(cls.previous_threads)

    def setUp(self):
        self.generator = torch.Generator().manual_seed(42)
        self.model = TinyConv().train()
        self.example = torch.rand(1, 3, 8, 8, generator=self.generator)
        self.temporary = TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.output = Path(self.temporary.name) / "tiny.onnx"

    def export(self, **kwargs):
        options = {
            "module": self.model,
            "example_input": self.example,
            "input_names": ["rgb"],
            "output_names": ["features", "mean"],
            "out_onnx": self.output,
            "test_inputs": [torch.rand(1, 3, 8, 8, generator=self.generator)],
            "warmup": 1,
            "repeats": 3,
        }
        options.update(kwargs)
        return export_onnx_with_parity(**options)

    def test_onnx_parity_every_output_and_latency(self):
        before = copy.deepcopy(self.model.state_dict())
        result = self.export(atol=1e-5)
        onnx.checker.check_model(str(self.output))
        self.assertEqual(result["opset"], 17)
        self.assertFalse(result["fp16"])
        self.assertEqual(result["parity"]["status"], "checked")
        self.assertIn("CPUExecutionProvider", result["providers"])
        self.assertEqual(set(result["max_abs_error"]), {"features", "mean"})
        for error in result["max_abs_error"].values():
            self.assertLess(error, 1e-5)
        for provider in result["providers"]:
            latency = result["latency_ms"][provider]
            self.assertGreater(latency["median"], 0)
            self.assertGreaterEqual(latency["p95"], latency["median"])
            self.assertEqual(latency["warmup"], 1)
            self.assertEqual(latency["repeats"], 3)
            self.assertEqual(latency["batch_size"], 1)
        self.assertTrue(self.model.training)
        for name, tensor in self.model.state_dict().items():
            torch.testing.assert_close(tensor, before[name], rtol=0, atol=0)

    def test_per_output_tolerances(self):
        def shifted_reference(*args):
            outputs, device, reason = _reference(*args)
            return (outputs[0] + 0.015, outputs[1] + 0.005), device, reason

        with patch("ml.export.package._reference", side_effect=shifted_reference):
            result = self.export(atol={"features": 0.02, "mean": 0.01})
            self.assertGreater(result["max_abs_error"]["features"], 0.01)
            with self.assertRaisesRegex(ValueError, "features"):
                self.export(atol={"features": 0.01, "mean": 0.02})
            with self.assertRaisesRegex(ValueError, "mean"):
                self.export(atol={"features": 0.02, "mean": 0.001})
        for invalid in ({"features": 0.1}, {"features": 0.1, "mean": float("nan")}):
            with self.subTest(atol=invalid), self.assertRaises(ValueError):
                self.export(atol=invalid)

    def test_dynamic_batches_and_mapping_inputs(self):
        dynamic = {name: {0: "batch"} for name in ("rgb", "features", "mean")}
        result = self.export(
            example_input={"rgb": self.example},
            test_inputs=[{"rgb": torch.zeros(2, 3, 8, 8)}],
            dynamic_axes=dynamic,
        )
        self.assertLess(max(result["max_abs_error"].values()), 1e-5)
        session = ort.InferenceSession(
            str(self.output), providers=["CPUExecutionProvider"]
        )
        actual = session.run(None, {"rgb": np.zeros((2, 3, 8, 8), np.float32)})
        self.assertEqual(actual[0].shape, (2, 2, 8, 8))

    def test_fp16_casts_and_does_not_mutate_module(self):
        before = copy.deepcopy(self.model.state_dict())
        result = self.export(fp16=True)
        graph = onnx.load(str(self.output)).graph
        self.assertTrue(result["fp16"])
        self.assertEqual(
            graph.input[0].type.tensor_type.elem_type, onnx.TensorProto.FLOAT
        )
        self.assertTrue(
            all(
                item.type.tensor_type.elem_type == onnx.TensorProto.FLOAT
                for item in graph.output
            )
        )
        self.assertTrue(
            any(
                item.data_type == onnx.TensorProto.FLOAT16 for item in graph.initializer
            )
        )
        self.assertGreaterEqual(sum(node.op_type == "Cast" for node in graph.node), 3)
        self.assertLess(max(result["max_abs_error"].values()), 1e-2)
        self.assertTrue(self.model.training)
        for name, tensor in self.model.state_dict().items():
            self.assertEqual(tensor.dtype, torch.float32)
            torch.testing.assert_close(tensor, before[name], rtol=0, atol=0)

    def test_failed_parity_keeps_previous_export_and_cleans_temporary_files(self):
        self.output.write_bytes(b"previous export")
        calls = 0

        def changed_reference(*args):
            nonlocal calls
            outputs, device, reason = _reference(*args)
            calls += 1
            if calls == 3:  # Fail the supplied test case, after the example passes.
                outputs = tuple(value + 1 for value in outputs)
            return outputs, device, reason

        with (
            patch("ml.export.package._reference", side_effect=changed_reference),
            self.assertRaisesRegex(ValueError, "parity failed"),
        ):
            self.export()
        self.assertEqual(calls, 3)
        self.assertEqual(self.output.read_bytes(), b"previous export")
        self.assertEqual(list(self.output.parent.iterdir()), [self.output])

    def test_checker_failure_does_not_publish(self):
        with (
            patch("onnx.checker.check_model", side_effect=ValueError("bad graph")),
            self.assertRaisesRegex(ValueError, "bad graph"),
        ):
            self.export()
        self.assertEqual(list(self.output.parent.iterdir()), [])

    def test_nonfinite_output_is_rejected(self):
        with torch.no_grad():
            self.model.conv.bias.fill_(float("nan"))
        with self.assertRaisesRegex(ValueError, "invalid ONNX output"):
            self.export()
        self.assertFalse(self.output.exists())

    def test_skipped_half_parity_is_explicit_and_errors_are_null(self):
        with patch(
            "ml.export.package._reference",
            return_value=(None, None, "half convolution not supported on CPU"),
        ):
            result = self.export(fp16=True)
        self.assertEqual(result["parity"]["status"], "skipped")
        self.assertIn("not supported", result["parity"]["reason"])
        self.assertEqual(result["max_abs_error"], {"features": None, "mean": None})
        self.assertTrue(self.output.exists())

    def test_skipped_half_parity_rejects_nonfinite_onnx_output(self):
        with torch.no_grad():
            self.model.conv.bias.fill_(float("nan"))
        with (
            patch(
                "ml.export.package._reference",
                return_value=(None, None, "half convolution not supported on CPU"),
            ),
            self.assertRaisesRegex(ValueError, "invalid ONNX output"),
        ):
            self.export(fp16=True)
        self.assertFalse(self.output.exists())

    def test_explicit_fp16_atol_is_honored_and_bool_rejected(self):
        def shifted_reference(*args):
            outputs, device, reason = _reference(*args)
            return (outputs[0] + 0.002, outputs[1]), device, reason

        with patch("ml.export.package._reference", side_effect=shifted_reference):
            result = self.export(fp16=True)
            self.assertGreater(result["max_abs_error"]["features"], 1e-4)
            with self.assertRaisesRegex(ValueError, "ONNX parity failed"):
                self.export(fp16=True, atol=1e-4)
        for bad_atol in (True, False, {"features": True, "mean": 1e-4}):
            with self.subTest(atol=bad_atol), self.assertRaises(ValueError):
                self.export(atol=bad_atol)

    def test_reference_only_skips_missing_half_kernels(self):
        broken = unittest.mock.Mock(side_effect=RuntimeError("unexpected failure"))
        with self.assertRaisesRegex(RuntimeError, "unexpected"):
            _reference(broken, (self.example,), True)
        unsupported = unittest.mock.Mock(
            side_effect=RuntimeError('convolution not implemented for "Half"')
        )
        with patch("torch.cuda.is_available", return_value=False):
            outputs, device, reason = _reference(unsupported, (self.example,), True)
        self.assertIsNone(outputs)
        self.assertIsNone(device)
        self.assertIn("Half", reason)

    def test_no_cpu_half_kernels_or_cuda_still_exports_with_skipped_parity(self):
        original = nn.Conv2d.forward

        def no_half_convolution(module, value):
            if value.dtype == torch.float16 and value.device.type == "cpu":
                raise RuntimeError('convolution not implemented for "Half"')
            return original(module, value)

        with (
            patch.object(nn.Conv2d, "forward", no_half_convolution),
            patch("torch.cuda.is_available", return_value=False),
        ):
            result = self.export(fp16=True)
        self.assertEqual(result["parity"]["status"], "skipped")
        self.assertEqual(result["max_abs_error"], {"features": None, "mean": None})
        session = ort.InferenceSession(
            str(self.output), providers=["CPUExecutionProvider"]
        )
        actual = session.run(None, {"rgb": self.example.numpy()})
        for reference, predicted in zip(self.model(self.example), actual, strict=True):
            self.assertEqual(predicted.dtype, np.float32)
            np.testing.assert_allclose(
                predicted, reference.detach().numpy(), atol=1e-2, rtol=0
            )


class ModelPackageTests(unittest.TestCase):
    def setUp(self):
        self.temporary = TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.onnx = self.root / "source.onnx"
        self.onnx.write_bytes(b"synthetic model payload")
        self.fp16 = self.root / "half.onnx"
        self.fp16.write_bytes(b"synthetic half model payload")
        self.spec = PackageSpec(
            model_name="tiny",
            version="v1",
            dataset_version="deadbeef1234",
            seed=42,
            io_schema={"inputs": {"rgb": [1, 3, 8, 8]}, "outputs": ["features"]},
            preprocess={"range": [0, 1]},
            metrics={
                "error": 1e-7,
                "latency_ms": {"CPUExecutionProvider": {"median": 1.2, "p95": 1.5}},
            },
            extra_notes="Ek doğrulama gerekli.",
        )

    def write(self, **kwargs):
        return write_model_package(
            self.root / "packages", self.spec, self.onnx, **kwargs
        )

    def test_files_hashes_and_turkish_model_card(self):
        target = self.write(fp16_onnx=self.fp16)
        self.assertEqual(target, self.root / "packages" / "tiny" / "v1")
        payload_names = {
            "tiny.onnx",
            "tiny_fp16.onnx",
            "io_schema.json",
            "preprocess.json",
            "metrics.json",
            "MODEL_CARD.md",
        }
        self.assertEqual(
            {path.name for path in target.iterdir()}, payload_names | {"package.json"}
        )
        manifest = json.loads((target / "package.json").read_text(encoding="utf-8"))
        self.assertEqual(manifest["model_name"], "tiny")
        self.assertEqual(manifest["version"], "v1")
        self.assertEqual(manifest["created_by"], "nasoframe.ml.export.package.v1")
        self.assertEqual({entry["path"] for entry in manifest["files"]}, payload_names)
        for entry in manifest["files"]:
            payload = (target / entry["path"]).read_bytes()
            self.assertEqual(entry["sha256"], hashlib.sha256(payload).hexdigest())
            self.assertEqual(entry["bytes"], len(payload))
        for name, expected in (
            ("io_schema", self.spec.io_schema),
            ("preprocess", self.spec.preprocess),
            ("metrics", self.spec.metrics),
        ):
            self.assertEqual(
                json.loads((target / f"{name}.json").read_text(encoding="utf-8")),
                expected,
            )
        card = (target / "MODEL_CARD.md").read_text(encoding="utf-8")
        for text in (
            "yalnız sentetik",
            "veri sürümü deadbeef1234",
            "gerçek kişi verisi yok",
            "- Şablon geometrisi: sentetik (belirtilmedi).",
            "BSD-3",
            "Apache-2.0",
            "MIT",
            "tohum: 42",
            "Sentetik→gerçek",
            "- Sentetik eğitim kapsamı, poz/ışık çeşitliliği ve örtülmeler.",
            "v1",
            "1.2",
            "1.5",
            "Ek doğrulama gerekli.",
        ):
            self.assertIn(text, card)
        self.assertNotIn("v1 sınırları", card)
        self.assertNotIn("FLAME 2023 Open", card)

    def test_optional_fp16_is_omitted(self):
        target = self.write()
        self.assertFalse((target / "tiny_fp16.onnx").exists())
        self.assertEqual((target / "tiny.onnx").read_bytes(), self.onnx.read_bytes())

    def test_existing_version_is_never_overwritten_including_empty_directory(self):
        target = self.write()
        original = (target / "package.json").read_bytes()
        with self.assertRaises(FileExistsError):
            self.write()
        self.assertEqual((target / "package.json").read_bytes(), original)
        self.spec.version = "v2"
        target = target.parent / "v2"
        target.mkdir()
        with self.assertRaises(FileExistsError):
            self.write()
        self.assertEqual(list(target.iterdir()), [])

    def test_incomplete_package_is_not_published(self):
        with self.assertRaises(FileNotFoundError):
            self.write(fp16_onnx=self.root / "missing.onnx")
        self.assertEqual(list((self.root / "packages" / "tiny").iterdir()), [])

    def test_invalid_json_cleans_temporary_package(self):
        self.spec.metrics = {"bad": float("nan")}
        with self.assertRaises(ValueError):
            self.write()
        self.assertEqual(list((self.root / "packages" / "tiny").iterdir()), [])

    def test_path_traversal_is_rejected(self):
        for value in ("../escape", "..", "nested/path", "nested\\path", "C:escape"):
            with self.subTest(value=value):
                self.spec.version = value
                with self.assertRaises(ValueError):
                    self.write()

    def test_contract_manifest_written_hashed_and_not_mutated(self):
        contract_manifest = build_contract_manifest(
            name="tiny",
            version="v1",
            inputs=[{"name": "rgb", "dtype": "f32", "shape": [None, 3, 8, 8]}],
            outputs=[{"name": "features", "dtype": "f32", "shape": [None, 2, 8, 8]}],
            size=8,
            attribution="FLAME 2023 Open (CC-BY-4.0) şablon geometrisi üzerinde sentetik eğitim",
        )
        original = copy.deepcopy(contract_manifest)
        self.spec.template_source = "FLAME 2023 Open (5023 köşe, CC-BY-4.0)"
        self.spec.contract_manifest = contract_manifest
        target = self.write()
        self.assertEqual(contract_manifest, original)
        package_manifest = json.loads((target / "package.json").read_text(encoding="utf-8"))
        file_entries = {entry["path"]: entry for entry in package_manifest["files"]}
        self.assertIn("manifest.json", file_entries)
        manifest_bytes = (target / "manifest.json").read_bytes()
        self.assertEqual(
            file_entries["manifest.json"]["sha256"],
            hashlib.sha256(manifest_bytes).hexdigest(),
        )
        self.assertEqual(file_entries["manifest.json"]["bytes"], len(manifest_bytes))

        written = json.loads(manifest_bytes.decode("utf-8"))
        self.assertEqual(written["schema_version"], 1)
        self.assertEqual(written["name"], "tiny")
        self.assertEqual(written["version"], "v1")
        self.assertEqual(
            written["file"],
            {
                "path": "tiny.onnx",
                "sha256": hashlib.sha256(self.onnx.read_bytes()).hexdigest(),
                "size_bytes": len(self.onnx.read_bytes()),
            },
        )
        self.assertEqual(written["inputs"][0]["dtype"], "f32")
        self.assertIsNone(written["inputs"][0]["shape"][0])
        self.assertEqual(written["preprocess"]["color"], "rgb")
        self.assertEqual(written["preprocess"]["layout"], "nchw")
        self.assertIs(written["encrypted"], False)
        card = (target / "MODEL_CARD.md").read_text(encoding="utf-8")
        self.assertIn("- Şablon geometrisi: FLAME 2023 Open (5023 köşe, CC-BY-4.0).", card)

    def test_contract_manifest_rejects_encrypted_or_invalid_without_publishing(self):
        base = build_contract_manifest(
            name="tiny",
            version="v1",
            inputs=[{"name": "rgb", "dtype": "f32", "shape": [None, 3, 8, 8]}],
            outputs=[{"name": "features", "dtype": "f32", "shape": [None, 2, 8, 8]}],
            size=8,
            attribution=None,
        )
        bad_cases: list[tuple[object, type[Exception]]] = [
            ({"encrypted": True}, ValueError),
            ({"encrypted": False}, ValueError),
            ({"schema_version": 1}, ValueError),
            ("invalid", TypeError),
        ]
        for mutator in (
            lambda m: m.update({"name": "other"}),
            lambda m: m.update({"version": "other"}),
            lambda m: m.update({"inputs": []}),
            lambda m: m["preprocess"].update({"std": [1.0, 0.0, 1.0]}),
            lambda m: m.pop("license"),
        ):
            candidate = copy.deepcopy(base)
            mutator(candidate)
            bad_cases.append((candidate, ValueError))

        for idx, (bad, exc_type) in enumerate(bad_cases):
            with self.subTest(idx=idx, bad=bad):
                if isinstance(bad, dict) and bad.get("version") == "v1":
                    # Align version so each subtest exercises its own invalid field.
                    bad = {**bad, "version": f"bad-{idx}"}
                self.spec.version = f"bad-{idx}"
                self.spec.contract_manifest = bad
                with self.assertRaises(exc_type):
                    self.write()
                self.assertFalse(
                    (self.root / "packages" / "tiny" / f"bad-{idx}").exists()
                )

    def test_lf_newlines_and_ascii_sorted_package_files(self):
        self.spec.contract_manifest = build_contract_manifest(
            name="tiny",
            version="v1",
            inputs=[{"name": "rgb", "dtype": "f32", "shape": [None, 3, 8, 8]}],
            outputs=[{"name": "features", "dtype": "f32", "shape": [None, 2, 8, 8]}],
            size=8,
            attribution=None,
        )
        target = self.write()
        for path in target.iterdir():
            if path.suffix in {".json", ".md"}:
                raw = path.read_bytes()
                self.assertNotIn(b"\r\n", raw, path.name)
                self.assertIn(b"\n", raw, path.name)
        package_manifest = json.loads(
            (target / "package.json").read_text(encoding="utf-8")
        )
        paths = [entry["path"] for entry in package_manifest["files"]]
        self.assertEqual(paths, sorted(paths))
        self.assertLess(paths.index("MODEL_CARD.md"), paths.index("io_schema.json"))

    def test_resolve_template_metadata_variants(self):
        self.assertEqual(
            _extract_vertex_count({"manifest": {"model": {}, "vertex_count": 5023}}),
            5023,
        )
        self.assertEqual(
            resolve_template_metadata(manifest={"model": {"vertex_count": 5023}}),
            (
                "FLAME 2023 Open (5023 köşe, CC-BY-4.0)",
                "FLAME 2023 Open (CC-BY-4.0) şablon geometrisi üzerinde sentetik eğitim",
            ),
        )
        self.assertEqual(
            resolve_template_metadata(checkpoint={"model": {"vertex_count": 222}}),
            ("sentetik fikstür (222 köşe; FLAME 2023 Open değil)", None),
        )
        self.assertEqual(
            resolve_template_metadata(
                manifest={"model": {"vertex_count": 222}},
                checkpoint={"model": {"vertex_count": 5023}},
            ),
            ("sentetik fikstür (222 köşe; FLAME 2023 Open değil)", None),
        )
        self.assertEqual(
            resolve_template_metadata(checkpoint={"vertex_count": True}),
            ("sentetik (şablon köşe sayısı kaydedilmedi)", None),
        )


if __name__ == "__main__":
    unittest.main()
