# What can Fleetworks learn by observing its own decisions?

**Keep the existing policies. Use the observer to explain decisions.**
Six signals often identified the operation a model was about to perform.
The strongest clue was already available in its preliminary choice.
Monitoring all six signals cost more CPU than the existing selective
policy in both pilots. A cheaper rule based on the gap between the two
leading scores deserves further testing in Fleetworks Vigil.

## What the neural cloud can show

The pilots encode observations at each node and update recurrent memory.
A local head proposes an action. Association passes messages between
nodes and can revise that proposal. A linear predictor trained on separate
sessions forecasts the next encoded observation from the preceding memory.
Attention can then decide whether to pay for association. The graph affects
the current scores. The recurrent update happens once, before that choice.

We measured six quantities available before association.

| Signal | What a change means |
| --- | --- |
| Activity | The encoded input grew or shrank in magnitude. |
| Direction | Preliminary scores shifted between two action groups. |
| Focus | One node held a larger share of memory energy. |
| Ambiguity | The two best legal choices moved closer together. |
| Surprise | Incoming evidence differed from the forecast. |
| Stability | A higher value means a smaller change in recurrent memory. |

A cloud replay can show these as changing particle intensities and show
the measured action sequence separately. For instance, a surprising observation
can still leave one clear choice. Show the preliminary operation, the
final operation and whether the choice changed. The measured score shift
is available only after refinement. It would leak the answer if used to
decide whether to run refinement. The clips were selected by operation
for illustration. Human recognition of these patterns remains untested.

## How much information survived compression?

We followed the full graph policy on three shifted panels of 1,024
synthetic sessions per task, reused across five fits. Across those fits we recorded
40,300 active decisions in Dataset Studio and 286,918 in Vigil. A phase
means inspect, verify or stop in Studio and defer, file alert or network
alert in Vigil. A class-balanced linear classifier predicted the current
phase and, where another decision existed in that session, the next phase.

| Representation | Studio now / next | Vigil now / next |
| --- | ---: | ---: |
| Step number | .268 / .387 | .267 / .264 |
| Six random projections | .610 / .530 | .365 / .326 |
| Six principal components | .611 / .568 | .399 / .358 |
| Six observer signals | .829 / .679 | .555 / .428 |
| All encoded and memory values | .920 / .812 | .514 / .420 |
| Eight levels per signal, frequency counts | .843 / .739 | .457 / .403 |
| Preliminary action family directly | .971 / — | .687 / — |

These are macro F1 scores for imitating the model. The direct baseline
reads the family of the preliminary legal action at the same state and
full-policy Vigil threshold. It needs no classifier. The full policy still determines
the next observation. Exact action IDs changed on 1,672 Studio and 2,531
Vigil decisions, including changes within a family. An early-only policy
running its own sessions can encounter different states.

Six principal components reconstructed 80.4% and 84.8% of state variance
in Studio and Vigil. The observer reconstructed only 18.0% and 34.6%,
yet gained .218 and .156 current-phase F1 over those components. Its
nonlinear features use model scores, legal competition and prior memory.
PCA has only the current encoding and memory, so these inputs differ. Removing
ambiguity lowered Vigil phase F1 from .555 to .386. Removing surprise
lowered it to .550. The full states still contain 160 and 64 values
respectively. This experiment compressed the readout.

A separate count table strengthened six entries per observed operation.
With eight levels per signal and boundaries fixed from 256 sessions,
increasing experience from 16 to 1,792 further training sessions raised
phase F1 from .800 to .842 in Studio and .290 to .460 in Vigil. Only the
counts adapted. The decision models stayed frozen.

## When did extra computation help?

The pilot gate learned to predict a change of action. A change can help,
hurt or leave the outcome unchanged. Ranking the most ambiguous fifth of
decisions captured 91.7% of changes in Studio and 100% in Vigil. Surprise
alone captured 23.9% and 59.4%. The six-signal gate captured 94.6% and
100%. Live routing used training thresholds, with mandatory Studio checks
near ties and on proposed stops. Transfer reused the other task's fitted
coefficients with local scaling and thresholds.

