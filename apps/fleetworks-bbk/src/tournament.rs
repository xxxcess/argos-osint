//! Headless paired Classic matches. Never opens or modifies a player's saves.
use crate::game::{self, Input, Pilot, Setup};
use anyhow::{ensure, Result};
use fleetworks_bbk_contracts::Outcome;
use std::time::Instant;

pub(super) fn run(start: u64, count: u64) -> Result<()> {
    ensure!(
        (1..=10000).contains(&count) && start.checked_add(count).is_some(),
        "Invalid seed range"
    );
    println!("seed,side,result,neural_ns,planner_ns");
    for seed in start..start + count {
        for side in 0..2 {
            let mut setup = Setup::new(true);
            for team in 0..2 {
                for slot in 0..setup.teams[team].len() {
                    setup.set_pilot(
                        team,
                        slot,
                        if side == team {
                            Pilot::Neural
                        } else {
                            Pilot::Planner
                        },
                    );
                }
            }
            let mut state = setup.start(seed)?.state;
            let mut times = [Vec::new(), Vec::new()];
            let outcome = loop {
                if let Some(end) = state.outcome {
                    break end;
                }
                ensure!(
                    state.revision < 3000,
                    "Classic failed to terminate for seed {seed}"
                );
                let team = state.active_team.index();
                let active = state
                    .active()
                    .ok_or_else(|| anyhow::anyhow!("Missing active unit"))?;
                let slot = state.order[team]
                    .iter()
                    .position(|id| id == &active.id)
                    .ok_or_else(|| anyhow::anyhow!("Unknown unit"))?;
                let is_neural = setup.pilot(team, slot) == Pilot::Neural;
                let now = Instant::now();
                let (frame, _) =
                    game::scored_transition(&state, state.revision, Input::Plan, is_neural)?;
                let ns = now.elapsed().as_nanos();
                let expected = if is_neural {
                    "BBK neural net"
                } else {
                    "Local planner"
                };
                ensure!(
                    frame
                        .receipt
                        .as_deref()
                        .is_some_and(|s| s.starts_with(expected) && !s.contains("fallback")),
                    "Unexpected controller at seed {seed}"
                );
                times[usize::from(!is_neural)].push(ns.to_string());
                state = frame.state;
            };
            let result = match outcome {
                Outcome::Winner { team } if team.index() == side => "win",
                Outcome::Winner { .. } => "loss",
                Outcome::Draw => "draw",
            };
            println!(
                "{seed},{side},{result},{},{}",
                times[0].join(" "),
                times[1].join(" ")
            );
        }
    }
    Ok(())
}
