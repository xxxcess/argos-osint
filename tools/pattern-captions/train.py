"""Offline training for the shared native Patterns caption decoder.

Run python3 -B tools/pattern-captions/train.py to check the packaged weights.
Pass --train to replace them after a successful greedy replay of every lesson.
Reference environment: Linux x86_64, Python 3.12.16, NumPy 2.3.5, seed 173.
Different BLAS implementations can produce different weights. The replay
checks the finite grammar used by the UI, not general language accuracy.
"""

import argparse
import os
from pathlib import Path

os.environ["OPENBLAS_NUM_THREADS"] = "1"
os.environ["OMP_NUM_THREADS"] = "1"

import numpy as np

ROOT = Path(__file__).resolve().parents[2]
CAPTION = ROOT / "crates/fleetworks-ui/src/discovery/caption"
WIDTH, POSITIONS, PASSES = 16, 20, 3
PAD, STOP, SAY = 0, 1, 2


def lessons(path):
    vocab = {"PAD": PAD, "STOP": STOP, "say": SAY}
    examples = []
    seen = set()
    for line in path.read_text(encoding="utf-8").splitlines():
        prompt, answer = (part.split() for part in line.split("|"))
        key = tuple(prompt)
        if len(prompt) != 3 or key in seen or not 1 <= len(answer) <= POSITIONS - 4:
            raise ValueError(f"Invalid lesson: {line}")
        seen.add(key)
        tokens = [vocab.setdefault(word, len(vocab)) for word in prompt + answer]
        if min(tokens) <= SAY:
            raise ValueError(f"Reserved token: {line}")
        examples.append(tokens[:3] + [SAY] + tokens[3:] + [STOP])
    length = max(map(len, examples))
    return len(vocab), np.array([row + [PAD] * (length - len(row)) for row in examples])


def dimensions(size):
    # Order is also the headerless, row-major little-endian float32 file layout.
    d = WIDTH
    shapes = {"tok": (size, d), "pos": (POSITIONS, d)}
    for block in ("front", "mid", "finish"):
        for name in "qkvo":
            shapes[block + name] = (d, d)
        shapes[block + "a"] = (d, 2 * d)
        shapes[block + "b"] = (2 * d, d)
    shapes["out"] = (d, size)
    return shapes


def rms(x):
    scale = (1e-5 + np.mean(x * x, axis=-1, keepdims=True)) ** -0.5
    y = x * scale
    return y, lambda dy: scale * (dy - y * np.mean(y * dy, axis=-1, keepdims=True))


def softmax(x):
    weights = np.exp(x - x.max(axis=-1, keepdims=True))
    return weights / weights.sum(axis=-1, keepdims=True)


def block(x, weights, name):
    """Single causal attention head and residual feed-forward layer."""
    q, k, v, o, a, b = (weights[name + key] for key in "qkvoab")
    norm, back_norm = rms(x)
    query, key, value = norm @ q, norm @ k, norm @ v
    dots = query @ key.swapaxes(1, 2) / (WIDTH**0.5)
    future = np.triu(np.ones(dots.shape[-2:], dtype=bool), k=1)
    attention = softmax(np.where(future, -np.inf, dots))
    context = attention @ value
    residual = x + context @ o
    h, back_h = rms(residual)
    hidden = np.tanh(h @ a)

    def backward(delta, grad):
        def project(suffix, source, dy):
            m = weights[name + suffix]
            grad[name + suffix] += source.reshape(-1, len(m)).T @ dy.reshape(-1, m.shape[1])
            return dy @ m.T

        dh = project("b", hidden, delta) * (1 - hidden**2)
        dy = delta + back_h(project("a", h, dh))
        dc = project("o", context, dy)
        dv = attention.swapaxes(1, 2) @ dc
        ds = dc @ value.swapaxes(1, 2)
        ds = attention * (ds - (ds * attention).sum(axis=-1, keepdims=True)) / (WIDTH**0.5)
        dx = project("q", norm, ds @ key) + project("k", norm, ds.swapaxes(1, 2) @ query)
        return dy + back_norm(dx + project("v", norm, dv))

    return residual + hidden @ b, backward


