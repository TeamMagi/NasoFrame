"""Turkish command line interface for one-shot and scheduled evaluation runs."""

import argparse
import shlex
import sys
from pathlib import Path

from .runner import run_evaluation
from .synthetic_refset import make_synthetic_refset


class _Parser(argparse.ArgumentParser):
    def format_usage(self):
        return super().format_usage().replace("usage:", "Kullanım:")

    def format_help(self):
        return (super().format_help().replace("usage:", "Kullanım:")
                .replace("options:", "Seçenekler:")
                .replace("show this help message and exit", "Bu yardım mesajını göster ve çık"))

    def error(self, message):
        for source, target in (
            ("the following arguments are required:", "şu argümanlar gerekli:"),
            ("one of the arguments", "şu argümanlardan biri"),
            ("is required", "gerekli"),
            ("unrecognized arguments:", "tanınmayan argümanlar:"),
            ("not allowed with argument", "şu argümanla birlikte kullanılamaz:"),
            ("expected one argument", "bir değer bekleniyor"),
            ("invalid int value", "geçersiz tamsayı"),
            ("invalid float value", "geçersiz ondalık sayı"),
            ("argument ", "argüman "),
        ):
            message = message.replace(source, target)
        self.print_usage(sys.stderr)
        self.exit(2, f"Girdi hatası: {message}\n")


def _command(value):
    # POSIX quoting is stable on both platforms; preserve Windows backslashes
    # by putting Windows executable paths inside double quotes (README example).
    try:
        command = shlex.split(value)
    except ValueError as exc:
        raise argparse.ArgumentTypeError("Komut tırnakları eşleşmiyor.") from exc
    if not command:
        raise argparse.ArgumentTypeError("Pipeline komutu boş olamaz.")
    return command


def main(argv=None) -> int:
    argv = list(sys.argv[1:] if argv is None else argv)
    if argv[:1] == ["make-synthetic"]:
        parser = _Parser(description="Prosedürel sentetik referans seti üret.")
        parser.add_argument("--out", required=True, type=Path, help="Çıktı klasörü")
        parser.add_argument("--cases", type=int, default=6, help="Vaka sayısı")
        parser.add_argument("--participants", type=int, default=3, help="Katılımcı sayısı")
        parser.add_argument("--seed", type=int, default=0, help="Rastgelelik tohumu")
        parser.add_argument("--perturb-mm", type=float, default=0.5, help="Bozulma (mm)")
        args = parser.parse_args(argv[1:])
        try:
            path = make_synthetic_refset(args.out, cases=args.cases, participants=args.participants,
                                         seed=args.seed, perturb_mm=args.perturb_mm)
        except ValueError:
            print("Girdi hatası: sentetik set parametrelerini kontrol edin.", file=sys.stderr)
            return 2
        except Exception:  # noqa: BLE001 - CLI boundary maps unexpected failures to exit 3.
            print("Sentetik set yazılırken beklenmeyen hata oluştu.", file=sys.stderr)
            return 3
        print(f"Sentetik referans manifesti yazıldı: {path}")
        return 0
    parser = _Parser(description="GOR-8 referans set değerlendirmesi ve gece koşusu.",
                     epilog="Sentetik set: python -m ml.eval make-synthetic --out <klasör>")
    parser.add_argument("--manifest", required=True, type=Path, help="Referans manifesti")
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--predictions", type=Path, help="Vaka tahminlerinin kök klasörü")
    source.add_argument("--pipeline-cmd", type=_command, help="Vaka başına çalıştırılacak komut")
    parser.add_argument("--out", required=True, type=Path, help="Rapor klasörü")
    parser.add_argument("--champion", type=Path, help="Şampiyon report.json")
    parser.add_argument("--training-participants", type=Path, help="Satır başına eğitim katılımcı kodu")
    parser.add_argument("--tracking-uri", help="İsteğe bağlı MLflow sunucusu")
    parser.add_argument("--timeout-s", type=float, default=600, help="Vaka başına zaman aşımı (saniye)")
    parser.add_argument("--group-key", action="append", default=[], help="Grup özeti anahtarı (tekrarlanabilir)")
    args = parser.parse_args(argv)
    report, code = run_evaluation(
        args.manifest, args.predictions, args.out, pipeline_cmd=args.pipeline_cmd,
        champion_report=args.champion, training_participants=args.training_participants,
        timeout_s=args.timeout_s, tracking_uri=args.tracking_uri, group_keys=args.group_key,
    )
    if "error" in report:
        print(report["error"], file=sys.stderr)
    else:
        print(f"Kalite kapısı {'GEÇTİ' if code == 0 else 'KALDI'}; "
              f"rapor: {args.out / 'report.json'}")
    return code


if __name__ == "__main__":
    raise SystemExit(main())
