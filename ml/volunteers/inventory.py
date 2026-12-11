"""Offline GOR-2 inventory for pseudonymous, quality-checked capture bundles."""

import argparse
import json
import sqlite3
import sys
from contextlib import closing
from datetime import date, datetime, timezone
from pathlib import Path
from uuid import UUID

_CHECKOUT = Path(__file__).resolve().parents[2]
_SPLITS = ("reference", "validation", "training")
_SCHEMA = """
BEGIN IMMEDIATE;
CREATE TABLE inventory (
    mode TEXT NOT NULL CHECK (mode IN ('pilot', 'synthetic'))
);
CREATE TABLE consent (
    consent_id TEXT PRIMARY KEY NOT NULL,
    participant_id TEXT NOT NULL UNIQUE,
    split TEXT NOT NULL CHECK (split IN ('reference', 'validation', 'training')),
    form_version INTEGER NOT NULL CHECK (form_version > 0),
    signed_on TEXT NOT NULL,
    valid_through TEXT NOT NULL CHECK (signed_on <= valid_through),
    evaluation INTEGER NOT NULL CHECK (evaluation IN (0, 1)),
    training INTEGER NOT NULL CHECK (training IN (0, 1)),
    evaluation_revoked_on TEXT,
    training_revoked_on TEXT,
    CHECK ((split = 'training' AND training = 1) OR (split != 'training' AND evaluation = 1))
);
CREATE TABLE capture_session (
    session_id TEXT PRIMARY KEY NOT NULL,
    consent_id TEXT NOT NULL REFERENCES consent(consent_id),
    captured_on TEXT NOT NULL
);
CREATE TABLE sample (
    asset_id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL REFERENCES capture_session(session_id),
    kind TEXT NOT NULL CHECK (kind IN ('photos', 'video', 'scan')),
    source_id TEXT NOT NULL,
    UNIQUE (session_id, kind)
);
PRAGMA user_version = 1;
"""
_ACTIVE_FOR_SPLIT = """
    valid_through >= :today AND signed_on <= :today
    AND CASE WHEN split = 'training' THEN training = 1 AND training_revoked_on IS NULL
             ELSE evaluation = 1 AND evaluation_revoked_on IS NULL END
"""
_COMPLETE_SESSIONS = """
    SELECT session_id FROM sample GROUP BY session_id HAVING COUNT(*) = 3
"""


class InventoryError(Exception):
    """An inventory command cannot be applied."""


def _uuid(value: str) -> str:
    try:
        key = UUID(value)
    except ValueError as error:
        raise argparse.ArgumentTypeError("expected a random UUIDv4") from error
    if key.version != 4:
        raise argparse.ArgumentTypeError("expected a random UUIDv4")
    return str(key)


def _iso_date(value: str) -> str:
    try:
        return date.fromisoformat(value).isoformat()
    except ValueError as error:
        raise argparse.ArgumentTypeError("expected YYYY-MM-DD") from error


def _database_path(value: Path) -> Path:
    path = value.resolve()
    if path.is_relative_to(_CHECKOUT) or any(
        (parent / ".git").exists() for parent in path.parents
    ):
        raise InventoryError("place the inventory database outside Git working trees")
    return path


def _add_consent(db: sqlite3.Connection, args: argparse.Namespace, today: str) -> None:
    if not args.signed_on <= today <= args.valid_through:
        raise InventoryError("the signed consent must cover today")
    allowed = args.training if args.split == "training" else args.evaluation
    if not allowed:
        raise InventoryError(
            "the selected split requires its corresponding consent purpose"
        )
    db.execute(
        """
        INSERT INTO consent (
            consent_id, participant_id, split, form_version, signed_on, valid_through,
            evaluation, training
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
        """,
        (
            args.consent,
            args.participant,
            args.split,
            args.form_version,
            args.signed_on,
            args.valid_through,
            args.evaluation,
            args.training,
        ),
    )


