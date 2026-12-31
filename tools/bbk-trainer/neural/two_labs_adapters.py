"""Cross-role Set-Attention + Residual Temporal Adapter for Two-Labs (Kingdoms & Infil).

Research-only adapter wrapping the frozen packaged BBK hybrid MoE backbone (and
a standalone Set-Attention control without the backbone) using only public
candidate cues and causal verified receipt history. Never modifies frozen BBK
weights or production checkpoints.
"""

import random
import time

import torch
from torch import nn
from torch.nn import functional as F

from features import MAX_ACTIONS, Frame
from labs_scenarios import FEATURE_DIM, STOP, WAIT
from controlled_rank_protocol import utility as _episode_utility, UTILITY_WEIGHTS

CUE_AXES = 8
INTERACTION_DIM = 6  # 4 bilinear confounder-separation cues + min_core_cue + shortlist rank
ADAPTER_DIM = 32
TEMPORAL_DIM = 16
HEAD_COUNT = 2
BACKBONE_DIM = 2
RAW_DIM = FEATURE_DIM + 2 * CUE_AXES + INTERACTION_DIM + BACKBONE_DIM  # 40 public features
PUBLIC_RAW_DIM = RAW_DIM - BACKBONE_DIM
STEP_FEEDBACK_DIM = 4


def pairwise_rank_loss(scores, legal, targets):
    """RankNet pairwise logistic loss over all (positive, negative) legal candidate pairs."""
    pos = legal & (targets > 0.5)
    neg = legal & (targets <= 0.5)
    pair_mask = pos.unsqueeze(2) & neg.unsqueeze(1)
    if not pair_mask.any():
        return scores.sum() * 0.0
    diff = scores.unsqueeze(2) - scores.unsqueeze(1)
    return F.softplus(-diff)[pair_mask].mean()


def _group_and_shortlist_features(candidates, moe_logits=None):
    """Build shortlist-relative, group-relative & bilinear public features (no truth/labels)."""
    n = len(candidates)
    feats = torch.zeros(MAX_ACTIONS, RAW_DIM, dtype=torch.float32)
    legal = torch.zeros(MAX_ACTIONS, dtype=torch.bool)
    if n == 0:
        return feats, legal

    raw = torch.tensor([c.features for c in candidates], dtype=torch.float32)
    probe_indices = [i for i, c in enumerate(candidates) if c.action_id not in (STOP, WAIT)]
    if probe_indices:
        probe_cues = raw[probe_indices, :CUE_AXES]
        shortlist_mean = probe_cues.mean(dim=0)
        shortlist_std = probe_cues.std(dim=0, unbiased=False).clamp_min(0.05)
        # Rank-order percentile of mean public cue within active probe shortlist.
        probe_means = probe_cues.mean(dim=1)
        order = torch.argsort(probe_means)
        rank_pct = {}
        denom = max(1, len(probe_indices) - 1)
        for rank_pos, idx_pos in enumerate(order.tolist()):
            rank_pct[probe_indices[idx_pos]] = rank_pos / denom
    else:
        shortlist_mean = torch.zeros(CUE_AXES)
        shortlist_std = torch.ones(CUE_AXES)
        rank_pct = {}

    group_buckets = {}
    for i in probe_indices:
        group_buckets.setdefault(candidates[i].group, []).append(i)
    group_means = {
        g: raw[idxs, :CUE_AXES].mean(dim=0) for g, idxs in group_buckets.items()
    }

    if moe_logits is not None:
        valid = moe_logits[:n].detach().float()
        centered = valid - valid.mean()
        moe_signal = torch.tanh(centered / 3.0)
        moe_present = torch.ones(n, dtype=torch.float32)
    else:
        moe_signal = torch.zeros(n, dtype=torch.float32)
        moe_present = torch.zeros(n, dtype=torch.float32)

    for i, c in enumerate(candidates):
        legal[i] = True
        cues = raw[i, :CUE_AXES]
        shortlist_rel = (cues - shortlist_mean) / shortlist_std
        group_rel = torch.zeros(CUE_AXES) if c.action_id in (STOP, WAIT) else (cues - group_means[c.group])

        # Public cross-axis corroboration features: distinguish joint evidence from
        # single-axis confounders (e.g. high isolated amplitude with weak persistence/links).
        sig, dev, rel, _br, _nov, pers, qual, attr = cues.unbind()
        interactions = torch.stack((
            sig * pers,
            dev * rel,
            rel * attr,
            dev * qual,
            torch.minimum(torch.minimum(dev, rel), pers),
            torch.tensor(rank_pct.get(i, 0.0), dtype=torch.float32),
        ))

        offset = 0
        feats[i, offset:offset + FEATURE_DIM] = raw[i]
        offset += FEATURE_DIM
        feats[i, offset:offset + CUE_AXES] = shortlist_rel.clamp(-3.0, 3.0) / 3.0
        offset += CUE_AXES
        feats[i, offset:offset + CUE_AXES] = group_rel.clamp(-1.0, 1.0)
        offset += CUE_AXES
        feats[i, offset:offset + INTERACTION_DIM] = interactions
        feats[i, -2] = moe_signal[i]
        feats[i, -1] = moe_present[i]
    return feats, legal


