
from codex_usage.image_models import ImageModelFamily, ImageModelVariant, NormalizedImageModel
from codex_usage.image_pricing import (
    IMAGE_PRICING_EFFECTIVE_FROM,
    ImageOutputEstimator,
    ImagePricingState,
    estimate_output_only_range,
)


def _model(family: ImageModelFamily, variant: ImageModelVariant = ImageModelVariant.UNKNOWN) -> NormalizedImageModel:
    return NormalizedImageModel(family, variant, family.value, True)


def test_output_only_range_discloses_that_inputs_are_excluded() -> None:
    result = estimate_output_only_range(
        output_count=2,
        estimator=ImageOutputEstimator(
            ImageModelFamily.GPT_IMAGE_2,
            frozenset((ImageModelVariant.UNKNOWN,)),
            1_000,
            3_000,
        ),
        model=_model(ImageModelFamily.GPT_IMAGE_2),
        at=IMAGE_PRICING_EFFECTIVE_FROM,
    )

    assert result.state is ImagePricingState.ESTIMATED_RANGE
    assert (result.low, result.high) == (0.06, 0.18)
    assert "text input" in result.excluded_components
    assert "reference image input" in result.excluded_components


def test_unknown_or_pre_rate_model_refuses_an_output_range() -> None:
    unknown = NormalizedImageModel(ImageModelFamily.UNKNOWN, ImageModelVariant.UNKNOWN, "gpt-image-2.6", True)
    result = estimate_output_only_range(
        output_count=1,
        estimator=ImageOutputEstimator(
            ImageModelFamily.GPT_IMAGE_2,
            frozenset((ImageModelVariant.UNKNOWN,)),
            1,
            2,
        ),
        model=unknown,
    )

    assert result.state is ImagePricingState.UNPRICED


def test_gpt_image_2_estimator_cannot_be_reused_for_gpt_image_2_5() -> None:
    result = estimate_output_only_range(
        output_count=1,
        estimator=ImageOutputEstimator(
            ImageModelFamily.GPT_IMAGE_2,
            frozenset((ImageModelVariant.UNKNOWN,)),
            1_000,
            3_000,
        ),
        model=_model(ImageModelFamily.GPT_IMAGE_2_5, ImageModelVariant.SUNBURST),
        at=IMAGE_PRICING_EFFECTIVE_FROM,
    )

    assert result.state is ImagePricingState.UNPRICED