def forward(weights, ids):
    x = weights["tok"][ids] + weights["pos"][: ids.shape[1]]
    anchor, front = block(x, weights, "front")
    x = anchor
    middle = []
    for step in range(PASSES):
        if step:
            x = (x + anchor) * 0.5
        x, back = block(x, weights, "mid")
        middle.append(back)
    x, finish = block(x, weights, "finish")
    y, back_y = rms(x[:, 3:])

    def backward(delta):
        grad = {key: np.zeros_like(m) for key, m in weights.items()}
        grad["out"] = y.reshape(-1, WIDTH).T @ delta.reshape(-1, delta.shape[-1])
        dx = np.zeros_like(x)
        dx[:, 3:] = back_y(delta @ weights["out"].T)
        dx = finish(dx, grad)
        direct = np.zeros_like(dx)
        for i in reversed(range(PASSES)):
            dx = middle[i](dx, grad)
            if i:
                dx *= 0.5
                direct += dx
        dx = front(dx + direct, grad)
        grad["pos"][: ids.shape[1]] = dx.sum(axis=0)
        np.add.at(grad["tok"], ids, dx)
        return grad

    return y @ weights["out"], backward


def train(shapes, examples):
    rng = np.random.default_rng(173)
    weights = {}
    for key, (rows, cols) in shapes.items():
        scale = {"tok": 1.6, "pos": 0.95}.get(key, {"o": 0.4, "b": 0.3}.get(key[-1], 1.0))
        weights[key] = rng.standard_normal((rows, cols)) * scale / np.sqrt(rows)
    first = {key: np.zeros_like(w) for key, w in weights.items()}
    second = {key: np.zeros_like(w) for key, w in weights.items()}
    # Teacher forcing with masked cross-entropy. Only the answer and STOP earn credit.
    steps = 1600
    for step in range(1, steps + 1):
        batch = examples[rng.integers(len(examples), size=20)]
        logits, backward = forward(weights, batch[:, :-1])
        expected = batch[:, 4:]
        use = expected != PAD
        delta = softmax(logits)
        delta[(*np.nonzero(use), expected[use])] -= 1
        grad = backward(delta * use[:, :, None] / use.sum())
        rate = 0.003 * min(1, step / 50) * (1 - 0.7 * step / steps)
        rate *= np.sqrt(1 - 0.999**step) / (1 - 0.9**step)
        for key, weight in weights.items():
            first[key] = 0.9 * first[key] + 0.1 * grad[key]
            second[key] = 0.999 * second[key] + 0.001 * grad[key] ** 2
            weight -= rate * first[key] / (np.sqrt(second[key]) + 1e-8)
    return b"".join(w.astype("<f4").tobytes() for w in weights.values())


def replay(data, shapes, examples):
    raw = np.frombuffer(data, dtype="<f4")
    weights = {}
    offset = 0
    for name, (rows, cols) in shapes.items():
        end = offset + rows * cols
        weights[name] = raw[offset:end].reshape(rows, cols)
        offset = end
    if len(raw) != offset or not np.isfinite(raw).all():
        raise ValueError("Invalid checkpoint")
    generated = examples[:, :4]
    done = np.zeros(len(examples), dtype=bool)
    for _ in range(examples.shape[1] - 4):
        logits, _ = forward(weights, generated)
        choice = np.argmax(logits[:, -1], axis=-1)
        choice[done] = PAD
        done |= choice == STOP
        generated = np.column_stack((generated, choice))
    if not np.array_equal(generated, examples):
        raise ValueError("Caption replay failed")
    print(f"Replayed {len(examples)} lessons, {len(raw)} parameters, {len(data)} bytes")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--train", action="store_true")
    args = parser.parse_args()
    size, examples = lessons(CAPTION / "lessons.txt")
    shapes = dimensions(size)
    path = CAPTION / "model.bin"
    data = train(shapes, examples) if args.train else path.read_bytes()
    replay(data, shapes, examples)
    if args.train:
        path.write_bytes(data)


if __name__ == "__main__":
    main()