def step_feedback(history):
    """Causal summary of prior verified receipts only."""
    if not history:
        return torch.zeros(STEP_FEEDBACK_DIM, dtype=torch.float32)
    last_action, last_hit = history[-1]
    probes = [(a, h) for a, h in history if a not in (STOP, WAIT)]
    hits = sum(1 for _, h in probes if h)
    misses = len(probes) - hits
    return torch.tensor(
        [
            1.0 if last_hit else 0.0,
            1.0 if last_action == WAIT else 0.0,
            min(1.0, hits / 6.0),
            min(1.0, misses / 6.0),
        ],
        dtype=torch.float32,
    )


class SetAttentionBlock(nn.Module):
    """Pre-norm multi-head self-attention + FFN over the legal candidate set."""

    def __init__(self, dim=ADAPTER_DIM, heads=HEAD_COUNT):
        super().__init__()
        self.norm1 = nn.LayerNorm(dim)
        self.attn = nn.MultiheadAttention(dim, heads, batch_first=True)
        self.norm2 = nn.LayerNorm(dim)
        self.ffn = nn.Sequential(
            nn.Linear(dim, dim * 2),
            nn.SiLU(),
            nn.Linear(dim * 2, dim),
        )

    def forward(self, x, legal):
        has_any = legal.any(dim=-1, keepdim=True)
        safe_legal = legal | (~has_any & (torch.arange(legal.size(-1), device=legal.device) == 0))
        normed = self.norm1(x)
        attended, _ = self.attn(
            normed, normed, normed, key_padding_mask=~safe_legal, need_weights=False
        )
        x = x + attended * legal.unsqueeze(-1).float()
        x = x + self.ffn(self.norm2(x)) * legal.unsqueeze(-1).float()
        return x


