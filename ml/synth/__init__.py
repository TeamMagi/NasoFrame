"""Synthetic face data generation; lazy exports keep the module CLI clean."""

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from ml.synth.pipeline import SynthConfig, generate_dataset, verify_dataset

__all__ = ["SynthConfig", "generate_dataset", "verify_dataset"]


def __getattr__(name):
    if name in __all__:
        from ml.synth import pipeline

        return getattr(pipeline, name)
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