| Route | Studio F1 | Graph use | CPU µs | Vigil type F1 | Alert recall | Graph use | CPU µs |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Early only | .7445 | 0% | 94 | .6010 | .5150 | 0% | 94 |
| Always | .7625 | 100% | 132 | .5957 | .5020 | 100% | 137 |
| Existing selective | .7625 | 56.9% | 130 | .6007 | .5068 | 35.0% | 117 |
| Ambiguity | .7625 | 56.9% | 152 | .5957 | .5020 | 20.0% | 128 |
| Surprise | .7625 | 67.4% | 165 | .5940 | .5022 | 17.8% | 128 |
| Observer | .7625 | 57.8% | 242 | .5957 | .5020 | 19.0% | 212 |
| Transfer | .7625 | 64.0% | 234 | .5972 | .5038 | 20.1% | 209 |

Studio F1 grades verified findings. Vigil `type_macro_f1` averages F1
over four alert types and requires the correct type at or after onset.
`alert_recall` counts any alert at or after onset on anomalous sessions.
Each Vigil route had its own calibrated cutoff in this comparison.

On three fresh Vigil panels, a simpler implementation of the ambiguity
rule using the full policy's cutoff matched all **287,854** audited
full-policy choices while running the graph 58,849 times (20.4%).
It took 96 µs per decision versus 117 µs for always and 100 µs for
selective. Type F1 was .5821 versus selective's .5862, and alert recall
was .4798 versus .4847. Early only scored .5930 and .5004 at 78 µs.
Matching the full graph establishes fidelity on these sessions. It
leaves the graph's own misses intact.

CPU is mean single-decision thread time on a separate shared replay,
including scoring, monitoring and legal choice. It excludes simulation,
rendering and startup. Compare timings within each run. The fresh
ambiguity rule's type F1 difference versus selective was −.0041 with
a 95% interval of [−.0103, +.0001]. Pilot intervals resample only
the five paired fits, holding sessions fixed. Repeated decisions share
histories. Neither the event count nor a small timing gap establishes
field performance.

## What the other trials add

- [Packaged Studio and Vigil](cognition_bundled.md) tested optional
  review. In Vigil, 603 reviews could recover 237 of 248 available extra
  hits with perfect judgment. Automatically switching would lose 61 hits.
  Studio's primary budget offered zero recoverable alternatives in 1,600
  test tables. Candidate admission limits what review can fix.
- [BBK boards and search](cognition_board.md) tested switching graph
  topology. The observer won 9 Classic, 11 Control and 4 Discovery games,
  24 of 72 overall versus 25 with full messages. It used the full graph
  48.6% of the time and consumed 1.4% more mean CPU. Just 12 starts per
  mode were played from both seats. Across 16 Discovery V2 maps all
  neural arms found 143 of 192 targets. Adaptive search found 150.
- [Kingdoms and Infil](cognition_labs.md) replayed 6,460 paired training
  interventions to measure actual planner benefit. The observer cut calls
  by 24% and 58%. Mean utility changed by +.0038 and −.0090, with both
  intervals spanning zero. A four-cue snapshot used fewer calls and
  scored higher in both labs. The full Infil refit gained utility partly
  by replacing waits with false probes, which the simulator prices lower.

The next experiment should measure whether showing a competing action
helps a person make a better choice, including review time and correct
decisions overturned. The [topology experiments](topology.md) also
suggest recording which messages changed an outcome before adding more
paths to the cloud.

## Reproduce

Run from the repository root with NumPy and CPU PyTorch. These commands
refit the pilots. The linked studies include their own prerequisites
and commands. The direct phase checks write separate `control-*.json`
files. Average their phase macro F1 across fits and sum changed actions.

```sh
export OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 MKL_NUM_THREADS=1
export PYTHONDONTWRITEBYTECODE=1
p=tools/layered
out=.agent-scratch/cognitive
mkdir -p "$out"
python3 "$p/cognition_tests.py" -v
for study in probe signatures control gate fast replay summary
do
    python3 "$p/cognition_${study}.py" "$out" || exit 1
done
```