class CalibratedSetAdapter(nn.Module):
    """Cross-candidate Set-Attention + Residual Temporal Adapter + Hit-Value Fusion."""

    def __init__(self, *, use_backbone=True):
        super().__init__()
        self.use_backbone = use_backbone
        self.public_proj = nn.Linear(PUBLIC_RAW_DIM, ADAPTER_DIM)
        # Zero-initialized, bias-free channel gate inside input LayerNorm prevents
        # noisy frozen backbone logits from corrupting public-cue representations
        # or drifting STOP/WAIT activation scales while keeping parameter counts
        # identical across standalone and MoE arms.
        self.backbone_proj = nn.Linear(BACKBONE_DIM, ADAPTER_DIM, bias=False)
        self.backbone_gate = nn.Parameter(torch.zeros(ADAPTER_DIM))
        self.input_norm = nn.LayerNorm(ADAPTER_DIM)
        self.set_block = SetAttentionBlock(ADAPTER_DIM, HEAD_COUNT)
        self.step_proj = nn.Linear(ADAPTER_DIM * 2 + STEP_FEEDBACK_DIM, TEMPORAL_DIM)
        self.temporal_gru = nn.GRU(TEMPORAL_DIM, TEMPORAL_DIM, batch_first=True)
        self.temporal_gate = nn.Linear(TEMPORAL_DIM, ADAPTER_DIM)
        self.temporal_shift = nn.Linear(TEMPORAL_DIM, ADAPTER_DIM)
        self.action_head = nn.Sequential(
            nn.LayerNorm(ADAPTER_DIM),
            nn.Linear(ADAPTER_DIM, ADAPTER_DIM),
            nn.SiLU(),
            nn.Linear(ADAPTER_DIM, 1),
        )
        self.hit_head = nn.Sequential(
            nn.LayerNorm(ADAPTER_DIM),
            nn.Linear(ADAPTER_DIM, 16),
            nn.SiLU(),
            nn.Linear(16, 1),
        )
        self.register_buffer("stop_bias_static", torch.tensor(0.0))
        self.register_buffer("stop_bias_stream", torch.tensor(0.0))
        self.register_buffer("wait_bias", torch.tensor(0.0))
        self.register_buffer("hit_fusion_weight", torch.tensor(0.5))

    def raw_scores(self, feats, legal, feedback, steps, state=None, *, reset_memory=False):
        """Return uncalibrated (action_logits, hit_logits, next_state)."""
        bt = feats.size(0)
        batch_size = bt // steps
        mask_f = legal.unsqueeze(-1).float()
        public_feats = feats[..., :-BACKBONE_DIM]
        backbone_feats = feats[..., -BACKBONE_DIM:]
        pre_norm = self.public_proj(public_feats) + torch.tanh(self.backbone_gate) * self.backbone_proj(backbone_feats)
        h = F.silu(self.input_norm(pre_norm)) * mask_f
        h = self.set_block(h, legal)

        mean_pool = (h * mask_f).sum(dim=1) / mask_f.sum(dim=1).clamp_min(1.0)
        max_pool = h.masked_fill(~legal.unsqueeze(-1), -1e4).max(dim=1).values
        max_pool = torch.where(legal.any(dim=1, keepdim=True), max_pool, torch.zeros_like(max_pool))

        step_in = F.silu(self.step_proj(torch.cat((mean_pool, max_pool, feedback), dim=-1)))
        seq = step_in.reshape(batch_size, steps, TEMPORAL_DIM)
        if reset_memory:
            out, _ = self.temporal_gru(seq.reshape(-1, 1, TEMPORAL_DIM))
            temporal = out.reshape(batch_size, steps, TEMPORAL_DIM)
            next_state = temporal[:, -1].unsqueeze(0)
        else:
            temporal, next_state = self.temporal_gru(seq, state)
        t_flat = temporal.reshape(bt, TEMPORAL_DIM)

        gate = torch.sigmoid(self.temporal_gate(t_flat)).unsqueeze(1)
        shift = self.temporal_shift(t_flat).unsqueeze(1)
        fused = (h + gate * shift) * mask_f

        action_logits = self.action_head(fused).squeeze(-1)
        hit_logits = self.hit_head(fused).squeeze(-1)
        return action_logits, hit_logits, next_state

    def combine_logits(self, action_logits, hit_logits, feats, legal):
        is_wait = feats[:, :, 14] > 0.5
        is_stop = feats[:, :, 15] > 0.5
        is_probe = legal & (~is_wait) & (~is_stop)
        has_pending = (feats[:, :, 13] > 1e-6).any(dim=1, keepdim=True)
        combined = action_logits + is_probe.float() * self.hit_fusion_weight * hit_logits
        stop_bias = torch.where(has_pending, self.stop_bias_stream, self.stop_bias_static)
        combined = combined + is_wait.float() * self.wait_bias + is_stop.float() * stop_bias
        return combined.masked_fill(~legal, -1e9)

    def forward_sequence(self, feats, legal, feedback, steps, state=None, *, reset_memory=False):
        action_logits, hit_logits, next_state = self.raw_scores(
            feats, legal, feedback, steps, state, reset_memory=reset_memory
        )
        combined = self.combine_logits(action_logits, hit_logits, feats, legal)
        return combined, hit_logits, next_state


