"""Report schema, privacy boundary, deterministic IDs and safe rendering."""

import json
from dataclasses import replace
from hashlib import sha256
from html.parser import HTMLParser

from ml.eval import (
    CaseResult,
    build_report,
    gate,
    load_manifest,
    make_synthetic_refset,
    write_report,
)


def _report(tmp_path, results=None):
    manifest = load_manifest(make_synthetic_refset(tmp_path / "set", cases=1, participants=1))
    results = results or [CaseResult("case-000", "anonymous-001", {"sex": "group-a"}, "ok", None,
                                    {"face_chamfer_mm": 0.5, "nose_chamfer_mm": 0.3})]
    return build_report(
        manifest=replace(manifest, is_synthetic=False), results=results,
        gate_decision=gate(results, None), pipeline_name="test", pipeline_version="v1",
        generated_at_utc="2026-12-12T00:00:00Z", group_keys=("sex",),
    )


def test_schema_hash_privacy_and_canonical_json(tmp_path):
    report = _report(tmp_path)
    assert set(report) == {
        "schema_version", "report_id", "generated_at_utc", "dataset_version", "split",
        "is_synthetic", "pipeline", "summary", "groups", "gate", "champion_ref", "cases",
    }
    assert report["schema_version"] == 1
    assert report["cases"][0]["participant_id"] == "anonymous-001"
    assert report["groups"]["sex"]["group-a"] == report["summary"]
    assert report["summary"]["nose_chamfer_mm"]["count"] == 1
    payload = {key: value for key, value in report.items() if key != "report_id"}
    canonical = json.dumps(payload, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    assert report["report_id"] == sha256(canonical.encode()).hexdigest()[:16]
    paths = write_report(report, tmp_path / "reports")
    assert set(paths) == {"json", "md", "html"}
    text = paths["json"].read_text(encoding="utf-8")
    assert json.loads(text) == report
    assert text == json.dumps(report, sort_keys=True, separators=(",", ":"), ensure_ascii=False) + "\n"
    for forbidden in ("vertices_m", "faces", "reference_mesh", "consent_ref", "input_dir", str(tmp_path)):
        assert forbidden not in text
    assert _report(tmp_path)["report_id"] == report["report_id"]
    changed = _report(tmp_path, [CaseResult("case-000", "anonymous-001", {}, "failed", "failure", {})])
    assert changed["report_id"] != report["report_id"]


class _HTMLAudit(HTMLParser):
    def __init__(self):
        super().__init__()
        self.tags = []
        self.attrs = []

    def handle_starttag(self, tag, attrs):
        self.tags.append(tag)
        self.attrs.extend(attrs)


def test_html_escapes_all_dynamic_values_and_has_no_external_resources(tmp_path):
    attack = '<script src="https://evil.invalid/x">&</script>|\n'
    results = [CaseResult(attack, attack, {attack: attack}, "failed", attack, {})]
    report = _report(tmp_path, results)
    report["pipeline"]["name"] = attack
    report["groups"] = {attack: {attack: report["summary"]}}
    report["gate"]["checks"] = [[attack, False, attack]]
    report["champion_ref"] = attack
    paths = write_report(report, tmp_path / "reports")
    html = paths["html"].read_text(encoding="utf-8")
    assert "&lt;script" in html and "&amp;" in html and "&quot;" in html
    assert "<script" not in html
    audit = _HTMLAudit()
    audit.feed(html)
    assert not {"script", "link", "iframe", "img", "object"}.intersection(audit.tags)
    assert not any(key in {"src", "href"} or key.startswith("on") for key, _ in audit.attrs)
    assert "url(" not in html.lower() and "@import" not in html.lower()
    markdown = paths["md"].read_text(encoding="utf-8")
    assert "<script" not in markdown and "\\|" in markdown


def test_worst_five_include_failures_then_largest_nose_errors(tmp_path):
    results = [CaseResult(f"case-{i}", f"person-{i}", {}, "ok", None,
                          {"nose_chamfer_mm": float(i), "face_chamfer_mm": 0.0}) for i in range(7)]
    results.append(CaseResult("failed-case", "person-8", {}, "failed", "failure", {}))
    paths = write_report(_report(tmp_path, results), tmp_path / "reports")
    markdown = paths["md"].read_text(encoding="utf-8")
    assert markdown.index("failed-case") < markdown.index("case-6") < markdown.index("case-5")
    assert "case-3" in markdown and "case-2" not in markdown
