//! Synthetic Apps and BBK states: Embedded, registered, no companion and no network.

use fleetworks_desktop::State;

fn seed(state: &mut State, scene: &str) {
    super::readiness_scenes::embedded_status_checks(state);
    assert!(
        state.seed_bbk_fixture(scene),
        "known BBK fixture scene {scene}"
    );
}

pub fn workstation_apps(state: &mut State) {
    seed(state, "workstation");
}
pub fn apps_starting(state: &mut State) {
    seed(state, "apps-starting");
}
pub fn setup(state: &mut State) {
    seed(state, "setup");
}
pub fn simulation_setup(state: &mut State) {
    seed(state, "v4-setup");
}
pub fn simulation_noon(state: &mut State) {
    seed(state, "v4-noon");
}
pub fn simulation_midnight(state: &mut State) {
    seed(state, "v4-midnight");
}
pub fn simulation_timeline(state: &mut State) {
    seed(state, "v4-public-timeline");
}
pub fn studio_replay(state: &mut State) {
    seed(state, "studio-replay");
}
pub fn studio_why(state: &mut State) {
    seed(state, "studio-why");
}
pub fn studio_long_name(state: &mut State) {
    seed(state, "studio-long-name");
}
pub fn studio_alternative(state: &mut State) {
    seed(state, "studio-alternative");
}
pub fn studio_unavailable(state: &mut State) {
    seed(state, "studio-unavailable");
}
pub fn studio_laboratory(state: &mut State) {
    seed(state, "studio-laboratory");
}
pub fn studio_results(state: &mut State) {
    seed(state, "studio-results");
}
pub fn simulation_player_timeline(state: &mut State) {
    seed(state, "v4-timeline");
}
pub fn simulation_public(state: &mut State) {
    seed(state, "v4-public");
}
pub fn game(state: &mut State) {
    seed(state, "game");
}
pub fn trace(state: &mut State) {
    seed(state, "trace");
}
pub fn confirm(state: &mut State) {
    seed(state, "confirm");
}
pub fn target(state: &mut State) {
    seed(state, "target");
}
pub fn autopilot(state: &mut State) {
    seed(state, "autopilot");
}
pub fn hidden_bomb_p2(state: &mut State) {
    seed(state, "hidden-bomb-p2");
}
pub fn ghost_entry(state: &mut State) {
    seed(state, "ghost-entry");
}
pub fn sessions(state: &mut State) {
    seed(state, "sessions");
}
pub fn timeline(state: &mut State) {
    seed(state, "timeline");
}
pub fn showcase(state: &mut State) {
    seed(state, "showcase");
}
pub fn autopilot_io(state: &mut State) {
    seed(state, "autopilot-io");
}
pub fn autopilot_io_route(state: &mut State) {
    seed(state, "autopilot-io-route");
}

pub fn autopilot_execute(state: &mut State) {
    seed(state, "autopilot-execute");
}
pub fn autopilot_published(state: &mut State) {
    seed(state, "autopilot-published");
}
pub fn autopilot_fallback(state: &mut State) {
    seed(state, "autopilot-fallback");
}
pub fn autopilot_opponent(state: &mut State) {
    seed(state, "autopilot-opponent");
}
pub fn autopilot_expanded(state: &mut State) {
    seed(state, "autopilot-expanded");
}
pub fn turn_transition(state: &mut State) {
    seed(state, "turn-transition");
}
pub fn ghost_acquired(state: &mut State) {
    seed(state, "ghost-acquired");
}
pub fn finished(state: &mut State) {
    seed(state, "finished");
}
pub fn autopilot_io_timeline(state: &mut State) {
    seed(state, "autopilot-io-timeline");
}
