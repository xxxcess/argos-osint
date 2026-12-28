"""Headless, synthetic Vigil alert curriculum. No device access or active response.

An episode has a private device baseline, observed file/network count windows,
and hidden ground truth. Policy state contains only time, baseline estimates,
current observations, scoped coverage and an unreliable maintenance signal.
Actions are defer or raise a single informational alert with a descriptive type.
An alert ends the episode; it never causes a system action.

Ground-truth categories: 0 routine, 1 file volume, 2 file novelty,
3 network volume, 4 network novelty. Benign sessions may have changes that
look similar. Training uses varied Kingdoms-like profiles, and abrupt/gradual
Infiltration-like events. Test shifts profile ranges, signal strength, duration,
missingness and benign lookalike prevalence. This is synthetic qualification.
"""
import numpy as np


class Vigil:
    horizon = 20
    n_actions = 5
    obs_dim = 13
    action_names = (
        "defer", "file_volume", "file_novelty", "network_volume", "network_novelty"
    )

    def __init__(self, seed, n, test=False):
        self.rng = np.random.default_rng(seed)
        self.n = int(n)
        self.test = bool(test)
        self.index = np.arange(self.n)

    def reset(self):
        n, T, rng = self.n, self.horizon, self.rng
        # A device has baseline volumes and resource novelty fractions; device
        # workloads are heterogeneous, and pre-event observations estimate
        # the local baseline with realistic finite-sample noise.
        rate = rng.lognormal(1.3 if self.test else 1.0, 0.68 if self.test else 0.55, (n, 2))
        rate = np.clip(rate, 0.7, 18)
        novelty = rng.uniform(0.025, 0.22 if self.test else 0.17, (n, 2))
        calibration = rng.poisson(rate[:, None, :], size=(n, 16, 2))
        new_calibration = rng.binomial(calibration, novelty[:, None, :])
        base = (calibration.sum(1) + 1) / 16
        base_novel = (new_calibration.sum(1) + .5) / (calibration.sum(1) + 2)

        # Anomalous sessions are oversampled to provide training signal.
        # These labels are withheld from agent observations.
        p = (.55, .1125, .1125, .1125, .1125) if self.test else (.55, .1125, .1125, .1125, .1125)
        self.kind = rng.choice(5, size=n, p=p).astype(np.int64)
        self.onset = rng.integers(5, 13 if self.test else 11, n)
        self.onset[self.kind == 0] = T
        self.channel = np.clip((self.kind - 1) // 2, 0, 1)
        t = np.arange(T)[None, :]
        after = np.maximum(0, t - self.onset[:, None] + 1)
        gradual = rng.random(n) < (.68 if self.test else .5)
        duration = rng.integers(3, 8 if self.test else 6, n)
        ramp = np.where(gradual[:, None],
                        np.minimum(after / duration[:, None], 1),
                        (after > 0).astype(float))

        # Normal recurring activity and unrelated workload changes.
        phase = rng.uniform(0, 2 * np.pi, (n, 2))
        cadence = rng.uniform(.30, .75, (n, 2))
        waves = 1 + (0.18 if self.test else 0.13) * np.sin(
            t[..., None] * cadence[:, None, :] + phase[:, None, :])
        volume = np.broadcast_to(rate[:, None, :], (n, T, 2)).copy() * waves
        novel_prob = np.broadcast_to(novelty[:, None, :], (n, T, 2)).copy()
        # Benign high-volume or high-novelty periods. Maintenance context is
        # informative but incomplete and can also accompany anomalies.
        benign = rng.random(n) < (.56 if self.test else .40)
        change_type = rng.integers(0, 2, n)
        ch = rng.integers(0, 2, n)
        start = rng.integers(2, 14, n)
        length = rng.integers(2, 8 if self.test else 6, n)
        burst = benign[:, None] & (t >= start[:, None]) & (t < (start + length)[:, None])
        magnitude = rng.uniform(.65, 2.2 if self.test else 1.8, n)
        context = np.zeros((n, T, 2), dtype=float)
        for c in range(2):
            active = burst * (ch == c)[:, None]
            volume[:, :, c] *= 1 + active * (change_type == 0)[:, None] * magnitude[:, None]
            novel_prob[:, :, c] += active * (change_type == 1)[:, None] * (.18 + .12 * magnitude[:, None])
            context[:, :, c] = active * (rng.random((n, T)) < .64)
        context = np.maximum(context, (rng.random((n, T, 2)) < .06).astype(float))

        # Volume anomalies change observed counts. Novelty anomalies change
        # the fraction of previously unseen file digests / destinations.
        # No packet content or filesystem read is simulated.
        magnitude = rng.uniform(.62 if self.test else .9, 1.9 if self.test else 2.45, n)
        nov_magnitude = rng.uniform(.22 if self.test else .28, .50 if self.test else .60, n)
        for c in range(2):
            volume[:, :, c] *= 1 + ramp * (self.kind == 1 + 2*c)[:, None] * magnitude[:, None]
            novel_prob[:, :, c] += ramp * (self.kind == 2 + 2*c)[:, None] * nov_magnitude[:, None]
        counts = rng.poisson(np.maximum(volume, .1))
        new = rng.binomial(counts, np.clip(novel_prob, 0, .95))
        # Drop observed windows independently by channel. Proportions from
        # low counts are noisy; count information stays visible to the model.
        self.coverage = rng.random((n, T, 2)) >= (.18 if self.test else .09)
        dropout_start = rng.integers(1, T-3, n)
        dropout_ch = rng.integers(0, 2, n)
        dropout = rng.random(n) < (.30 if self.test else .18)
        gap = dropout[:, None] & (t >= dropout_start[:, None]) & (t < dropout_start[:, None] + 3)
        for c in range(2):
            self.coverage[:, :, c] &= ~(gap & (dropout_ch == c)[:, None])
        observed_count = np.log((counts + 1) / (base[:, None, :] + 1))
        observed_new = (new + 2 * base_novel[:, None, :]) / (counts + 2) - base_novel[:, None, :]
        # Use channel-local bounded evidence; no true onset/type enters x.
        # Static baseline values help discriminate low-count noisy windows.
        features = [
            np.clip(observed_count, -2.5, 2.5) * self.coverage,
            np.clip(observed_new * 3, -1.5, 2.5) * self.coverage,
            np.broadcast_to(np.log1p(base[:, None, :]) / 3, (n, T, 2)),
            np.broadcast_to(base_novel[:, None, :] * 3, (n, T, 2)),
            self.coverage.astype(float),
            context * self.coverage,
            np.broadcast_to((t[..., None] / (T-1)), (n, T, 1)),
        ]
        self.frames = np.concatenate(features, axis=2).astype(np.float32)
        self.done = np.zeros(n, dtype=bool)
        self.alert_step = np.full(n, -1, dtype=np.int64)
        self.alert_kind = np.zeros(n, dtype=np.int64)
        self.total_reward = np.zeros(n, dtype=np.float32)
        self.t = 0
        return self._observation()

    def _observation(self):
        x = self.frames[:, min(self.t, self.horizon-1)].copy()
        x[self.done] = 0
        mask = np.ones((self.n, self.n_actions), dtype=bool)
        mask[self.done, 1:] = False
        return x, mask

    def oracle_action(self):
        """Training teacher uses private type/onset and causal coverage.
        It waits until two windows of the affected channel have been observed
        (and at least one time step passed after onset), then emits true type.
        It always defers for routine sessions. Private teacher knowledge is
        never used as a policy input and does not reflect a deployable detector.
        """
        if self.test:
            raise RuntimeError("oracle_action is training-only")
        observed_since = ((np.arange(self.horizon)[None, :] >= self.onset[:, None])
                          & (np.arange(self.horizon)[None, :] <= self.t)
                          & self.coverage[self.index, :, self.channel])
        ready = ((self.kind != 0) & (self.t > self.onset)
                 & (observed_since.sum(1) >= 2) & ~self.done)
        return np.where(ready, self.kind, 0).astype(np.int64)

    def step(self, action):
        action = np.asarray(action, dtype=np.int64)
        if action.shape != (self.n,) or np.any(action < 0) or np.any(action >= self.n_actions):
            raise ValueError("invalid action")
        if np.any(self.done & (action != 0)):
            raise ValueError("absorbing sessions permit only defer")
        active = ~self.done
        reward = np.zeros(self.n, dtype=np.float32)
        alert = active & (action != 0)
        waiting = active & ~alert
        anomaly = self.kind != 0
        detected = alert & anomaly & (self.t >= self.onset)
        correct = detected & (action == self.kind)
        wrong_type = detected & ~correct
        early = alert & anomaly & (self.t < self.onset)
        false = alert & ~anomaly
        delay = np.maximum(0, self.t - self.onset)
        reward[correct] = 9 - .45 * delay[correct]
        reward[wrong_type] = 2.5 - .18 * delay[wrong_type]
        reward[early] = -8
        reward[false] = -7
        reward[waiting] = -.02
        self.alert_step[alert] = self.t
        self.alert_kind[alert] = action[alert]
        self.done |= alert
        if self.t == self.horizon - 1:
            reward[waiting & anomaly] -= 6
            reward[waiting & ~anomaly] += 2
            self.done[:] = True
        self.total_reward += reward
        self.t = min(self.t+1, self.horizon-1)
        obs, mask = self._observation()
        return obs, mask, reward, self.done.copy(), {}

    def metrics(self):
        """Scalar metrics, evaluated at end of the full horizon."""
        anomaly = self.kind != 0
        alert = self.alert_step >= 0
        detection = alert & anomaly & (self.alert_step >= self.onset)
        correct = detection & (self.alert_kind == self.kind)
        false = alert & ~anomaly
        early = alert & anomaly & (self.alert_step < self.onset)
        file_event = np.isin(self.kind, [1, 2])
        net_event = np.isin(self.kind, [3, 4])
        def ratio(a, b):
            return float(a / max(1, b))
        type_f1 = []
        for k in range(1, 5):
            true = self.kind == k
            tp = np.sum(correct & true)
            fp = np.sum((self.alert_kind == k) & ~correct)
            fn = np.sum(true & ~correct)
            type_f1.append(ratio(2*tp, 2*tp+fp+fn))
        return {
            "episodes": int(self.n),
            "anomalous_episodes": int(anomaly.sum()),
            "benign_episodes": int((~anomaly).sum()),
            "detected_episodes": int(detection.sum()),
            "false_alerts": int(false.sum()),
            "premature_alerts": int(early.sum()),
            "missed_episodes": int((anomaly & ~detection).sum()),
            "reward": float(self.total_reward.mean()),
            "alert_recall": ratio(detection.sum(), anomaly.sum()),
            "false_alert_rate": ratio(false.sum(), (~anomaly).sum()),
            "premature_alert_rate": ratio(early.sum(), anomaly.sum()),
            "type_accuracy": ratio(correct.sum(), detection.sum()),
            "type_macro_f1": float(np.mean(type_f1)),
            "file_recall": ratio(np.sum(detection & file_event), file_event.sum()),
            "network_recall": ratio(np.sum(detection & net_event), net_event.sum()),
            "delay_windows": float((self.alert_step[detection] - self.onset[detection]).mean()) if detection.any() else float(self.horizon),
            "miss_rate": ratio(np.sum(anomaly & ~detection), anomaly.sum()),
            "alert_rate": float(alert.mean()),
        }


if __name__ == "__main__":
    # Deterministic smoke tests of teacher, absorbing transitions, and metrics.
    for test in [False, True]:
        e = Vigil(123, 256, test)
        x, m = e.reset()
        assert x.shape == (256, e.obs_dim) and x.dtype == np.float32
        for _ in range(e.horizon):
            action = np.zeros(e.n, dtype=np.int64) if test else e.oracle_action()
            x, m, r, d, _ = e.step(action)
            assert np.isfinite(x).all() and np.isfinite(r).all()
            assert m[:, 0].all()
            assert not m[d, 1:].any()
        assert d.all()
        print(test, e.metrics())
