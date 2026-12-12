"""Participant weighting, promotion decisions and JSON result records."""

import json
import unittest
from dataclasses import FrozenInstanceError

from ml.eval.aggregate import (
    LOWER_IS_BETTER,
    GateConfig,
    gate,
    group_summaries,
    results_from_json,
    results_to_json,
    summarize,
)
from ml.eval.case_eval import CaseResult


def case(case_id="a", participant_id="person-1", *, face=1.0, nose=0.5,
         groups=None, extra=None, failed=False):
    return CaseResult(
        case_id, participant_id, groups or {}, "failed" if failed else "ok",
        "synthetic failure" if failed else None,
        {} if failed else {"face_chamfer_mm": face, "nose_chamfer_mm": nose} | (extra or {}),
    )


class SummaryTests(unittest.TestCase):
    def test_each_participant_has_equal_weight(self):
        results = [case("a", face=0), case("b", face=2),
                   case("c", "person-2", face=5), case("d", failed=True)]
        stats = summarize(results)["face_chamfer_mm"]
        self.assertEqual(stats.count, 2)
        self.assertEqual(stats.mean, 3)  # Participant means are 1 and 5.
        self.assertEqual(stats.median, 3)
        self.assertAlmostEqual(stats.p95, 4.8)
        self.assertEqual(stats.max, 5)
        self.assertEqual(summarize(list(reversed(results))), summarize(results))
        with self.assertRaises(FrozenInstanceError):
            stats.mean = 0

    def test_missing_metrics_have_independent_participant_counts(self):
        results = [case("a", extra={"landmark_mean_px": 2}),
                   case("b", "person-2"), case("c", extra={"landmark_mean_px": 4})]
        report = summarize(results)
        self.assertEqual(report["face_chamfer_mm"].count, 2)
        self.assertEqual(report["landmark_mean_px"].count, 1)
        self.assertEqual(report["landmark_mean_px"].mean, 3)

    def test_empty_and_failed_only_reports_are_empty(self):
        self.assertEqual(summarize([]), {})
        self.assertEqual(summarize([case(failed=True)]), {})

    def test_nonfinite_metrics_are_not_silently_ignored(self):
        for value in (float("nan"), float("inf"), -float("inf")):
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "nonfinite"):
                summarize([case(face=value)])

    def test_group_reports_keep_participant_weighting_and_skip_missing_labels(self):
        results = [
            case("a", face=0, groups={"skin": "A"}),
            case("b", face=2, groups={"skin": "A"}),
            case("c", "person-2", face=5, groups={"skin": "A"}),
            case("d", "person-3", face=7, groups={"skin": "B"}),
            case("e", face=100),
            case("f", groups={"skin": "C"}, failed=True),
        ]
        report = group_summaries(results, "skin")
        self.assertEqual(set(report), {"A", "B", "C"})
        self.assertEqual(report["A"]["face_chamfer_mm"].mean, 3)
        self.assertEqual(report["B"]["face_chamfer_mm"].mean, 7)
        self.assertEqual(report["C"], {})
        self.assertEqual(group_summaries(results, "unknown"), {})


