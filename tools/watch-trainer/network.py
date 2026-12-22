"""CPU-only Deep Sets + GRU with end-to-end backpropagation through time."""

import numpy as np

WIDTH = 12


def affine(x, w):
    return x @ w[:, :-1].T + w[:, -1]


def backward(x, delta, weight, gradient):
    gradient[:, :-1] += delta.T @ x
    gradient[:, -1] += delta.sum(axis=0)
    return delta @ weight[:, :-1]


def forward(x, w, pooling="sqrt"):
    # All-zero vectors are padding. Real rows always include a kind.
    n, times, slots, features = x.shape
    present = np.any(x != 0, axis=-1, keepdims=True)
    rows = x.reshape(-1, features)
    # Avoid running the encoder on padding in sparse batches. Dense or tiny
    # batches use a single matrix multiply without gather/scatter overhead.
    if n >= 32 and np.count_nonzero(present) * 2 < len(rows):
        active = np.flatnonzero(present)
        values = np.tanh(affine(rows[active], w["event"]))
        encoded = np.zeros((len(rows), WIDTH), dtype=values.dtype)
        encoded[active] = values
        del active, values
    else:
        encoded = np.tanh(affine(rows, w["event"]))
    encoded = encoded.reshape(n, times, slots, WIDTH)
    counts = present.sum(axis=2, keepdims=True)
    denominator = np.maximum(1, counts)
    if pooling != "mean_count":
        denominator = np.sqrt(denominator)
    scale = present / denominator
    pooled = (encoded * scale).sum(axis=2)
    if pooling != "sqrt":
        pooled = np.concatenate((pooled, np.log2(1 + counts[:, :, 0, :]) / np.log2(9)), axis=2)
    hidden = np.zeros((n, WIDTH))
    trace = []
    for frame in pooled.transpose(1, 0, 2):
        inputs = np.hstack([frame, hidden])
        gates = 1 / (1 + np.exp(-affine(inputs, w["gates"])))
        z, r = np.split(gates, 2, axis=1)
        mix = np.hstack([frame, r * hidden])
        candidate = np.tanh(affine(mix, w["state"]))
        trace.append((inputs, mix, z, r, candidate))
        hidden = (1 - z) * hidden + z * candidate
    return affine(hidden, w["out"]), (x, encoded, scale, trace, hidden)


def gradients(w, cache, delta):
    x, encoded, scale, trace, hidden = cache
    grad = {name: np.zeros_like(v) for name, v in w.items()}
    dh = backward(hidden, delta, w["out"], grad["out"])
    frames = []
    for inputs, mix, z, r, candidate in reversed(trace):
        frame_width = inputs.shape[1] - WIDTH
        prev = inputs[:, frame_width:]
        dm = backward(mix, dh * z * (1 - candidate**2), w["state"], grad["state"])
        dz = dh * (candidate - prev) * z * (1 - z)
        dr = dm[:, frame_width:] * prev * r * (1 - r)
        di = backward(inputs, np.hstack([dz, dr]), w["gates"], grad["gates"])
        dh = dh * (1 - z) + dm[:, frame_width:] * r + di[:, frame_width:]
        # The count channel is factual, so only learned event channels
        # backpropagate through the shared encoder.
        frames.append(di[:, :WIDTH] + dm[:, :WIDTH])
    de = np.stack(frames[::-1], axis=1)[:, :, None, :] * scale * (1 - encoded**2)
    backward(x.reshape(-1, x.shape[-1]), de.reshape(-1, WIDTH), w["event"], grad["event"])
    return grad


def probabilities(logits, allowed):
    masked = np.where(allowed, logits, -np.inf)
    exps = np.exp(masked - masked.max(axis=1, keepdims=True))
    return exps / exps.sum(axis=1, keepdims=True)


def fit(x, allowed, labels, seed, epochs=20, pooling="sqrt"):
    rng = np.random.default_rng(seed)
    def layer(outputs, inputs):
        return np.column_stack([rng.normal(0, inputs**-0.5, (outputs, inputs)), np.zeros(outputs)])

    inputs = 2 * WIDTH + (pooling != "sqrt")
    w = dict(event=layer(WIDTH, x.shape[-1]), gates=layer(2 * WIDTH, inputs),
             state=layer(WIDTH, inputs), out=layer(allowed.shape[1], WIDTH))
    first = {name: np.zeros_like(v) for name, v in w.items()}
    second = {name: np.zeros_like(v) for name, v in w.items()}
    step = 0
    for _ in range(epochs):
        for batch in np.array_split(rng.permutation(len(labels)), max(1, len(labels) // 128)):
            step += 1
            logits, cache = forward(x[batch], w, pooling)
            delta = probabilities(logits, allowed[batch])
            delta[np.arange(len(batch)), labels[batch]] -= 1
            for name, g in gradients(w, cache, delta / len(batch)).items():
                first[name] = 0.9 * first[name] + 0.1 * g
                second[name] = 0.999 * second[name] + 0.001 * g**2
                rate = 0.01 * np.sqrt(1 - 0.999**step) / (1 - 0.9**step)
                w[name] -= rate * first[name] / (np.sqrt(second[name]) + 1e-8)
    return {name: np.round(v, 7) for name, v in w.items()}
