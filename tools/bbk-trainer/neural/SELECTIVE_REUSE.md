# Selective fallback in offline BBK experiments

For Classic, Control, Discovery and Discovery V2, call the teacher's
`encode_frame(frame)` once. The self-only student and teacher must share
the identical spatial weights, features and evaluation mode. Call
`student.score_encoded(frame, nodes, 1, incoming)` first. If the router
escalates, call `teacher.score_encoded(frame, nodes, 1, incoming)` with the
original recurrent state. Commit only the state of the selected exit.
The two message passing paths differ, so their outputs cannot be shared.

For Kingdoms and Infiltration, run perception once and pass its logits
to `fallback_labs.prepare`. Use the cues and immediate utility for the
student. On escalation pass the same probabilities and immediate utility
to `continue_plan` with the original perception output. Keep the existing
action legality and Infiltration stop guard. Discard all intermediates at
the end of each decision.

Run `python -m unittest test_policy test_shared_fallback` in this folder.
The experimental router and fitted research checkpoints are external to
nightly. These helpers do not enable an autopilot policy.
