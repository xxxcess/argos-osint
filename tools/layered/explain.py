"""Offline result narration. Numerical claims must be copied from scored receipts."""
import argparse
import json
import math
from pathlib import Path

import torch
from torch import nn

# Small controlled vocabulary. The decoder can phrase a relationship but
# cannot invent entities, values, causality, diagnoses or product actions.
FORMS = {
    "higher": ["<metric> rose from <old> to <new>", "<metric> increased from <old> to <new>"],
    "lower": ["<metric> fell from <old> to <new>", "<metric> decreased from <old> to <new>"],
    "equal": ["<metric> held at <old>", "<metric> stayed at <old>"],
}
LEXICON = sorted({token for forms in FORMS.values() for line in forms for token in line.split()}
                 | set(FORMS) | {"<end>"})
INDEX = {word: i for i, word in enumerate(LEXICON)}


class Narrator(nn.Module):
    """Local conditional language model trained only on permitted phrasings."""
    def __init__(self):
        super().__init__()
        self.embedding = nn.Embedding(len(INDEX), 8)
        self.recurrent = nn.GRU(8, 16, batch_first=True)
        self.output = nn.Linear(16, len(INDEX))

    def forward(self, tokens):
        return self.output(self.recurrent(self.embedding(tokens))[0])

    def fit(self):
        examples = [torch.tensor([INDEX[token] for token in [direction, *line.split(), "<end>"]])
                    for direction, forms in FORMS.items() for line in forms]
        seq = nn.utils.rnn.pad_sequence(examples, batch_first=True, padding_value=INDEX["<end>"])
        opt = torch.optim.Adam(self.parameters(), lr=.04)
        for _ in range(70):
            logits = self(seq[:, :-1])
            loss = nn.functional.cross_entropy(logits.transpose(1, 2), seq[:, 1:])
            opt.zero_grad()
            loss.backward()
            opt.step()
        return self.eval()

    @torch.inference_mode()
    def phrase(self, direction):
        seq = [INDEX[direction]]
        for _ in range(8):
            token = int(self(torch.tensor([seq]))[0, -1].argmax())
            if token == INDEX["<end>"]:
                break
            seq.append(token)
        proposal = " ".join(LEXICON[i] for i in seq[1:])
        return proposal if proposal in FORMS[direction] else FORMS[direction][0]


def sentence(model, label, old, new):
    if not all(math.isfinite(x) and 0 <= x <= 1 for x in (old, new)):
        raise ValueError("invalid rate")
    before, after = round(old*100, 2), round(new*100, 2)
    direction = "higher" if after > before else "lower" if after < before else "equal"
    proposal = model.phrase(direction)
    if proposal not in FORMS[direction]:
        raise ValueError("unsupported comparison")
    return (proposal.replace("<metric>", label).replace("<old>", f"{before:.2f}%")
            .replace("<new>", f"{after:.2f}%") + ".")


def narrate(root):
    torch.manual_seed(114)
    torch.set_num_threads(1)
    model = Narrator().fit()
    output = []
    def add(path, section, baseline, label, key):
        data = json.loads((root / path).read_text())
        def read(route):
            result = data
            for name in route:
                result = result[name]
            return result
        a, b = [read([*section.split("/"), arm, *key.split("/")]) for arm in (baseline, "layered")]
        output.append(dict(source=path, section=section, baseline=baseline, metric=key,
                           old=a, new=b, text=sentence(model, label, a, b)))

    add("results/summary.json", "workstation", "pilot/supervised_mlp", "Studio finding F1", "f1")
    add("results/summary.json", "vigil", "pilot/supervised", "Vigil type macro F1", "type_macro_f1")
    for mode in ("classic", "control", "discovery"):
        add("board/summary.json", f"modes/{mode}", "moe", f"{mode.title()} win rate", "win_rate")
    add("board/summary.json", "discovery_v2", "moe", "Discovery V2 recall", "aggregate/target_recall")
    for task in ("kingdoms", "infil"):
        for panel in ("fresh", "shift"):
            add("labs/summary.json", f"panels/{task}_{panel}", "plain_null_aware",
                f"{task.title()} {panel} F1", "f1")
    return output


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    root = parser.parse_args().root
    (root / "narration.json").write_text(json.dumps(narrate(root), indent=2, allow_nan=False) + "\n")
