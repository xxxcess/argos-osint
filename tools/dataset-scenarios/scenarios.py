"""Versioned, random-access Fleetworks synthetic benchmark. Pure standard library."""
from dataclasses import dataclass
from datetime import date, timedelta
from functools import lru_cache
from hashlib import sha256
import random

VERSION = "studio-synthetic-v1"
COUNT = 100_000
MAX_STUDIO_FIELDS = 64

# The same roles have different names and units in each domain. The final two
# vocabularies are deliberately absent from training.
DOMAINS = [
    ("logistics", "shipped_at", "depot", "transit_minutes", "carrier"),
    ("retail", "sold_at", "branch", "net_sales", "merchant"),
    ("weather", "reading_date", "station", "rain_mm", "sensor"),
    ("energy", "meter_date", "grid", "usage_kwh", "meter"),
    ("transport", "departed_at", "route", "delay_seconds", "operator"),
    ("agriculture", "harvest_date", "crop", "yield_kg", "farm"),
    ("manufacturing", "built_at", "line", "cycle_seconds", "machine"),
    ("education", "enrollment_date", "campus", "course_hours", "department"),
    ("water", "sample_date", "basin", "flow_lps", "gauge"),
    ("telecom", "received_at", "network", "latency_ms", "provider"),
]

# Family, core fields, analytical question. These are planted test conditions,
# not labels declaring a particular production product useful.
TASKS = [
    ("trend", "stamp value", "Which way does the ordered series move?"),
    ("within", "time group value", "How did the mean change within each group?"),
    ("mix", "time group value", "Did the changing mix of groups move the overall mean?"),
    ("flat", "time group value", "Is there any change in the weekly means?"),
    ("gap", "time group value", "Are the last two observed weeks consecutive?"),
    ("sparse", "time group value", "How much support does the later week have?"),
    ("cycle", "time count", "Does the series repeat every seven days?"),
    ("spike", "key value", "Which record contains the largest value?"),
    ("missing", "group value", "Which group has missing measurements?"),
    ("duplicate", "key group count", "How many business keys repeat?"),
    ("paired", "entity code", "How many distinct identifier pairs repeat?"),
    ("conflict", "entity code", "How many entities have conflicting codes?"),
    ("network", "entity partner", "How many distinct edges and partners occur?"),
    ("hierarchy", "key parent", "How many roots and parent links occur?"),
    ("leakage", "count flag target", "Does the flag reveal the outcome?"),
    ("future", "time later count target", "Which date feature occurs after the cutoff?"),
    ("clean", "count flag target", "Does the flag ever disagree with the outcome?"),
    ("correlation", "count value", "What is the exact affine relation between measures?"),
    ("segments", "group count", "How far apart are the two group means?"),
    ("hybrid", "time group value entity code", "Do weekly changes and corroborated links coexist?"),
]
TYPES = dict(time="date", stamp="timestamp", group="category", value="decimal", count="integer",
             entity="identifier", code="identifier", partner="identifier", key="identifier",
             parent="identifier", flag="boolean", target="binary", later="date")

# Independently composable typed fields. Some bundles carry a dependency rather
# than another independent random column.
CONTEXT = (
    ("sequence", "integer"), ("rate", "decimal"), ("active", "boolean"),
    ("district", "category"), ("recorded", "timestamp"), ("due", "date"),
    ("batch", "identifier"), ("priority", "ordinal"), ("comment", "text"),
    ("latitude", "latitude"), ("longitude", "longitude"), ("reading", "mixed"),
    ("duration", "duration"), ("version", "version"), ("adjusted", "derived_decimal"),
    ("zone", "nested_category"), ("status", "nullable_category"), ("tag", "multivalue"),
)
NOTES = ("Routine check", 'Review, "late"', "Café closed", "Zikomo kwambiri", "Recheck\nnext week")
STATES = ("open", "pending", "closed", "")
# A profile boundary, a full-analysis boundary, and a tail of larger cases.
SIZES = (32, 48, 64, 80, 96, 128, 255, 256, 257, 384)


