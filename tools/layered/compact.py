"""Inference-only NumPy path for the shared layered actor. No critic at runtime."""
import numpy as np


def sigmoid(x):
    return 1 / (1 + np.exp(-np.clip(x, -80., 80.)))


def silu(x):
    return x * sigmoid(x)


def actor(task, parameters):
    p = parameters
    vigil = task == "vigil"
    nodes = 2 if vigil else 5
    ids = np.eye(nodes, dtype=np.float32)
    edges = (1 - ids) / (nodes - 1)

    def linear(x, name):
        return x @ p[name + ".weight"].T + p[name + ".bias"]

    def predict(x, mask, state):
        n = len(x)
        identity = np.broadcast_to(ids, (n, nodes, nodes))
        context = np.broadcast_to(x[:, None, 12:] if vigil else x[:, None, 37:], (n, nodes, 1 if vigil else 3))
        if vigil:
            fields = (x[:, :12].reshape(n, 6, 2).transpose(0, 2, 1), context, identity)
        else:
            detail = x[:, None, 10:12] * x[:, 12:17, None]
            attrs = x[:, 17:37].reshape(n, 4, 5).transpose(0, 2, 1)
            fields = (x[:, :10].reshape(n, 5, 2), detail, attrs, context, identity)
        z = silu(linear(silu(linear(np.concatenate(fields, -1), "encoder.0")), "encoder.2"))
        affinity = sigmoid(z @ z.transpose(0, 2, 1) / z.shape[-1]**.5)
        z += (affinity * edges) @ (z @ p["message.weight"].T)
        if state is None:
            state = np.zeros_like(z)
        a = z @ p["memory.weight_ih_l0"].T + p["memory.bias_ih_l0"]
        b = state @ p["memory.weight_hh_l0"].T + p["memory.bias_hh_l0"]
        width = z.shape[-1]
        gates = sigmoid(a[..., :2*width] + b[..., :2*width])
        candidate = np.tanh(a[..., 2*width:] + gates[..., :width] * b[..., 2*width:])
        state = candidate + gates[..., width:] * (state - candidate)
        local = linear(silu(linear(np.concatenate((z, state), -1), "local.0")), "local.2")
        stop = linear(state.mean(1), "stop")
        logits = ((stop + 4., local.reshape(n, -1)) if vigil else
                  (local.transpose(0, 2, 1).reshape(n, -1), stop))
        return np.where(mask, np.concatenate(logits, 1), -1e9), state

    return predict
