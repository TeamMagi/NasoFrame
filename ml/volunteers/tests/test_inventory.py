"""Exercise GOR-2 commands with generated IDs and temporary inventories."""

import io
import json
import unittest
from contextlib import redirect_stderr, redirect_stdout
from datetime import datetime
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
from uuid import uuid4

from ml.volunteers import inventory

_SIGNED = "2026-12-07"
_TODAY = "2026-12-10"
_LAST_DAY = "2026-12-17"


class InventoryTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory(prefix="gor2-synthetic-")
        self.addCleanup(folder.cleanup)
        self.db = Path(folder.name) / "synthetic inventory.sqlite3"
        self.phone, self.scanner = str(uuid4()), str(uuid4())
        self.assertEqual(
            self.command("init", "--mode", "synthetic"), {"mode": "synthetic"}
        )

    def command(self, *args, today=_TODAY, exit_code=0):
        output = io.StringIO()
        errors = io.StringIO()
        with (
            patch.object(inventory, "datetime") as clock,
            redirect_stdout(output),
            redirect_stderr(errors),
        ):
            clock.now.return_value = datetime.fromisoformat(
                f"{today}T12:00:00"
            ).astimezone()
            self.assertEqual(
                inventory.main(["--db", str(self.db), *args]),
                exit_code,
                errors.getvalue(),
            )
        if exit_code:
            return errors.getvalue()
        return json.loads(output.getvalue()) if output.getvalue() else None

    def add_consent(
        self, split="reference", purposes=("evaluation",), participant=None, exit_code=0
    ):
        participant = participant or str(uuid4())
        consent = str(uuid4())
        result = self.command(
            "add-consent",
            "--participant",
            participant,
            "--consent",
            consent,
            "--split",
            split,
            "--form-version",
            "1",
            "--signed-on",
            _SIGNED,
            "--valid-through",
            _LAST_DAY,
            *(f"--{purpose}" for purpose in purposes),
            exit_code=exit_code,
        )
        return result if exit_code else (participant, consent)

    def record(
        self, consent, *, bundles=None, session=None, captured_on=_TODAY, exit_code=0
    ):
        bundles = (
            bundles
            if bundles is not None
            else {kind: str(uuid4()) for kind in ("photos", "video", "scan")}
        )
        session = session or str(uuid4())
        args = [
            "record-session",
            "--consent",
            consent,
            "--session",
            session,
            "--captured-on",
            captured_on,
        ]
        for kind, asset in bundles.items():
            args.extend((f"--{kind}", asset))
        if "photos" in bundles or "video" in bundles:
            args.extend(("--phone-source", self.phone))
        if "scan" in bundles:
            args.extend(("--scan-source", self.scanner))
        result = self.command(*args, exit_code=exit_code)
        return result if exit_code else session

    def test_synthetic_cohort_counts_people_and_complete_sessions(self):
        for _ in range(12):
            _, consent = self.add_consent()
            self.record(consent)
        self.record(consent)
        self.assertEqual(
            self.command("cohort"),
            {
                "mode": "synthetic",
                "participants_with_eligible_data": 12,
                "complete_reference_participants": 12,
                "complete_reference_sessions": 13,
            },
        )
        self.command("revoke", "--consent", consent)
        self.assertEqual(self.command("cohort")["complete_reference_participants"], 11)
        self.assertEqual(self.command("cohort")["complete_reference_sessions"], 11)

    def test_packages_from_different_sessions_do_not_form_one_reference(self):
        _, consent = self.add_consent()
        self.record(consent, bundles={"photos": str(uuid4()), "scan": str(uuid4())})
        self.record(consent, bundles={"video": str(uuid4())})
        tally = self.command("cohort")
        self.assertEqual(tally["participants_with_eligible_data"], 1)
        self.assertEqual(tally["complete_reference_participants"], 0)
        self.assertEqual(
            self.command("eligible", "--split", "reference")["samples"], []
        )

    def test_consent_scopes_do_not_override_the_participant_split(self):
        participant, reference = self.add_consent(purposes=("evaluation", "training"))
        _, training = self.add_consent(split="training", purposes=("training",))
        _, validation = self.add_consent(split="validation")
        for consent in (reference, training, validation):
            self.record(consent)
        self.assertIn("requires", self.add_consent(split="training", exit_code=1))
        duplicate = self.add_consent(
            split="training",
            purposes=("training",),
            participant=participant,
            exit_code=1,
        )
        self.assertIn("duplicate", duplicate)
        for split, consent in (
            ("training", training),
            ("validation", validation),
            ("reference", reference),
        ):
            samples = self.command("eligible", "--split", split)["samples"]
            self.assertEqual(len(samples), 3)
            self.assertEqual({row["consent_id"] for row in samples}, {consent})

    def test_withdrawal_is_scoped_immediate_and_idempotent(self):
        _, consent = self.add_consent(purposes=("evaluation", "training"))
        self.record(consent)
        self.command("revoke", "--consent", consent, "--purpose", "training")
        self.assertEqual(self.command("cohort")["complete_reference_participants"], 1)
        for _ in range(2):
            self.command("revoke", "--consent", consent, "--purpose", "evaluation")
        self.assertEqual(self.command("cohort")["participants_with_eligible_data"], 0)
        self.assertIn("active consent", self.record(consent, exit_code=1))

    def test_expiry_excludes_data_after_the_last_allowed_day(self):
        _, consent = self.add_consent()
        self.record(consent)
        self.assertEqual(
            self.command("cohort", today=_LAST_DAY)["complete_reference_participants"],
            1,
        )
        after = self.command("eligible", "--split", "reference", today="2026-12-18")
        self.assertEqual(after["samples"], [])
        self.assertEqual(
            self.command("cohort", today="2026-12-18")[
                "participants_with_eligible_data"
            ],
            0,
        )

    def test_requires_prior_consent_and_retains_linked_sample_metadata(self):
        participant, consent = self.add_consent(
            split="training", purposes=("training",)
        )
        self.assertIn("active consent", self.record(str(uuid4()), exit_code=1))
        self.assertIn(
            "capture date", self.record(consent, captured_on="2026-12-06", exit_code=1)
        )
        self.assertIn(
            "capture date", self.record(consent, captured_on="2026-12-11", exit_code=1)
        )
        asset = str(uuid4())
        session = self.record(consent, bundles={"photos": asset})
        self.assertEqual(
            self.command("eligible", "--split", "training")["samples"],
            [
                {
                    "participant_id": participant,
                    "consent_id": consent,
                    "split": "training",
                    "valid_through": _LAST_DAY,
                    "session_id": session,
                    "captured_on": _TODAY,
                    "kind": "photos",
                    "asset_id": asset,
                    "source_id": self.phone,
                }
            ],
        )

    def test_duplicate_asset_failure_rolls_back_the_whole_new_session(self):
        _, consent = self.add_consent(split="training", purposes=("training",))
        old_scan = str(uuid4())
        self.record(consent, bundles={"scan": old_scan})
        session = str(uuid4())
        photos = str(uuid4())
        error = self.record(
            consent,
            session=session,
            bundles={"photos": photos, "scan": old_scan},
            exit_code=1,
        )
        self.assertIn("duplicate", error)
        self.assertEqual(
            len(self.command("eligible", "--split", "training")["samples"]), 1
        )
        self.record(
            consent, session=session, bundles={"photos": photos, "scan": str(uuid4())}
        )
        self.assertEqual(
            len(self.command("eligible", "--split", "training")["samples"]), 3
        )

    def test_rejects_repository_storage_and_cannot_relabel_synthetic_database(self):
        self.assertIn(
            "already exists", self.command("init", "--mode", "pilot", exit_code=1)
        )
        self.assertEqual(self.command("cohort")["mode"], "synthetic")
        self.db = inventory._CHECKOUT / f"test-only-{uuid4()}.sqlite3"
        self.assertIn(
            "outside Git", self.command("init", "--mode", "synthetic", exit_code=1)
        )
        self.assertFalse(self.db.exists())


if __name__ == "__main__":
    unittest.main()
