from codex_usage.model_presentation import (
    assign_model_color_slots,
)


def test_known_model_colors_are_stable_and_remaining_slots_are_unique() -> None:
    # Preserve this historical retained case ID. Known reservations are immutable;
    # finite fallback collisions/stability are covered by the new identity tests.
    models = (
        "gpt-6-astra",
        "gpt-6-sol",
        "gpt-6-luna",
        "gpt-5.6-sol",
        "gpt-5.6-terra",
        "gpt-5.6-luna",
    )
    slots = assign_model_color_slots(models)

    assert slots == {
        "gpt-6-astra": 0,
        "gpt-6-sol": 4,
        "gpt-6-luna": 5,
        "gpt-5.6-sol": 1,
        "gpt-5.6-terra": 2,
        "gpt-5.6-luna": 3,
    }
    assert assign_model_color_slots((*models, "gpt-6.1-sol")) == {
        **slots,
        "gpt-6.1-sol": 6,
    }
