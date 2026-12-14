---
name: fleetworks-architecture-review
description: Review a Fleetworks design or recent change, propose deeper modules, and work through domain and interface decisions with the user.
---

# Fleetworks architecture review

Start with the requested behavior and a concrete scenario. If no area is named, use a cluster of recent changes or a recurring failure. Record the revision you inspected. Read the relevant [architecture](../../../docs/wiki/code/architecture.md), [domain terms](../../../docs/wiki/concepts/glossary.md), the [product identity and evidence rules](../../../docs/wiki/concepts/product-identity.md), and existing decisions before proposing changes.

After reading the relevant repository docs and before inspecting code, ask the user whether to post findings as PR comments or apply improvements directly, unless the current session already specifies how to proceed. When instructed to apply improvements, implement the agreed changes and watch and address any high-impact CI issues on the target PR or branch until all or nearly all issues are resolved.

1. **Trace the interface.** Follow a public entry point through the state owner, effects and existing test. Record what callers must know about order, identity, cleanup and errors. Look for repeated knowledge across Rune, Intel Web, the companion or gateway, and workers. Preserve [Embedded and Distributed ownership and parity](../../../docs/wiki/code/native-connections.md#backend-types-and-parity).
2. **Test the seam.** Imagine removing the module. If its obligations spread to callers, it earns its place. If a pass-through disappears without spreading obligations, simplify it. Prefer a module that owns the full behavior behind a small interface. Add an adapter seam when real callers or implementations vary. Test through the interface callers use, with an existing isolated fixture where possible.
3. **Compare candidates.** For each credible change, name the files, the caller knowledge it removes, the invariant it preserves, and one acceptance case. Rank by observed cost and the risk of changing the contract. Surface a conflict with an existing decision only when evidence warrants reopening it. Present candidates before implementing a refactor.
4. **Resolve the next decision.** Check the code for facts and ask the user about the first consequential open choice. Give a recommended answer and a scenario that tests it. Follow dependent questions after that choice is settled. Distinguish product terms such as Job, Attempt and workstation registration from UI labels and persisted implementation states. Record agreed meanings in the canonical glossary or domain page. Use a [named decision record](../../../docs/wiki/code/planning-artifacts.md#retention-in-git) for an agreed tradeoff that would be costly to reverse or rediscover.

The review is ready for discussion when every candidate has source evidence and a public behavior test, and the next material decision is clear.

Inspired by Matt Pocock’s [improve-codebase-architecture](https://github.com/mattpocock/skills/blob/main/skills/engineering/improve-codebase-architecture/SKILL.md), [codebase-design](https://github.com/mattpocock/skills/blob/main/skills/engineering/codebase-design/SKILL.md), [grilling](https://github.com/mattpocock/skills/blob/main/skills/productivity/grilling/SKILL.md), and [domain-modeling](https://github.com/mattpocock/skills/blob/main/skills/engineering/domain-modeling/SKILL.md).