class GateTests(unittest.TestCase):
    def assert_failed_check(self, decision, name):
        self.assertFalse(decision.passed)
        self.assertTrue(any(key == name and not ok for key, ok, _ in decision.checks),
                        decision.checks)

    def test_all_canonical_metrics_are_lower_is_better(self):
        self.assertIn("nose_chamfer_mm", LOWER_IS_BETTER)
        self.assertIn("nasolabial_angle_deg_abs_error", LOWER_IS_BETTER)
        self.assertIn("silhouette_iou_error", LOWER_IS_BETTER)

    def test_baseline_has_only_absolute_limits_and_failure_budget(self):
        result = gate([case(face=2, nose=1)], None)
        self.assertTrue(result.passed, result.checks)
        self.assertEqual(result.mode, "baseline_only")
        self.assertEqual(result.deltas, {})
        self.assertFalse(any(key.startswith("must_improve") for key, _, _ in result.checks))
        self.assert_failed_check(gate([case(face=2.01)], None), "absolute_max.face_chamfer_mm")
        self.assert_failed_check(gate([case(nose=1.01)], None), "absolute_max.nose_chamfer_mm")

    def test_absolute_limits_use_participant_means(self):
        candidate = [case("a", face=0), case("b", face=0), case("c", "person-2", face=5)]
        self.assert_failed_check(gate(candidate, None), "absolute_max.face_chamfer_mm")

    def test_improving_candidate_passes_and_reports_deltas(self):
        result = gate([case(face=1.01, nose=0.4)], [case(face=1, nose=0.5)])
        self.assertTrue(result.passed, result.checks)
        self.assertEqual(result.mode, "champion_vs_candidate")
        self.assertAlmostEqual(result.deltas["face_chamfer_mm"], 0.01)
        self.assertAlmostEqual(result.deltas["nose_chamfer_mm"], -0.1)

    def test_regressing_candidate_fails_even_when_nose_improves(self):
        result = gate([case(face=1.1, nose=0.4)], [case()])
        self.assert_failed_check(result, "regression.face_chamfer_mm")

    def test_nonzero_regression_boundary_is_inclusive(self):
        result = gate([case(face=1.05, nose=0.4)], [case()])
        self.assertTrue(result.passed, result.checks)

    def test_equal_must_improve_metric_fails(self):
        result = gate([case(face=0.9)], [case()])
        self.assert_failed_check(result, "must_improve.nose_chamfer_mm")

    def test_tiny_strict_improvement_is_sufficient(self):
        result = gate([case(nose=0.5 - 1e-12)], [case()])
        self.assertTrue(result.passed, result.checks)

    def test_all_requested_improvements_are_required(self):
        config = GateConfig(must_improve=("nose_chamfer_mm", "face_chamfer_mm"))
        self.assert_failed_check(gate([case(nose=0.4)], [case()], config),
                                 "must_improve.face_chamfer_mm")

    def test_case_set_mismatch_fails_and_order_is_irrelevant(self):
        result = gate([case("b", nose=0.4)], [case("a")])
        self.assert_failed_check(result, "case_set")
        self.assertTrue(any("case set mismatch" in detail for _, _, detail in result.checks))
        candidate = [case("b", nose=0.4), case("a", nose=0.4)]
        self.assertTrue(gate(candidate, [case("a"), case("b")]).passed)

    def test_failed_cases_still_belong_to_case_set(self):
        candidate = [case("a", nose=0.4), case("b", failed=True)]
        result = gate(candidate, [case("a"), case("b")], GateConfig(max_failed_cases=1))
        self.assertTrue(result.passed, result.checks)
        self.assert_failed_check(gate(candidate, None), "failed_cases")

    def test_missing_required_metrics_fail_closed(self):
        incomplete = CaseResult("a", "person-1", {}, "ok", None, {"face_chamfer_mm": 1})
        self.assert_failed_check(gate([incomplete], None), "absolute_max.nose_chamfer_mm")
        config = GateConfig(absolute_max={})
        self.assert_failed_check(gate([case()], [incomplete], config),
                                 "must_improve.nose_chamfer_mm")
        self.assert_failed_check(gate([incomplete], [case()], config),
                                 "must_improve.nose_chamfer_mm")

    def test_no_champion_is_distinct_from_empty_champion(self):
        self.assertEqual(gate([case()], []).mode, "champion_vs_candidate")
        self.assert_failed_check(gate([case()], []), "case_set")
        self.assertFalse(gate([], None).passed)
        self.assertFalse(gate([case(failed=True)], None,
                              GateConfig(absolute_max={}, max_failed_cases=1)).passed)

    def test_duplicate_case_ids_fail(self):
        self.assert_failed_check(gate([case(), case()], None), "unique_case_ids")
        self.assert_failed_check(gate([case(nose=0.4)], [case(), case()]),
                                 "champion_unique_case_ids")

    def test_default_tolerances_cover_units_measurements_and_views(self):
        metrics = {
            "face_pred_to_ref_mm": (0.05, 0.06),
            "nose_length_mm_abs_error": (0.05, 0.06),
            "nasolabial_angle_deg_abs_error": (0.2, 0.21),
            "landmark_mean_px": (0.2, 0.21),
            "view.side.landmark_mean_px": (0.2, 0.21),
            "silhouette_iou_error": (0.005, 0.006),
            "view.side.silhouette_iou_error": (0.005, 0.006),
        }
        for name, (boundary, over) in metrics.items():
            champion = [case(extra={name: 0})]
            with self.subTest(name=name, boundary=True):
                decision = gate([case(nose=0.4, extra={name: boundary})], champion)
                self.assertTrue(decision.passed, decision.checks)
            with self.subTest(name=name, boundary=False):
                decision = gate([case(nose=0.4, extra={name: over})], champion)
                self.assert_failed_check(decision, f"regression.{name}")

    def test_explicit_tolerances_and_thresholds_override_defaults(self):
        config = GateConfig(absolute_max={"face_chamfer_mm": 3},
                            regression_tolerance={"face_chamfer_mm": 0.5})
        result = gate([case(face=1.5, nose=0.4)], [case()], config)
        self.assertTrue(result.passed, result.checks)
        config = GateConfig(regression_tolerance={"*_mm": 0.2})
        result = gate([case(face=1.1, nose=0.4)], [case()], config)
        self.assertTrue(result.passed, result.checks)

    def test_nonfinite_metrics_cannot_pass_the_gate(self):
        self.assert_failed_check(gate([case(face=float("nan"))], None), "valid_metrics")

    def test_default_config_mappings_are_not_shared(self):
        first, second = GateConfig(), GateConfig()
        first.absolute_max["face_chamfer_mm"] = 100
        self.assertEqual(second.absolute_max["face_chamfer_mm"], 2)


