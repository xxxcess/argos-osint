# Fleetworks BBK native player

Read the [root instructions](../../AGENTS.md), the [Rust style skill](../../.opencode/skills/argos-rust-style/SKILL.md) and the [Rune verification skill](../../.opencode/skills/fleetworks-rune-verify/SKILL.md). See the [BBK guide](../../docs/wiki/code/bbk.md) for the standalone routes and earlier Embedded player.

- The standalone window owns Classic setup, saved matches and replay. Use Human and Local planner controllers during setup. Check live commands against the engine revision and authorized active unit. Maintain working offline play without Embedded or Workstation.
- Render the `SessionView` and projected events from `Position::project`. Preserve visibility, remembered contacts and Public and unit replay permissions. Keep replay read-only. Show a decision receipt only when its perspective is authorized.
- Keep the shared rail and Settings in shell chrome. Put game navigation and play controls in the display. Route Inbox and Assistant through typed Workstation handoffs. The local **Why this move?** disclosure reads the saved decision receipt.
- Use the production view and handlers in Rune fixtures. Check compact board and control bounds before input, plus 1440×844 for comparison with the review. Keep fixture saves isolated and record the rendered and inspected evidence by revision.