@dataclass(frozen=True)
class Scenario:
    index: int
    domain: str
    split: str
    family: str
    question: str
    size: int
    seed: int
    fields: tuple  # (role, type, public name), in CSV order
    base: int
    delta: int
    epoch: date
    order: str

    @property
    def columns(self):
        return [name for _, _, name in self.fields]

    @property
    def shape(self):
        # Deliberately ignores names, order, family, seed, row count and values.
        types = sorted(kind for _, kind, _ in self.fields)
        return sha256("|".join(types).encode()).hexdigest()

    def rows(self):
        return generate(self)


def scenario(index, *, rows=None, width=None):
    if not 0 <= index < COUNT:
        raise ValueError("scenario ID must be 0..99999")
    slot, task = divmod(index, len(TASKS))
    family, roles, question = TASKS[task]
    domain_id = (slot + slot // 100 + 7 * task) % len(DOMAINS)
    domain, when, group, metric, entity = DOMAINS[domain_id]
    split = "train" if domain_id < 8 else ("calibration" if domain_id == 8 else "test")
    seed = int.from_bytes(sha256(f"{VERSION}/{index}".encode()).digest()[:8], "big")
    rng = random.Random(seed)
    # Cycle sizes independently of the domain and family schedule.
    size = SIZES[rng.randrange(len(SIZES))]
    if slot % 100 == 99:
        size = (4096, 4097, 8192)[(slot // 100 + task) % 3]
    if slot == 4999:
        size = 48_000
    if rows is not None:
        if not 16 <= rows <= 10_000_000:
            raise ValueError("rows must be 16..10000000")
        size = rows

    labels = dict(time=when, stamp=when, group=group, value=metric, count="units",
                  key="record_id", entity=entity, partner="partner_id", code="reference",
                  parent="parent_id", target="outcome", flag="eligible", later="closed_at")
    fields = [(r, TYPES[r], labels[r]) for r in roles.split()]
    # Multiplication by an odd number permutes 18-bit masks. Different IDs
    # cannot reuse the same subset of optional roles across partitions.
    mask = (index * 158003) % (1 << len(CONTEXT))
    selected = [item for bit, item in enumerate(CONTEXT) if mask & (1 << bit)]
    # Make each mask recoverable even from just the unordered type counts.
    # Core roles use at most two dates or IDs and one of any other kind.
    # Optional bundles above those counts distinguish genuine structural changes.
    bundle = []
    for item in selected:
        kind = item[1]
        copies = 3 if kind in ("date", "identifier") else 2 if kind in TYPES.values() else 1
        bundle.extend([item] * copies)
    if width is None:
        n = len(bundle)
        if slot % 50 == 49:
            n = MAX_STUDIO_FIELDS - len(fields)
        elif slot % 7 == 6:
            n += len(selected)
    else:
        if not len(fields) <= width <= 256:
            raise ValueError(f"width must be {len(fields)}..256 for {family}")
        n = width - len(fields)
    if n and not selected:
        selected = list(CONTEXT)
    copies = {}
    for k in range(n):
        name, kind = bundle[k] if k < len(bundle) else selected[(k - len(bundle)) % len(selected)]
        copy = copies.get(name, 0)
        copies[name] = copy + 1
        role = f"{name}_{copy}"
        fields.append((role, kind, role if copy else name))
    # Mix informative names, opaque columns, and natural-language headers.
    naming = rng.randrange(4)
    rng.shuffle(fields)
    if naming == 0:
        fields = [(r, t, f"f{i:03}") for i, (r, t, _) in enumerate(fields)]
    elif naming == 1:
        fields = [(r, t, h.replace("_", " ").title()) for r, t, h in fields]
    epoch = date(2018, 1, 1) + timedelta(weeks=rng.randrange(360))
    return Scenario(index, domain, split, family, question, size, seed, tuple(fields),
                    rng.randint(8, 380), rng.randint(3, 77), epoch,
                    rng.choice(("ordered", "reverse", "interleaved")))


@lru_cache(maxsize=1024)
def day(epoch, offset):
    return (epoch + timedelta(days=offset)).isoformat()


def context_value(name, j, i, x, amount, epoch):
    z = (x * (2 * j + 1) + j * 1777) % 100003
    if name == "sequence":
        return i * (j + 1) + j
    if name == "rate":
        return f"{z / 137:.3f}"
    if name == "active":
        return ("false", "true")[(z // 7) % 2]
    if name == "district":
        return f"district-{z % (5 + j)}"
    if name == "recorded":
        return f"{day(epoch, z % 31)}T{z % 24:02}:00:00Z"
    if name == "due":
        return day(epoch, z % 120)
    if name == "batch":
        return f"B{(i + j) // (4 + j):05}"
    if name == "priority":
        return ("low", "medium", "high")[(z // 5) % 3]
    if name == "comment":
        return NOTES[z % len(NOTES)]
    if name == "latitude":
        return f"{z / 1000 - 50:.4f}"
    if name == "longitude":
        return f"{(z * 73) % 36000 / 100 - 180:.4f}"
    if name == "reading":
        return "offline" if z % 6 == 0 else z
    if name == "duration":
        return f"PT{z % 360}M"
    if name == "version":
        return f"v{z % 4}.{z % 13}"
    if name == "adjusted":
        return "" if amount == "" else f"{float(amount) * (j + 2) + 1:.2f}"
    if name == "zone":
        return f"zone-{(z % (5 + j)) // 2}"
    if name == "status":
        return STATES[z % 4]
    if name == "tag":
        return f"set-{z % 3}|type-{z % 17}"
    raise ValueError(f"{name}_{j}")


def generate(s):
    """Stream in physical CSV order. No allocation proportional to row count."""
    n, family, base, delta = s.size, s.family, s.base, s.delta
    cut = n - 1 if family == "sparse" else n // 2
    roles = [role for role, _, _ in s.fields]
    # Context roles and copy numbers are fixed for the entire CSV.
    extra = []
    for role in roles:
        if role not in TYPES:
            name, suffix = role.rsplit("_", 1)
            extra.append((role, name, int(suffix)))
    measure = "value" if "value" in roles else "count"
    step = 1 + s.seed % 29
    pair_size = 2 + (s.seed // 5) % 5
    groups = 2 + (s.seed // 7) % 5
    for pos in range(n):
        i = pos
        if s.order == "reverse":
            i = n - pos - 1
        elif s.order == "interleaved":
            i = pos // 2 if pos % 2 == 0 else n - 1 - pos // 2
        x = (s.seed + i * 7919 * step) % 100003
        late = i >= cut
        group = i % (groups if family in ("within", "hybrid", "gap", "sparse") else 2)
        if family == "mix":
            group = int(i % 4 < (3 if late else 1))
        count = base + x % 101
        value = base + group * 16 + 0.25
        offset = (14 if family == "gap" else 7) * late + i % 7
        if family in ("within", "hybrid") and late:
            value += delta if s.seed % 2 else -min(delta, base - 1)
        elif family == "flat":
            value = base + 0.25
        elif family == "trend":
            value = base + 0.25 + i * (1 if s.seed % 2 else -1) / 10
        elif family == "cycle":
            count = base + i % 7
            offset = i % 70000
        elif family == "spike" and i == (n - 1 if s.seed % 2 else s.seed % n):
            value += 1000
        elif family == "missing" and group and i % 4 == 1:
            value = ""
        elif family == "correlation":
            value = count * 3 + 0.25
        elif family == "segments":
            count = base + group * delta
        key = i // 2 if family == "duplicate" else i
        entity = i % 4 if family == "network" else i // pair_size
        outcome = (i // 2) % 2
        core = dict(group=f"G{group}", value="" if value == "" else f"{value:.2f}", count=count,
                    time=day(s.epoch, offset), key=f"R{key}", entity=f"E{entity}",
                    code=f"C{i if family == 'conflict' else entity}", target=outcome,
                    flag=("false", "true")[outcome if family == "leakage" else i % 2])
        if family == "trend":
            core["stamp"] = f"{day(s.epoch, i // 1440)}T{i // 60 % 24:02}:{i % 60:02}:00Z"
        elif family == "future":
            core["later"] = day(s.epoch, offset + 10)
        elif family == "hierarchy":
            core["parent"] = f"R{(i - 1) // 2}" if i else ""
        elif family == "network":
            core["partner"] = f"P{(i // 4) % 3}"
        for role, name, copy in extra:
            core[role] = context_value(name, copy, i, x, core[measure], s.epoch)
        yield [core[r] for r in roles]
