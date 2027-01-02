"""Small CPU graph/temporal ablations for the synthetic Vigil correlation pilot.

Input adjacency is [batch, time, relation, destination, source]. All graph
updates, pooling, recurrent updates and auxiliary outputs obey the observation
mask. No model looks at labels, latent scenarios, or evidence guards at inference.
The experimental architectures use a fixed hidden width; adding components
therefore adds parameters. The runner should record parameter count, latency and
per-profile metrics rather than equating equal width with equal capacity.
"""

import torch
from torch import nn


class RelationalFrameEncoder(nn.Module):
    """Two-hop shared-weight relational encoder with coverage-aware masked pooling."""

    def __init__(self, features, relations, hidden):
        super().__init__()
        self.relations = relations
        self.hidden = hidden
        self.project = nn.Linear(features, hidden)
        self.proj_norm = nn.LayerNorm(hidden)
        self.root = nn.Linear(hidden, hidden)
        # Concatenation before this projection gives each relation its own
        # learned transformation; the linear output sums relation messages.
        self.relation = nn.Linear(relations * hidden, hidden, bias=False)
        self.normal = nn.LayerNorm(hidden)
        self.hop_scale = nn.Parameter(torch.tensor(0.5))
        # Node mean + max + observed node fraction (1 scalar, permutation-invariant).
        self.frame = nn.Linear(2 * hidden + 1, hidden)
        self.act = nn.GELU()

    def _mp_step(self, node, weight, valid_node):
        message = torch.matmul(weight, node.unsqueeze(2))
        message = message.transpose(2, 3).flatten(3)
        delta = self.act(self.root(node) + self.relation(message))
        updated = self.normal(node + self.hop_scale * delta)
        return torch.where(valid_node, updated, 0.0)

    def forward(self, x, adj, present):
        valid_node = present.unsqueeze(-1)
        # A missing observation is not a zero-valued measurement. Ignore even
        # stale payload or edge values if either endpoint was not observed.
        node = self.act(self.proj_norm(self.project(torch.where(valid_node, x, 0.0))))
        node = torch.where(valid_node, node, 0.0)
        valid_pair = present.unsqueeze(-1) & present.unsqueeze(-2)
        weight = torch.where(valid_pair.unsqueeze(2), adj, 0.0)
        weight = weight / weight.sum(dim=-1, keepdim=True).clamp_min(1.0)
        # Two shared-weight relational hops let file <-> actor <-> network interact in one frame.
        node = self._mp_step(node, weight, valid_node)
        node = self._mp_step(node, weight, valid_node)
        return node

    def pool(self, updated, present):
        valid_node = present.unsqueeze(-1)
        frame_present = present.any(dim=-1)
        count = present.sum(dim=-1, keepdim=True).clamp_min(1)
        mean = updated.sum(dim=-2) / count
        max_value = updated.masked_fill(~valid_node, torch.finfo(updated.dtype).min)
        maximum = max_value.amax(dim=-2)
        maximum = torch.where(frame_present.unsqueeze(-1), maximum, 0.0)
        node_frac = present.to(updated.dtype).mean(dim=-1, keepdim=True)
        frame = self.act(self.frame(torch.cat([mean, maximum, node_frac], dim=-1)))
        frame = torch.where(frame_present.unsqueeze(-1), frame, 0.0)
        return frame, frame_present


def masked_mean(values, valid):
    safe_values = torch.where(valid.unsqueeze(-1), values, 0.0)
    return safe_values.sum(dim=1) / valid.sum(dim=1, keepdim=True).clamp_min(1)


def masked_max(values, valid):
    any_valid = valid.any(dim=1, keepdim=True)
    filled = values.masked_fill(~valid.unsqueeze(-1), torch.finfo(values.dtype).min)
    maximum = filled.amax(dim=1)
    return torch.where(any_valid, maximum, 0.0)