class CalibratedSetEnsemble(nn.Module):
    """Ensemble of members sharing gates tuned on a common disjoint calibration set."""

    def __init__(self, members):
        super().__init__()
        self.members = nn.ModuleList(members)
        self.use_backbone = members[0].use_backbone
        self.register_buffer("stop_bias_static", torch.tensor(0.0))
        self.register_buffer("stop_bias_stream", torch.tensor(0.0))
        self.register_buffer("wait_bias", torch.tensor(0.0))
        self.register_buffer("hit_fusion_weight", torch.tensor(0.5))

    def set_calibration(self, *, hit_fusion_weight, stop_bias_static, stop_bias_stream, wait_bias):
        self.hit_fusion_weight.fill_(hit_fusion_weight)
        self.stop_bias_static.fill_(stop_bias_static)
        self.stop_bias_stream.fill_(stop_bias_stream)
        self.wait_bias.fill_(wait_bias)
        for m in self.members:
            m.hit_fusion_weight.fill_(hit_fusion_weight)
            m.stop_bias_static.fill_(stop_bias_static)
            m.stop_bias_stream.fill_(stop_bias_stream)
            m.wait_bias.fill_(wait_bias)

    def raw_scores(self, feats, legal, feedback, steps, state=None, *, reset_memory=False):
        states = state if state is not None else [None] * len(self.members)
        act_sum = None
        hit_sum = None
        next_states = []
        for member, m_state in zip(self.members, states, strict=True):
            act, hit, n_state = member.raw_scores(
                feats, legal, feedback, steps, m_state, reset_memory=reset_memory
            )
            act_sum = act if act_sum is None else act_sum + act
            hit_sum = hit if hit_sum is None else hit_sum + hit
            next_states.append(n_state)
        n = float(len(self.members))
        mean_act = act_sum / n
        mean_hit = hit_sum / n
        return mean_act, mean_hit, tuple(next_states)

    def forward_sequence(self, feats, legal, feedback, steps, state=None, *, reset_memory=False):
        mean_act, mean_hit, next_states = self.raw_scores(
            feats, legal, feedback, steps, state, reset_memory=reset_memory
        )
        combined = self.members[0].combine_logits(mean_act, mean_hit, feats, legal)
        return combined, mean_hit, next_states


def extract_backbone_logits(backbone, frame):
    """Run frozen BBK MoE backbone with reset_gru=True to extract spatial/GNN/TCN/MoE priors."""
    with torch.inference_mode():
        batched = Frame(*(x.unsqueeze(0) for x in frame))
        logits, _ = backbone(batched, 1, None, reset_gru=True)
        return logits[0]


def prepare_step(candidates, history, frame_fn, backbone=None, *, cache=None, cache_key=None):
    """Create (feats, legal, feedback) tensors for one public observation step."""
    if cache is not None and cache_key is not None and cache_key in cache:
        return cache[cache_key]
    moe_logits = None
    if backbone is not None:
        frame = frame_fn(candidates, history, True)
        moe_logits = extract_backbone_logits(backbone, frame)
    feats, legal = _group_and_shortlist_features(candidates, moe_logits)
    result = (feats, legal, step_feedback(history))
    if cache is not None and cache_key is not None:
        cache[cache_key] = result
    return result


