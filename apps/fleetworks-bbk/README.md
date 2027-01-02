# BBK Classic

BBK is a standalone Rune player for offline Classic matches. Select the knight avatar to return home, the plus to start a match or the play button to resume one. The default setup uses two human players and three units per side. Select each unit's class and controller before starting. Pick **Human**, **Local planner**, or **BBK neural net** independently for each turn slot. The neural option runs a compact Classic model offline on that unit’s observations. The game engine checks each move. If the model cannot score, the turn receipt identifies the local planner fallback. New matches save the assignment with each unit. Existing matches keep their prior controls.

Select a square with the pointer or arrow keys, then choose an action below the board. The active unit sees its own observation. Cyan outlines show possible moves. Cyan squares are currently visible and faded tokens are remembered contacts. The right panel shows the active unit, projected narration and up to eight recorded turns. At compact sizes use **Show turn details**. **Resume** lists unfinished matches. **BBK Studio** opens recorded games newest first. Choose a permitted unit to see its private receipt in **Why this move?**. Public replay withholds private actions and bombs.

## Data and recovery

The launch protocol chooses a private workspace under the platform's local application data directory. The database is `Fleetworks/bbk/<workspace>/classic.sqlite3`. It stores private engine state. Keep it under the same operating-system user and never publish a copy as a replay. Each accepted command, ordered events, optional end-of-turn snapshot, receipt and updated head commit together. Replay loads one frame at a time. Recorded gaps are labelled. A corrupt head or unreadable database blocks affected commands. Close BBK and preserve the entire workspace directory, including SQLite sidecars, for recovery.

When Venture is listening in the same workspace, its Active trace can show planner requests and whether live commands were saved or rejected. After a successful planner commit, the active planner’s authorized perspective can also supply [two competing action categories and their scores](../../docs/wiki/code/bbk.md#local-decision-activity-in-venture). These one-way local notifications omit match identifiers, unit positions, targets, executable commands and private receipt text. An unavailable or busy listener can miss events. Replay produces no notifications and play stays available without Venture.

Only Venture edits preferences. The optional system cue at the end of a turn uses the macOS system sound player or Linux canberra-gtk-play when present. Its absence has no effect on play.

## Verification

Run the scoped player checks from the workspace root.

```sh
python3 scripts/agent_cargo.py test --locked -p fleetworks-bbk
cargo tree --locked -p fleetworks-bbk --edges normal --prefix none
```

The packaged executable accepts `--health-check` for a non-mutating in-memory save and replay check. Use `--capture <directory>` on a GPU-capable review runner to save Rune PNGs and accessibility trees for setup, noon, midnight, results, match history and replay at 640×480 and 1280×800. These scenes use in-memory matches and bypass launch IPC.

### Classic tactical scoring and installed verification

The neural controller adds a fitted tactical adjustment to each distilled logit before engine validation. It uses visible distances, unit class, action points, attack budget, fields and nearby bombs. The separate experimental Bomber bonus rules are excluded. Human and local planner controls are unchanged.

Run `fleetworks-bbk --benchmark-classic 9200000 1024` for a headless paired check. The arguments are the first seed and seed count (1 to 10,000). Each seed runs twice with opposite sides on the default roster. CSV rows report the neural side (0 or 1), its result and space-separated decision times in nanoseconds for each controller. Count draws as non-wins. Time covers observation through executing a command in memory, excluding setup, rendering, disk writes and CSV formatting. A fallback aborts the run. Use an optimized build for timing.