def _record_session(
    db: sqlite3.Connection, args: argparse.Namespace, today: str
) -> None:
    assets = (
        ("photos", args.photos, args.phone_source),
        ("video", args.video, args.phone_source),
        ("scan", args.scan, args.scan_source),
    )
    if not (args.photos or args.video or args.scan):
        raise InventoryError("provide at least one quality-checked capture bundle")
    if bool(args.phone_source) != bool(args.photos or args.video):
        raise InventoryError(
            "provide a phone source exactly when recording photos or video"
        )
    if bool(args.scan_source) != bool(args.scan):
        raise InventoryError("provide a scan source exactly when recording a scan")

    consent = db.execute(
        f"SELECT signed_on FROM consent WHERE consent_id = :id AND ({_ACTIVE_FOR_SPLIT})",
        {"id": args.consent, "today": today},
    ).fetchone()
    if consent is None:
        raise InventoryError("an active consent for the assigned split is required")
    if not consent["signed_on"] <= args.captured_on <= today:
        raise InventoryError("capture date must be from the consent date through today")
    db.execute(
        "INSERT INTO capture_session (session_id, consent_id, captured_on) VALUES (?, ?, ?)",
        (args.session, args.consent, args.captured_on),
    )
    db.executemany(
        "INSERT INTO sample (session_id, kind, asset_id, source_id) VALUES (?, ?, ?, ?)",
        [
            (args.session, kind, asset_id, source_id)
            for kind, asset_id, source_id in assets
            if asset_id
        ],
    )


def _revoke(db: sqlite3.Connection, args: argparse.Namespace, today: str) -> None:
    cursor = db.execute(
        """
        UPDATE consent SET
            evaluation_revoked_on = CASE WHEN evaluation = 1 AND :purpose IN ('evaluation', 'all')
                THEN COALESCE(evaluation_revoked_on, :today) ELSE evaluation_revoked_on END,
            training_revoked_on = CASE WHEN training = 1 AND :purpose IN ('training', 'all')
                THEN COALESCE(training_revoked_on, :today) ELSE training_revoked_on END
        WHERE consent_id = :id
        """,
        {"id": args.consent, "purpose": args.purpose, "today": today},
    )
    if cursor.rowcount != 1:
        raise InventoryError("consent record was not found")


def _eligible_samples(db: sqlite3.Connection, split: str, today: str):
    return db.execute(
        f"""
        SELECT c.participant_id, c.consent_id, c.split, c.valid_through,
               s.session_id, s.captured_on, a.kind, a.asset_id, a.source_id
        FROM consent AS c
        JOIN capture_session AS s ON s.consent_id = c.consent_id
        JOIN sample AS a ON a.session_id = s.session_id
        WHERE c.split = :split AND ({_ACTIVE_FOR_SPLIT})
          AND s.captured_on <= :today
          AND (:split != 'reference' OR s.session_id IN ({_COMPLETE_SESSIONS}))
        ORDER BY c.participant_id, s.session_id, a.kind
        """,
        {"split": split, "today": today},
    )


def _cohort(db: sqlite3.Connection, today: str, mode: str) -> dict[str, int | str]:
    rows = db.execute(
        f"""
        SELECT c.participant_id, c.split, COUNT(*) AS bundles
        FROM consent AS c
        JOIN capture_session AS s ON s.consent_id = c.consent_id
        JOIN sample AS a ON a.session_id = s.session_id
        WHERE ({_ACTIVE_FOR_SPLIT}) AND s.captured_on <= :today
        GROUP BY s.session_id
        """,
        {"today": today},
    ).fetchall()
    complete = [
        row for row in rows if row["split"] == "reference" and row["bundles"] == 3
    ]
    return {
        "mode": mode,
        "participants_with_eligible_data": len({row["participant_id"] for row in rows}),
        "complete_reference_participants": len(
            {row["participant_id"] for row in complete}
        ),
        "complete_reference_sessions": len(complete),
    }