def collect_trajectories(scenarios, frame_fn, backbone, *, seed, policy=None, explore_prob=0.35,
                         reset_memory=False, step_cache=None):
    """Collect train-split trajectories using only oracle_action() and public step() receipts."""
    rng = random.Random(seed)
    trajectories = []
    for scenario in scenarios:
        episode = scenario.new_episode()
        history = []
        state = None
        seq = []
        while not episode.done:
            candidates = episode.observe()
            legal_ids = [c.action_id for c in candidates]
            teacher = episode.oracle_action()
            if teacher not in legal_ids:
                raise ValueError("teacher outside public action shortlist")
            teacher_idx = legal_ids.index(teacher)
            cache_key = (scenario.scenario_id, tuple(history))
            feats, legal, fb = prepare_step(
                candidates, history, frame_fn, backbone, cache=step_cache, cache_key=cache_key
            )

            if policy is not None:
                with torch.inference_mode():
                    logits, _, state = policy.forward_sequence(
                        feats.unsqueeze(0), legal.unsqueeze(0), fb.unsqueeze(0),
                        1, None if reset_memory else state, reset_memory=reset_memory,
                    )
                chosen_idx = int(logits[0, :len(candidates)].argmax())
                chosen = legal_ids[chosen_idx]
            else:
                choices = [a for a in legal_ids if a != STOP]
                chosen = rng.choice(choices) if choices and rng.random() < explore_prob else teacher
                chosen_idx = legal_ids.index(chosen)

            result = episode.step(chosen)
            hit_mask = torch.zeros(MAX_ACTIONS, dtype=torch.bool)
            hit_target = torch.zeros(MAX_ACTIONS, dtype=torch.float32)
            if teacher in (STOP, WAIT):
                for idx, c in enumerate(candidates):
                    if c.action_id not in (STOP, WAIT):
                        hit_mask[idx] = True
                        hit_target[idx] = 0.0
            else:
                hit_mask[teacher_idx] = True
                hit_target[teacher_idx] = 1.0
            if chosen not in (STOP, WAIT):
                hit_mask[chosen_idx] = True
                hit_target[chosen_idx] = 1.0 if result.hit else 0.0

            seq.append((feats, legal, fb, teacher_idx, hit_mask, hit_target))
            history.append((chosen, result.hit))
        if seq:
            trajectories.append(seq)
    return trajectories


def _pack_batch(group):
    steps = max(len(seq) for seq in group)
    pad_feats = torch.zeros(MAX_ACTIONS, RAW_DIM)
    pad_legal = torch.zeros(MAX_ACTIONS, dtype=torch.bool)
    pad_fb = torch.zeros(STEP_FEEDBACK_DIM)
    pad_hm = torch.zeros(MAX_ACTIONS, dtype=torch.bool)
    pad_ht = torch.zeros(MAX_ACTIONS)

    feats, legals, fbs, labels, hmasks, htargets = [], [], [], [], [], []
    for seq in group:
        for i in range(steps):
            if i < len(seq):
                f, l, fb, y, hm, ht = seq[i]
                feats.append(f)
                legals.append(l)
                fbs.append(fb)
                labels.append(y)
                hmasks.append(hm)
                htargets.append(ht)
            else:
                feats.append(pad_feats)
                legals.append(pad_legal)
                fbs.append(pad_fb)
                labels.append(-1)
                hmasks.append(pad_hm)
                htargets.append(pad_ht)
    return (
        torch.stack(feats),
        torch.stack(legals),
        torch.stack(fbs),
        steps,
        torch.tensor(labels, dtype=torch.long),
        torch.stack(hmasks),
        torch.stack(htargets),
    )


def _train_epoch(model, trajectories, optimizer, *, seed, batch_size=16, stop_weight=0.65):
    order = list(range(len(trajectories)))
    random.Random(seed).shuffle(order)
    correct = count = updates = 0
    loss_total = 0.0
    for start in range(0, len(order), batch_size):
        group = [trajectories[i] for i in order[start:start + batch_size]]
        feats, legal, fb, steps, labels, hmask, htarget = _pack_batch(group)
        with torch.set_grad_enabled(optimizer is not None):
            action_logits, hit_logits, _ = model.forward_sequence(feats, legal, fb, steps)
            keep = labels >= 0
            expected = labels[keep]
            scored = action_logits[keep]
            per_step_ce = F.cross_entropy(scored, expected, reduction="none")
            target_is_stop = feats[keep][torch.arange(expected.numel()), expected, 15] > 0.5
            weights = torch.where(target_is_stop, torch.full_like(per_step_ce, stop_weight),
                                  torch.ones_like(per_step_ce))
            ce_loss = (per_step_ce * weights).sum() / weights.sum().clamp_min(1.0)

            hm_keep = hmask[keep]
            if hm_keep.any():
                y_hit = htarget[keep][hm_keep]
                n_pos = y_hit.sum().clamp_min(1.0)
                n_neg = (y_hit.numel() - n_pos).clamp_min(1.0)
                pos_w = (n_neg / n_pos).clamp(0.5, 4.0)
                aux_loss = F.binary_cross_entropy_with_logits(
                    hit_logits[keep][hm_keep], y_hit, pos_weight=pos_w
                )
            else:
                aux_loss = ce_loss.new_tensor(0.0)
            loss = ce_loss + 0.75 * aux_loss
            if optimizer is not None:
                optimizer.zero_grad(set_to_none=True)
                loss.backward()
                nn.utils.clip_grad_norm_(model.parameters(), 1.0)
                optimizer.step()
                updates += 1
        count += expected.numel()
        correct += (scored.argmax(dim=1) == expected).sum().item()
        loss_total += loss.item() * expected.numel()
    return {
        "decisions": count,
        "agreement": correct / count if count else 0.0,
        "loss": loss_total / count if count else 0.0,
        "optimizer_steps": updates,
    }


