"""Scalar-only, reproducible JSON, Markdown and self-contained HTML reports."""

import json
from dataclasses import asdict
from hashlib import sha256
from html import escape
from pathlib import Path

from .aggregate import group_summaries, results_to_json, summarize

REPORT_SCHEMA_VERSION = 1


def _canonical(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True,
                      separators=(",", ":"), allow_nan=False)


def _stats(summary):
    return {name: asdict(stats) for name, stats in summary.items()}


def build_report(
    *, manifest, results, gate_decision, pipeline_name, pipeline_version,
    generated_at_utc, champion_ref=None, group_keys=(),
) -> dict:
    """Hash the canonical payload (excluding report_id) to identify its content.

    Only CaseResult records are serialized, never source manifests, pipeline
    metadata, input paths, consent references, meshes or view arrays. Callers
    must supply anonymous IDs/group labels and data-free error descriptions.
    """
    report = {
        "schema_version": REPORT_SCHEMA_VERSION,
        "generated_at_utc": generated_at_utc,
        "dataset_version": manifest.dataset_version,
        "split": manifest.split,
        "is_synthetic": manifest.is_synthetic,
        "pipeline": {"name": pipeline_name, "version": pipeline_version},
        "summary": _stats(summarize(results)),
        "groups": {
            key: {label: _stats(stats) for label, stats in
                  group_summaries(results, key).items()}
            for key in sorted(set(group_keys))
        },
        "gate": {
            "passed": gate_decision.passed,
            "mode": gate_decision.mode,
            "checks": [list(check) for check in gate_decision.checks],
            "deltas": dict(gate_decision.deltas),
        },
        "champion_ref": champion_ref,
        "cases": results_to_json(results),
    }
    report["report_id"] = sha256(_canonical(report).encode("utf-8")).hexdigest()[:16]
    return report


def _worst_cases(report):
    # Failures first, then nose error (face error as fallback), all in mm.
    def severity(case):
        metrics = case["metrics"]
        return (case["status"] != "failed",
                -metrics.get("nose_chamfer_mm", metrics.get("face_chamfer_mm", 0)),
                case["case_id"])

    return sorted(report["cases"], key=severity)[:5]


def _tables(report):
    yield "Özet (katılımcı ağırlıklı)", ["Metrik", "N", "Ortalama", "Medyan", "P95", "Maksimum"], [
        [name, stats["count"], *(f"{stats[key]:.6g}" for key in ("mean", "median", "p95", "max"))]
        for name, stats in sorted(report["summary"].items())
    ]
    yield "Kapı kontrolleri", ["Kontrol", "Sonuç", "Açıklama"], [
        [name, "GEÇTİ" if passed else "KALDI", detail]
        for name, passed, detail in report["gate"]["checks"]
    ]
    yield "Şampiyona göre farklar (aday − şampiyon)", ["Metrik", "Fark"], [
        [name, f"{value:.6g}"] for name, value in sorted(report["gate"]["deltas"].items())
    ]
    yield "En kötü 5 vaka (başarısızlar, ardından burun/yüz hatası)", [
        "Vaka", "Katılımcı", "Durum", "Burun (mm)", "Yüz (mm)", "Hata"
    ], [
        [case["case_id"], case["participant_id"], case["status"],
         case["metrics"].get("nose_chamfer_mm", "—"),
         case["metrics"].get("face_chamfer_mm", "—"), case["error"] or ""]
        for case in _worst_cases(report)
    ]
    for key, groups in sorted(report["groups"].items()):
        for label, summary in sorted(groups.items()):
            yield f"Grup: {key} / {label}", ["Metrik", "N", "Ortalama", "P95"], [
                [name, stats["count"], f"{stats['mean']:.6g}", f"{stats['p95']:.6g}"]
                for name, stats in sorted(summary.items())
            ]


def _md(value):
    return escape(str(value)).replace("\\", "\\\\").replace("|", "\\|").replace(
        "\r", " "
    ).replace("\n", " ").replace("`", "&#96;")


def write_report(report, out_dir) -> dict[str, Path]:
    """Write exactly three scalar report artifacts, without external resources."""
    out_dir = Path(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    paths = {kind: out_dir / f"report.{kind}" for kind in ("json", "md", "html")}
    paths["json"].write_text(_canonical(report) + "\n", encoding="utf-8")
    status = "GEÇTİ" if report["gate"]["passed"] else "KALDI"
    metadata = [
        f"Rapor: {report['report_id']}",
        f"UTC: {report['generated_at_utc']}",
        f"Veri seti: {report['dataset_version']} / {report['split']}",
        f"Sentetik: {report['is_synthetic']}",
        f"Pipeline: {report['pipeline']['name']} / {report['pipeline']['version']}",
        f"Kapı: {status} ({report['gate']['mode']})",
        f"Şampiyon: {report['champion_ref'] or '—'}",
    ]
    markdown = ["# Değerlendirme raporu", "", *(_md(line) + "  " for line in metadata), ""]
    html = [
        '<!doctype html><html lang="tr"><head><meta charset="utf-8">',
        '<meta name="viewport" content="width=device-width, initial-scale=1">',
        "<title>Değerlendirme raporu</title><style>",
        "body{font:15px system-ui,sans-serif;margin:2rem;color:#182330;background:#fff}",
        "table{border-collapse:collapse;margin:1rem 0;max-width:100%}",
        "th,td{padding:.5rem;border:1px solid #ccc;text-align:left;overflow-wrap:anywhere}",
        "th{background:#eef2f6}h2{margin-top:2rem}</style></head><body>",
        "<h1>Değerlendirme raporu</h1>",
        *(f"<p>{escape(line)}</p>" for line in metadata),
    ]
    for title, headers, rows in _tables(report):
        markdown.extend([f"## {_md(title)}", "",
                         "| " + " | ".join(map(_md, headers)) + " |",
                         "| " + " | ".join("---" for _ in headers) + " |"])
        markdown.extend("| " + " | ".join(map(_md, row)) + " |" for row in rows)
        markdown.append("")
        html.extend([f"<h2>{escape(title)}</h2><table><thead><tr>",
                     *(f"<th>{escape(str(cell))}</th>" for cell in headers),
                     "</tr></thead><tbody>"])
        for row in rows:
            html.append("<tr>" + "".join(f"<td>{escape(str(cell))}</td>" for cell in row) + "</tr>")
        html.append("</tbody></table>")
    html.append("</body></html>")
    paths["md"].write_text("\n".join(markdown), encoding="utf-8")
    paths["html"].write_text("\n".join(html), encoding="utf-8")
    return paths
