"""Available support and uncertainty for eligible negative candidates."""

from math import sqrt


def false_link_statistics(profiles):
    """95% Wilson interval over one seed's combined held-out episodes."""
    negatives = sum(profile['guard_eligible_negatives'] for profile in profiles)
    errors = sum(profile['candidate_false_links'] for profile in profiles)
    if not 0 <= errors <= negatives:
        raise ValueError('false links must be a subset of guard-eligible negatives')
    if negatives == 0:
        return {'negative_candidates': negatives, 'false_links': errors, 'rate': None, 'wilson95': None}
    proportion = errors / negatives
    z = 1.959963984540054
    denominator = 1 + z**2 / negatives
    center = (proportion + z**2 / (2 * negatives)) / denominator
    radius = z * sqrt(proportion * (1 - proportion) / negatives + z**2 / (4 * negatives**2)) / denominator
    return {
        'negative_candidates': negatives,
        'false_links': errors,
        'rate': proportion,
        'wilson95': [max(0, center - radius), min(1, center + radius)],
    }