def pick_adapter_action(model, candidates, history, state, frame_fn, backbone, *,
                        reset_memory=False, step_cache=None, cache_key=None, scores_out=None):
    feats, legal, fb = prepare_step(
        candidates, history, frame_fn, backbone, cache=step_cache, cache_key=cache_key
    )
    with torch.inference_mode():
        logits, _, next_state = model.forward_sequence(
            feats.unsqueeze(0), legal.unsqueeze(0), fb.unsqueeze(0),
            1, None if reset_memory else state, reset_memory=reset_memory,
        )
        legal_scores = logits[0, :len(candidates)]
        if not torch.isfinite(legal_scores).all():
            raise ValueError("nonfinite adapter policy score")
        if scores_out is not None:
            scores_out.update(zip((c.action_id for c in candidates), legal_scores.tolist(), strict=True))
        return candidates[int(legal_scores.argmax())].action_id, next_state


def _eval_calibration_pairs(model_scenario_pairs, frame_fn, backbone, *, step_cache=None):
    """Evaluate the deployed ensemble on common, reserved calibration cases."""
    utility = 0.0
    for member, scenario in model_scenario_pairs:
        ep = scenario.new_episode()
        history, state = [], None
        while not ep.done:
            cands = ep.observe()
            cache_key = (scenario.scenario_id, tuple(history))
            chosen, state = pick_adapter_action(
                member, cands, history, state, frame_fn, backbone,
                step_cache=step_cache, cache_key=cache_key,
            )
            res = ep.step(chosen)
            history.append((chosen, res.hit))
        utility += _episode_utility(ep.metrics())
    return utility


def split_train_calibration(scenarios_by_domain, cal_per_family=4):
    """Deterministically partition train split into train_fit and train_cal (zero held-out access)."""
    fit_scenarios, cal_scenarios = [], []
    for scenarios in scenarios_by_domain.values():
        by_family = {}
        for s in scenarios:
            by_family.setdefault(s.family, []).append(s)
        for family in sorted(by_family):
            items = by_family[family]
            if len(items) <= cal_per_family:
                raise ValueError("insufficient train episodes for calibration split")
            fit_scenarios.extend(items[:-cal_per_family])
            cal_scenarios.extend(items[-cal_per_family:])
    return fit_scenarios, cal_scenarios


def split_train_folds(scenarios_by_domain, n_folds=3):
    """Deterministically partition train split into n_folds stratified by domain and family."""
    if n_folds == 1:
        fit_s, cal_s = split_train_calibration(scenarios_by_domain, cal_per_family=1)
        return [(fit_s, cal_s)]
    folds = [([], []) for _ in range(n_folds)]
    for scenarios in scenarios_by_domain.values():
        by_family = {}
        for s in scenarios:
            by_family.setdefault(s.family, []).append(s)
        for family in sorted(by_family):
            items = by_family[family]
            if len(items) < n_folds:
                raise ValueError("insufficient train episodes for k-fold split")
            for fold_idx in range(n_folds):
                oof = [s for idx, s in enumerate(items) if idx % n_folds == fold_idx]
                fit = [s for idx, s in enumerate(items) if idx % n_folds != fold_idx]
                folds[fold_idx][0].extend(fit)
                folds[fold_idx][1].extend(oof)
    return folds


