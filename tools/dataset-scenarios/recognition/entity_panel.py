"""Pair-level diagnostic on the Magellan Structured records mirrored by Ditto.

Use existing binary match labels. Group entire datasets by task, irrespective
of their original train/valid/test filenames. No raw field, pair ID, source,
or restaurant class enters the feature vector. This measures reranking of
preblocked pairs, not candidate retrieval or dataset-level recommendations.
"""
import re
import unicodedata
from pathlib import Path

# Assign semantically comparable roles before extracting similarities.
# Large sources use only one shard to bound the panel. Small ones use all.
ALL = ("train", "valid", "test")
SOURCES = {
    "Amazon-Google": ("train", ("test",), ("title", "manufacturer", "price")),
    "Walmart-Amazon": ("train", ("test",), ("title", "brand", "category", "price")),
    "Beer": ("tune", ALL, ("Beer_Name", "Brew_Factory_Name", "Style", "ABV")),
    "iTunes-Amazon": ("tune", ALL, ("Song_Name", "Artist_Name", "Album_Name", "Time")),
    "DBLP-ACM": ("test", ("test",), ("title", "authors", "venue", "year")),
    "Fodors-Zagats": ("test", ALL, ("name", "addr", "city", "type")),
}
FEATURE_NAMES = [
    "exact_title", "token_jaccard", "title_containment", "character_dice",
    "title_length_ratio", "shared_digits", "conflicting_digits",
    "primary_corroboration", "max_corroboration", "mean_corroboration",
    "joint_title_and_primary", "context_coverage",
]


def tokens(value):
    return tuple(re.findall(r"[^\W_]+", unicodedata.normalize("NFKC", value).casefold()))


def record(text, fields):
    chunks = re.split(r"\bCOL (\w+) VAL\b", text)
    values = dict(zip(chunks[1::2], chunks[2::2]))
    return tuple(tokens(values[field]) for field in fields)


def jaccard(a, b):
    return len(a & b) / max(1, len(a | b))


def grams(text):
    padded = " " + text + " "
    return {padded[i:i + 3] for i in range(len(text))}


def evidence(left, right):
    """Compute symmetric comparisons with missing values providing no support."""
    a, b = set(left[0]), set(right[0])
    ta, tb = " ".join(left[0]), " ".join(right[0])
    ga, gb = grams(ta), grams(tb)
    da, db = set(re.findall(r"\d+", ta)), set(re.findall(r"\d+", tb))
    context = [jaccard(set(x), set(y)) for x, y in zip(left[1:], right[1:])]
    overlap = jaccard(a, b)
    return [
        float(bool(ta) and ta == tb), overlap,
        len(a & b) / max(1, min(len(a), len(b))),
        2 * len(ga & gb) / max(1, len(ga) + len(gb)),
        min(len(ta), len(tb)) / max(1, len(ta), len(tb)),
        jaccard(da, db), float(bool(da and db) and da != db),
        context[0], max(context), sum(context) / len(context),
        overlap * context[0],
        sum(bool(x and y) for x, y in zip(left[1:], right[1:])) / len(context),
    ]


def examples(data_dir, partition=None):
    """Yield source, split, locator, numeric evidence, external match label."""
    prior_titles = {}
    for source, (split, shards, fields) in SOURCES.items():
        if partition is not None and split != partition:
            continue
        seen = {}
        for shard in shards:
            path = Path(data_dir) / f"er-{source}-{shard}.txt"
            with path.open(encoding="utf-8") as stream:
                for line_no, line in enumerate(stream, 1):
                    a, b, y = line.rstrip("\r\n").split("\t")
                    key = f"{source}-{shard}-{line_no}"
                    if y not in ("0", "1"):
                        raise ValueError(f"Invalid label at {key}")
                    pair = tuple(sorted((record(a, fields), record(b, fields))))
                    for row in pair:
                        if row[0] and prior_titles.setdefault(row[0], split) != split:
                            raise ValueError(f"Cross-split title at {key}")
                    if pair in seen:
                        if seen[pair] != y:
                            raise ValueError(f"Conflicting labels at {key}")
                        continue
                    seen[pair] = y
                    yield source, split, key, evidence(*pair), y == "1"