class Model(nn.Module):
    """B: 2-hop R-GNN; C: R-GNN+GRU+entity readout; D: C+4-head attention; E: D+aux heads.

    `forward(x, adj, present)` returns `logits` for all six primary classes.
    E additionally returns logits `domains` [B,2] and `evidence` [B,T,N].
    Apply BCEWithLogitsLoss only to known domain targets and observed nodes.
    Prediction heads never accept auxiliary ground truth as an input.
    """

    def __init__(self, arm, features, relations, nodes, steps, hidden=24):
        super().__init__()
        self.arm = str(arm).upper()
        if self.arm not in ("B", "C", "D", "E"):
            raise ValueError(f"unknown model arm {arm!r}")
        self.features = int(features)
        self.relations = int(relations)
        self.nodes = int(nodes)
        self.steps = int(steps)
        self.hidden = int(hidden)
        self.graph = RelationalFrameEncoder(features, relations, hidden)
        if self.arm in ("C", "D", "E"):
            self.gru = nn.GRUCell(hidden, hidden)
            # Persistent per-entity trajectory readout: [final, peak, mean, coverage_frac].
            self.entity_fuse = nn.Linear(3 * hidden + 1, hidden)
        if self.arm in ("D", "E"):
            self.n_heads = 4
            self.attention = nn.Linear(hidden, self.n_heads)
            self.attn_proj = nn.Linear(self.n_heads * hidden, hidden)
        fuse_in = (
            5 * hidden if self.arm in ("D", "E")
            else 4 * hidden if self.arm == "C"
            else 2 * hidden
        )
        self.fuse = nn.Sequential(
            nn.Linear(fuse_in, hidden),
            nn.LayerNorm(hidden),
            nn.GELU(),
        )
        self.classify = nn.Linear(hidden, 6)
        # Keep shared D/E construction order identical for paired seeds.
        if self.arm == "E":
            self.domain_head = nn.Linear(hidden, 2)
            self.evidence_head = nn.Sequential(
                nn.Linear(hidden * 3, hidden), nn.GELU(), nn.Linear(hidden, 1)
            )

    def _temporal_states(self, node, present):
        if self.arm == "B":
            return node, None
        batch, steps, nodes, width = node.shape
        state = node.new_zeros(batch * nodes, width)
        history = []
        # The shared per-node recurrent state tracks persistent graph entities
        # over time without learning a positional ID. Frame-level pooling before
        # recurrence would collapse same-actor and different-actor histories
        # even when each frame has valid attributed relationships.
        # Missing nodes retain their state but contribute no frame evidence.
        for step in range(steps):
            updated = self.gru(node[:, step].reshape(batch * nodes, width), state)
            step_valid = present[:, step].reshape(batch * nodes, 1)
            state = torch.where(step_valid, updated, state)
            visible = torch.where(step_valid, state, 0.0)
            history.append(visible.reshape(batch, nodes, width))
        return torch.stack(history, dim=1), state.reshape(batch, nodes, width)

    def _entity_pool(self, temporal, final_state, present):
        ever = present.any(dim=1)
        ever_u = ever.unsqueeze(-1)
        final_masked = torch.where(ever_u, final_state, 0.0)
        obs_count = present.sum(dim=1).clamp_min(1).unsqueeze(-1).to(temporal.dtype)
        mean_entity = torch.where(ever_u, temporal.sum(dim=1) / obs_count, 0.0)
        filled = temporal.masked_fill(~present.unsqueeze(-1), torch.finfo(temporal.dtype).min)
        peak_entity = torch.where(ever_u, filled.amax(dim=1), 0.0)
        obs_frac = present.to(temporal.dtype).mean(dim=1).unsqueeze(-1)
        ent = self.graph.act(
            self.entity_fuse(torch.cat([final_masked, peak_entity, mean_entity, obs_frac], dim=-1))
        )
        ent = torch.where(ever_u, ent, 0.0)
        cnt = ever.sum(dim=-1, keepdim=True).clamp_min(1)
        ent_mean = ent.sum(dim=-2) / cnt
        ent_max = ent.masked_fill(~ever_u, torch.finfo(ent.dtype).min).amax(dim=-2)
        ent_max = torch.where(ever.any(dim=-1, keepdim=True), ent_max, 0.0)
        return ent_mean, ent_max, final_masked

    def forward(self, x, adj, present):
        present = present.bool()
        node = self.graph(x, adj, present)
        temporal, final_state = self._temporal_states(node, present)
        states, valid = self.graph.pool(temporal, present)
        t_mean = masked_mean(states, valid)
        t_max = masked_max(states, valid)
        if self.arm in ("D", "E"):
            # Finite sentinel plus explicit masking keeps all-invalid input finite.
            score = self.attention(states)
            score = score.masked_fill(~valid.unsqueeze(-1), torch.finfo(score.dtype).min)
            weight = score.softmax(dim=1) * valid.unsqueeze(-1).to(states.dtype)
            weight = weight / weight.sum(dim=1, keepdim=True).clamp_min(1e-8)
            heads = torch.einsum("btk,bth->bkh", weight, states).flatten(1)
            t_attn = self.graph.act(self.attn_proj(heads))
            ent_mean, ent_max, final_masked = self._entity_pool(temporal, final_state, present)
            combined = torch.cat([t_attn, t_mean, t_max, ent_mean, ent_max], dim=-1)
        elif self.arm == "C":
            ent_mean, ent_max, final_masked = self._entity_pool(temporal, final_state, present)
            combined = torch.cat([t_mean, t_max, ent_mean, ent_max], dim=-1)
        else:
            final_masked = None
            combined = torch.cat([t_mean, t_max], dim=-1)
        representation = self.fuse(combined)
        result = {"logits": self.classify(representation)}
        if self.arm == "E":
            result["domains"] = self.domain_head(representation)
            final_bc = final_masked.unsqueeze(1).expand_as(temporal)
            evidence = self.evidence_head(torch.cat([node, temporal, final_bc], dim=-1)).squeeze(-1)
            result["evidence"] = evidence.masked_fill(~present.bool(), 0.0)
        return result