def _fit_single_member(fit_scenarios, frame_fn, active_backbone, *, seed, use_backbone,
                       epochs_stage1, epochs_dagger, step_cache=None):
    torch.manual_seed(seed)
    model = CalibratedSetAdapter(use_backbone=use_backbone)
    stage1_demos = collect_trajectories(
        fit_scenarios, frame_fn, active_backbone, seed=seed, policy=None,
        explore_prob=0.35, step_cache=step_cache,
    )
    before = _train_epoch(model, stage1_demos, None, seed=seed)

    optimizer = torch.optim.AdamW(model.parameters(), lr=3e-3, weight_decay=1e-2)
    scheduler = torch.optim.lr_scheduler.CosineAnnealingLR(
        optimizer, T_max=epochs_stage1, eta_min=3e-4
    )
    steps_count = 0
    for ep in range(epochs_stage1):
        stats = _train_epoch(model, stage1_demos, optimizer, seed=seed + ep)
        scheduler.step()
        steps_count += stats["optimizer_steps"]

    # Online DAgger strictly on this fold's fit_scenarios.
    model.eval()
    dagger_demos = collect_trajectories(
        fit_scenarios, frame_fn, active_backbone, seed=seed + 1000,
        policy=model, step_cache=step_cache,
    )
    combined = stage1_demos + dagger_demos
    model.train()
    optimizer2 = torch.optim.AdamW(model.parameters(), lr=1.5e-3, weight_decay=1e-2)
    scheduler2 = torch.optim.lr_scheduler.CosineAnnealingLR(
        optimizer2, T_max=epochs_dagger, eta_min=2e-4
    )
    for ep in range(epochs_dagger):
        stats = _train_epoch(model, combined, optimizer2, seed=seed + 2000 + ep)
        scheduler2.step()
        steps_count += stats["optimizer_steps"]

    model.eval()
    after = _train_epoch(model, combined, None, seed=seed)
    return model, before, after, steps_count, len(dagger_demos)


def _calibrate_ensemble(ensemble, cal_pairs, frame_fn, backbone, *,
                            fusion_grid=(0.5, 1.0, 1.5),
                            stop_grid=(-3.5, -2.75, -2.0, -1.25, -0.5, 0.0),
                            wait_grid=(-1.5, -0.75, -0.25, 0.0, 0.5),
                            step_cache=None):
    """Calibrate actual pooled predictions on common, reserved train scenarios."""
    ensemble.eval()
    static_pairs = [(m, s) for m, s in cal_pairs if s.domain == "kingdoms"]
    stream_pairs = [(m, s) for m, s in cal_pairs if s.domain == "infil"]

    best_fusion, best_static, best_u = fusion_grid[0], stop_grid[-1], -1e9
    for fw in fusion_grid:
        for sb in stop_grid:
            ensemble.set_calibration(
                hit_fusion_weight=fw, stop_bias_static=sb, stop_bias_stream=sb, wait_bias=0.0
            )
            u = _eval_calibration_pairs(static_pairs, frame_fn, backbone, step_cache=step_cache)
            if u > best_u:
                best_u, best_fusion, best_static = u, fw, sb

    best_stream, best_wait, best_su = best_static, wait_grid[0], -1e9
    for sb in stop_grid:
        for wb in wait_grid:
            ensemble.set_calibration(
                hit_fusion_weight=best_fusion, stop_bias_static=best_static,
                stop_bias_stream=sb, wait_bias=wb,
            )
            u = _eval_calibration_pairs(stream_pairs, frame_fn, backbone, step_cache=step_cache)
            if u > best_su:
                best_su, best_stream, best_wait = u, sb, wb

    ensemble.set_calibration(
        hit_fusion_weight=best_fusion, stop_bias_static=best_static,
        stop_bias_stream=best_stream, wait_bias=best_wait,
    )
    return {
        "hit_fusion_weight": best_fusion,
        "stop_bias_static": best_static,
        "stop_bias_stream": best_stream,
        "wait_bias": best_wait,
        "calibration_episodes": len(cal_pairs),
        "cal_utility_static": best_u,
        "cal_utility_stream": best_su,
    }


