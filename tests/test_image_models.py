from codex_usage.image_models import (
    ImageModelFamily,
    ImageOperation,
    ImageOperationKind,
    ImageOutcome,
    normalize_image_model,
)


def test_unknown_future_gpt_image_identity_remains_visible_but_unpriced() -> None:
    future = normalize_image_model("gpt-image-2.6-orbit")

    assert future.recognized_image_activity is True
    assert future.family is ImageModelFamily.UNKNOWN
    assert future.pricing_key is None


def test_operation_identity_uses_source_generation_and_call_id_not_output_count() -> None:
    operation = ImageOperation(
        source_generation=12,
        tool_call_id="call-7",
        timestamp_us=1,
        task_id="task",
        root_task_id="root",
        usage_role="root",
        turn_id="turn",
        project_key="project",
        project_label="Project",
        kind=ImageOperationKind.EDIT_REFERENCE,
        outcome=ImageOutcome.SUCCEEDED,
        output_count=3,
    )

    assert operation.operation_key == (12, "call-7")
    assert operation.output_count == 3