class JsonTests(unittest.TestCase):
    def test_json_round_trip_preserves_success_failure_groups_and_view_metrics(self):
        original = [case(groups={"label": "sentetik-ç"}, extra={"view.front.landmark_mean_px": 2}),
                    case("b", failed=True)]
        encoded = results_to_json(original)
        restored = results_from_json(json.loads(json.dumps(encoded, allow_nan=False)))
        self.assertEqual(restored, original)
        self.assertEqual(results_from_json(results_to_json([])), [])
        encoded[0]["groups"]["label"] = "changed"
        encoded[0]["metrics"]["face_chamfer_mm"] = 100
        self.assertEqual(original[0].groups["label"], "sentetik-ç")
        self.assertEqual(restored[0].metrics["face_chamfer_mm"], 1)

    def test_json_rejects_corrupt_records(self):
        valid = results_to_json([case()])[0]
        invalid = (
            None, {}, "[]", [None], [{}], [valid | {"unknown": 1}],
            [valid | {"case_id": 1}], [valid | {"participant_id": None}],
            [valid | {"status": "unknown"}], [valid | {"groups": {"age": 5}}],
            [valid | {"metrics": {"face_chamfer_mm": float("nan")}}],
            [valid | {"metrics": {"face_chamfer_mm": float("inf")}}],
            [valid | {"metrics": {"face_chamfer_mm": True}}],
            [valid | {"metrics": {"face_chamfer_mm": "1"}}],
            [valid | {"error": "unexpected"}], [valid | {"status": "failed"}],
        )
        for obj in invalid:
            with self.subTest(obj=obj), self.assertRaises(ValueError):
                results_from_json(obj)

    def test_nonfinite_metrics_cannot_be_serialized(self):
        with self.assertRaises(ValueError):
            results_to_json([case(face=float("inf"))])


if __name__ == "__main__":
    unittest.main()