def fit_calibrated_adapter(scenarios_by_domain, frame_fn, backbone, *, seed, use_backbone=True,
                           epochs_stage1=18, epochs_dagger=10, n_folds=3, cal_per_family=None,
                           fusion_grid=(0.5, 1.0, 1.5),
                           stop_grid=(-3.5, -2.75, -2.0, -1.25, -0.5, 0.0),
                           wait_grid=(-1.5, -0.75, -0.25, 0.0, 0.5)):
    """Fit members on train-only subsets, then tune deployed ensemble on a shared reserve."""
    if any(s.split != "train" for group in scenarios_by_domain.values() for s in group):
        raise ValueError("adapter fit requires train-only scenarios")
    fit_pool, cal_scenarios = split_train_calibration(
        scenarios_by_domain, cal_per_family=4 if cal_per_family is None else cal_per_family
    )
    # All members must exclude the entire common calibration set. The members
    # still receive diverse stratified subsets, but no single-member surrogate
    # is used to set deployment thresholds.
    if cal_per_family is not None or n_folds == 1:
        folds = [(fit_pool, [])]
    else:
        by_domain = {d: [s for s in fit_pool if s.domain == d] for d in scenarios_by_domain}
        folds = split_train_folds(by_domain, n_folds=n_folds)
    import hashlib
    fingerprint = lambda s: hashlib.sha256(repr((s.domain, s.budget, s._items)).encode()).hexdigest()
    fit_hashes = [fingerprint(s) for s in fit_pool]
    cal_hashes = [fingerprint(s) for s in cal_scenarios]
    if (len(set(fit_hashes)) != len(fit_hashes) or len(set(cal_hashes)) != len(cal_hashes)
            or set(fit_hashes) & set(cal_hashes)):
        raise ValueError("duplicate or overlapping ensemble populations")
    active_backbone = backbone if use_backbone else None
    step_cache = {}

    start = time.monotonic()
    members = []
    befores, afters = [], []
    total_steps = 0
    total_dagger = 0
    for fold_idx, (fit_scenarios, oof_scenarios) in enumerate(folds):
        member, before, after, opt_steps, n_dag = _fit_single_member(
            fit_scenarios, frame_fn, active_backbone,
            seed=seed + 100 * fold_idx, use_backbone=use_backbone,
            epochs_stage1=epochs_stage1, epochs_dagger=epochs_dagger,
            step_cache=step_cache,
        )
        members.append(member)
        befores.append(before)
        afters.append(after)
        total_steps += opt_steps
        total_dagger += n_dag

    ensemble = CalibratedSetEnsemble(members).eval()
    cal_pairs = [(ensemble, s) for s in cal_scenarios]
    calibration = _calibrate_ensemble(
        ensemble, cal_pairs, frame_fn, active_backbone,
        fusion_grid=fusion_grid, stop_grid=stop_grid, wait_grid=wait_grid,
        step_cache=step_cache,
    )
    info = {
        "before": befores[0],
        "after": afters[0],
        "ensemble_members": len(members),
        "calibration_episodes": len(cal_pairs),
        "calibration_mode": "common-reserve-actual-ensemble",
        "calibration_population_sha256": hashlib.sha256("".join(cal_hashes).encode()).hexdigest(),
        "fit_pool_sha256": hashlib.sha256("".join(fit_hashes).encode()).hexdigest(),
        "calibration_scenario_ids": [s.scenario_id for s in cal_scenarios],
        "member_fit_scenario_ids": [[s.scenario_id for s in fs] for fs, _ in folds],
        "utility_weights": UTILITY_WEIGHTS,
        "dagger_trajectories": total_dagger,
        "optimizer_steps": total_steps,
        "calibration": calibration,
        "seconds": time.monotonic() - start,
        "trainable_parameters": sum(p.numel() for p in ensemble.parameters() if p.requires_grad),
    }
    return ensemble, info
