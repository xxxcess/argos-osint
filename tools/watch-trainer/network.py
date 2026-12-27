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
    encoded = np.tanh(affine(x.reshape(-1, features), w["event"]))
    encoded = encoded.reshape(n, times, slots, WIDTH)
    present = np.any(x != 0, axis=-1, keepdims=True)
    counts = present.sum(axis=2, keepdims=True)
    attn_cache = None
    if pooling == "attn_count":
        raw_scores = affine(encoded.reshape(-1, WIDTH), w["attn"]).reshape(n, times, slots, 1)
        masked_scores = np.where(present, raw_scores, -1e9)
        shifted = masked_scores - masked_scores.max(axis=2, keepdims=True)
        exps = np.where(present, np.exp(shifted), 0.0)
        denom = np.maximum(exps.sum(axis=2, keepdims=True), 1e-12)
        scale = exps / denom
        pooled = (encoded * scale).sum(axis=2)
        attn_cache = (scale, present)
    else:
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
    return affine(hidden, w["out"]), (x, encoded, scale, trace, hidden, attn_cache)


def gradients(w, cache, delta):
    x, encoded, scale, trace, hidden, attn_cache = cache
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
    d_pooled = np.stack(frames[::-1], axis=1)[:, :, None, :]
    d_enc_from_pool = d_pooled * scale
    if attn_cache is not None:
        attn_weights, present = attn_cache
        # dL/d(attn_weights) = sum_d d_pooled * encoded
        d_weights = (d_pooled * encoded).sum(axis=-1, keepdims=True)
        # Softmax Jacobian: attn_w * (d_w - sum_s attn_w * d_w)
        weighted_dot = (attn_weights * d_weights).sum(axis=2, keepdims=True)
        d_raw = np.where(present, attn_weights * (d_weights - weighted_dot), 0.0)
        d_enc_from_attn = backward(
            encoded.reshape(-1, WIDTH), d_raw.reshape(-1, 1), w["attn"], grad["attn"]
        ).reshape(encoded.shape)
        d_enc = d_enc_from_pool + d_enc_from_attn
    else:
        d_enc = d_enc_from_pool
    de = d_enc * (1 - encoded**2)
    backward(x.reshape(-1, x.shape[-1]), de.reshape(-1, WIDTH), w["event"], grad["event"])
    return grad


def probabilities(logits, allowed):
    masked = np.where(allowed, logits, -np.inf)
    exps = np.exp(masked - masked.max(axis=1, keepdims=True))
    return exps / exps.sum(axis=1, keepdims=True)


def fit(x, allowed, labels, seed, epochs=20, pooling="sqrt", *, weight_decay=0.0,
        cosine_lr=False, label_smoothing=0.0, max_grad_norm=0.0):
    rng = np.random.default_rng(seed)
    def layer(outputs, inputs):
        return np.column_stack([rng.normal(0, inputs**-0.5, (outputs, inputs)), np.zeros(outputs)])

    inputs = 2 * WIDTH + (pooling != "sqrt")
    w = dict(event=layer(WIDTH, x.shape[-1]), gates=layer(2 * WIDTH, inputs),
             state=layer(WIDTH, inputs), out=layer(allowed.shape[1], WIDTH))
    if pooling == "attn_count":
        w["attn"] = layer(1, WIDTH)
    first = {name: np.zeros_like(v) for name, v in w.items()}
    second = {name: np.zeros_like(v) for name, v in w.items()}
    batches_per_epoch = max(1, len(labels) // 128)
    total_steps = max(1, epochs * batches_per_epoch)
    step = 0
    for _ in range(epochs):
        for batch in np.array_split(rng.permutation(len(labels)), batches_per_epoch):
            step += 1
            batch_allowed = allowed[batch]
            batch_labels = labels[batch]
            logits, cache = forward(x[batch], w, pooling)
            delta = probabilities(logits, batch_allowed)
            if label_smoothing > 0.0:
                eligible_counts = np.maximum(1, batch_allowed.sum(axis=1, keepdims=True))
                target = np.where(batch_allowed, label_smoothing / eligible_counts, 0.0)
                target[np.arange(len(batch)), batch_labels] += 1.0 - label_smoothing
                delta -= target
            else:
                delta[np.arange(len(batch)), batch_labels] -= 1
            lr = 0.01
            if cosine_lr:
                lr = 0.001 + 0.5 * (0.012 - 0.001) * (1 + np.cos(np.pi * step / total_steps))
            grads = gradients(w, cache, delta / len(batch))
            if max_grad_norm > 0.0:
                total_norm = float(np.sqrt(sum(float(np.sum(g * g)) for g in grads.values())))
                if total_norm > max_grad_norm:
                    clip_scale = max_grad_norm / (total_norm + 1e-8)
                    grads = {name: g * clip_scale for name, g in grads.items()}
            for name, g in grads.items():
                first[name] = 0.9 * first[name] + 0.1 * g
                second[name] = 0.999 * second[name] + 0.001 * g**2
                rate = lr * np.sqrt(1 - 0.999**step) / (1 - 0.9**step)
                if weight_decay > 0.0:
                    w[name][:, :-1] *= (1.0 - lr * weight_decay)
                w[name] -= rate * first[name] / (np.sqrt(second[name]) + 1e-8)
    return {name: np.round(v, 7) for name, v in w.items()}