def smoke_test():
    """Exercise graph axes, masking, paired initialization, and autograd."""
    b, t, n, f, r = 5, 6, 4, 9, 3
    gen = torch.Generator().manual_seed(100)
    x = torch.randn(b, t, n, f, generator=gen)
    adj = (torch.rand(b, t, r, n, n, generator=gen) > 0.65).float()
    present = torch.rand(b, t, n, generator=gen) > 0.3
    present[0] = False  # Entirely absent graph session.
    present[1, 2] = False  # Missing internal frame before later observations.
    pair = (present.unsqueeze(-1) & present.unsqueeze(-2)).unsqueeze(2)
    noisy_x = torch.where(present.unsqueeze(-1), x, float("nan"))
    noisy_adj = torch.where(pair, adj, float("nan"))
    permutation = torch.tensor([3, 1, 0, 2])
    empty_x = torch.full_like(x, float("nan"))
    empty_adj = torch.full_like(adj, float("nan"))
    result_d = None
    counts = {}
    for arm in ("B", "C", "D", "E"):
        torch.manual_seed(13)
        model = Model(arm, f, r, n, t)
        counts[arm] = sum(p.numel() for p in model.parameters())
        output = model(x, adj, present)
        assert output["logits"].shape == (b, 6)
        if arm == "E":
            assert output["domains"].shape == (b, 2)
            assert output["evidence"].shape == (b, t, n)
            assert (output["evidence"][~present] == 0).all()
        else:
            assert set(output) == {"logits"}
        assert all(torch.isfinite(v).all() for v in output.values())
        with torch.no_grad():
            noisy = model(noisy_x, noisy_adj, present)
            for key, value in output.items():
                torch.testing.assert_close(noisy[key], value, atol=0, rtol=0)
            # A node's array slot is not a stable entity ID.
            permuted = model(
                x[:, :, permutation],
                adj[:, :, :, permutation, :][:, :, :, :, permutation],
                present[:, :, permutation],
            )
            torch.testing.assert_close(permuted["logits"], output["logits"], atol=2e-6, rtol=2e-6)
            if arm == "E":
                torch.testing.assert_close(
                    permuted["evidence"], output["evidence"][..., permutation],
                    atol=2e-6, rtol=2e-6,
                )
            empty = model(empty_x, empty_adj, torch.zeros_like(present))
            assert all(torch.isfinite(v).all() for v in empty.values())
        if arm == "D":
            result_d = output["logits"].detach().clone()
        if arm == "E":
            torch.testing.assert_close(output["logits"], result_d, atol=0, rtol=0)
        loss = sum(v.square().mean() for v in output.values())
        loss.backward()
        assert all(p.grad is not None and torch.isfinite(p.grad).all() for p in model.parameters())
    assert counts["B"] < counts["C"] < counts["D"] < counts["E"]
    delayed_actor_test()
    return counts


def delayed_actor_test():
    """Same frame multisets, different persistent actor histories.

    The two samples contain the same file and network observations and one edge
    in each observed event frame. Only the actor slot linked to the later event
    changes. The actor slots have identical input features. Their graph state
    can distinguish a repeated attributed relationship without exposing an ID
    feature. B is permutation-invariant per frame; recurrent arms need only be
    invariant under a consistent permutation across the whole sequence.
    """
    t, n, f, r = 3, 4, 5, 2
    x = torch.zeros(2, t, n, f)
    x[:, :, 0, 0] = 1  # File role.
    x[:, :, 1, 1] = 1  # Network role.
    x[:, :, 2:, 2] = 1  # Two indistinguishable actor roles.
    x[:, 0, 0, 3] = 3  # Earlier file evidence.
    x[:, 2, 1, 4] = 4  # Later network evidence.
    present = torch.ones(2, t, n, dtype=torch.bool)
    present[:, 1] = False  # A gap before the later observation.
    adj = torch.zeros(2, t, r, n, n)
    adj[:, 0, 0, 2, 0] = 1  # Both histories: file linked to actor 2.
    adj[0, 2, 1, 2, 1] = 1  # Repeated actor.
    adj[1, 2, 1, 3, 1] = 1  # Different actor, identical frame multiset.
    with torch.no_grad():
        for arm in ("B", "C", "D", "E"):
            torch.manual_seed(27)
            model = Model(arm, f, r, n, t)
            logits = model(x, adj, present)["logits"]
            if arm == "B":
                torch.testing.assert_close(logits[0], logits[1], atol=2e-6, rtol=2e-6)
            else:
                delta = (logits[0] - logits[1]).abs().max().item()
                assert delta > 1e-7, (arm, delta)


if __name__ == "__main__":
    torch.set_num_threads(1)
    print("model smoke test passed:", smoke_test())