def _arguments(argv: list[str] | None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--db", type=Path, required=True, help="SQLite file outside the checkout"
    )
    commands = parser.add_subparsers(dest="command", required=True)

    init = commands.add_parser("init", help="create a pilot or synthetic inventory")
    init.add_argument("--mode", choices=("pilot", "synthetic"), required=True)

    consent = commands.add_parser(
        "add-consent", help="index a signed consent stored separately"
    )
    consent.add_argument("--consent", type=_uuid, required=True)
    consent.add_argument("--participant", type=_uuid, required=True)
    consent.add_argument("--split", choices=_SPLITS, required=True)
    consent.add_argument("--form-version", type=int, required=True)
    consent.add_argument("--signed-on", type=_iso_date, required=True)
    consent.add_argument("--valid-through", type=_iso_date, required=True)
    consent.add_argument("--evaluation", action="store_true")
    consent.add_argument("--training", action="store_true")

    session = commands.add_parser(
        "record-session", help="index quality-checked bundles atomically"
    )
    session.add_argument("--consent", type=_uuid, required=True)
    session.add_argument("--session", type=_uuid, required=True)
    session.add_argument("--captured-on", type=_iso_date, required=True)
    for name in ("photos", "video", "scan", "phone-source", "scan-source"):
        session.add_argument(f"--{name}", type=_uuid)

    revoke = commands.add_parser(
        "revoke", help="block future use under withdrawn consent"
    )
    revoke.add_argument("--consent", type=_uuid, required=True)
    revoke.add_argument(
        "--purpose", choices=("all", "evaluation", "training"), default="all"
    )

    eligible = commands.add_parser(
        "eligible", help="print currently eligible metadata as JSON"
    )
    eligible.add_argument("--split", choices=_SPLITS, required=True)
    commands.add_parser(
        "cohort", help="count unique participants with a complete reference session"
    )
    return parser.parse_args(argv)


def _run(db: sqlite3.Connection, args: argparse.Namespace):
    if args.command == "init":
        db.executescript(_SCHEMA)
        db.execute("INSERT INTO inventory (mode) VALUES (?)", (args.mode,))
        return {"mode": args.mode}

    if db.execute("PRAGMA user_version").fetchone()[0] != 1:
        raise InventoryError("unknown inventory format")
    mode = db.execute("SELECT mode FROM inventory").fetchone()["mode"]
    today = datetime.now(timezone.utc).astimezone().date().isoformat()
    if args.command == "eligible":
        return {
            "mode": mode,
            "samples": [dict(row) for row in _eligible_samples(db, args.split, today)],
        }
    if args.command == "cohort":
        return _cohort(db, today, mode)

    db.execute("BEGIN IMMEDIATE")
    if args.command == "add-consent":
        _add_consent(db, args, today)
    elif args.command == "record-session":
        _record_session(db, args, today)
    else:
        _revoke(db, args, today)
    return None


def main(argv: list[str] | None = None) -> int:
    args = _arguments(argv)
    try:
        path = _database_path(args.db)
        if args.command == "init" and path.exists():
            raise InventoryError("the inventory already exists")
        access = {"init": "rwc", "cohort": "ro", "eligible": "ro"}.get(
            args.command, "rw"
        )
        with closing(sqlite3.connect(f"{path.as_uri()}?mode={access}", uri=True)) as db:
            db.row_factory = sqlite3.Row
            db.execute("PRAGMA foreign_keys = ON")
            with db:
                result = _run(db, args)
    except InventoryError as error:
        print(f"inventory: {error}", file=sys.stderr)
        return 1
    except (OSError, sqlite3.Error, OverflowError):
        print(
            "inventory: database unavailable or duplicate/invalid record",
            file=sys.stderr,
        )
        return 1

    if result is not None:
        print(json.dumps(result, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
