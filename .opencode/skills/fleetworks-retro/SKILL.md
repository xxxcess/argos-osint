---
name: fleetworks-retro
description: Improve Fleetworks workflows and retire obsolete planning artifacts at normal closeout or during a requested retrospective.
---

# Fleetworks retrospective

Use the evidence already collected. At normal closeout, review repeatable rework, misleading checks, or stale guidance after scoped verification. On request, review the named workflow even if it ended early. A stop or wrap-up request takes priority. [Scope and finish line](../../../docs/wiki/code/agent-workflow.md#scope-and-finish-line)

Before inspecting code or diffs—right after reading the relevant repository docs and active plan—ask the user whether to post review findings as PR comments or apply improvements directly, unless the current session already specifies how to proceed. When instructed to apply improvements, implement the verified changes and watch and address any high-impact CI issues on the target PR or branch until all or nearly all issues are resolved.

1. **Find the cause.** Start with user corrections, task-owned diffs, the active plan, and actual check results. Keep a finding when you can name the repeated cost, the source that caused it, and what would catch or prevent it next time. Continue to planning cleanup even when the evidence yields no workflow change.
2. **Check the existing path.** Read the relevant command, fixture, or guide before adding anything. Use the routes below to identify which check proves the behavior and which evidence is still missing.
3. **Make the smallest durable change within scope.** Put a mechanical invariant in the existing check. Fix a weak navigation pointer or a stale instruction at its canonical source. Lead with the trigger, use repository terms, and give the action an observable finish condition. Move detail behind a link when only one workflow needs it. Verify the affected change. Carry product changes, broader gates, and changes outside the current authorization into the handoff as concrete proposals.
4. **Remove obsolete planning artifacts.** Review named plans in scope against landing commits, outstanding obligations, and current maintained references. Delete files for implemented features and plans that have been superseded or are no longer applicable. Carry forward any uniquely useful decisions, evidence, and open follow-up into maintained docs or an active handoff. Repair incoming links with current documentation or a commit-pinned copy in Git history. Stage tracked removals by exact path, remove empty task directories, and verify the diff and documentation links. Preserve other work and local files with uncommitted user changes. [Planning retention](../../../docs/wiki/code/planning-artifacts.md#retention-in-git)
5. **Close the loop.** Report the highest-impact lesson first with the observed failure, proposed file or check, and how to prove the improvement. Record applied changes, removed planning paths, and actual results. Keep raw logs, credentials, personal paths, and session identifiers out of tracked guidance. Reuse the active plan for deferred work. [Planning retention](../../../docs/wiki/code/planning-artifacts.md#retention-in-git)

| Evidence to verify | Where to look |
| --- | --- |
| Rune view, interaction, or Assistant answer | [Rune Runtime and inspected captures](../../../.opencode/skills/fleetworks-rune-verify/SKILL.md) · [Packaged offline inference](../../../deploy/inbox-qa.md) |
| Embedded or Distributed storage and API behavior | [Transport parity](../../../docs/wiki/code/native-connections.md#backend-types-and-parity) · [Isolated testing](../../../.opencode/skills/argos-testing/SKILL.md) |
| Intel Web rendering, focus, or data flow | [React UI verification](../../../.opencode/skills/argos-react-ui/SKILL.md) |
| Local Cargo, package, or Nightly evidence | [Build graph ownership](../../../docs/wiki/code/agent-workflow.md#keep-one-reusable-build-graph) · [Artifact provenance](../../../docs/wiki/code/build-artifacts.md) · [Nightly gates](../../../.agents/skills/gsd/SKILL.md#nightly-workflow-canonical) |

Keep inspected output, real inference, installed-platform behavior, and exact-revision CI results tied to the checks that produced them.

Inspired by Matt Pocock’s [retro](https://github.com/mattpocock/skills/blob/main/skills/engineering/retro/SKILL.md) and [writing-for-agents](https://github.com/mattpocock/skills/blob/main/skills/productivity/writing-for-agents/SKILL.md).
