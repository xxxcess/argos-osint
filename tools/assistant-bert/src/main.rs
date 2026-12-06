pub(crate) mod frame;

#[path = "dialogue.rs"]
mod dialogue;

// Share the private frame contract without pulling the application into the model process.
#[allow(dead_code)]
#[path = "../../../crates/fleetworks-contracts/src/qa_worker.rs"]
pub(crate) mod protocol;

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::io;
use std::io::BufReader;
use std::io::BufWriter;
use std::io::Read;
use std::panic;
use std::path::Path;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::Arc;
use std::sync::OnceLock;
use std::thread;

use anyhow::anyhow;
use anyhow::ensure;
use anyhow::Result;
use rust_bert::pipelines::common::ModelResource;
use rust_bert::pipelines::common::ModelType;
use rust_bert::pipelines::question_answering::Answer;
use rust_bert::pipelines::question_answering::QaInput;
use rust_bert::pipelines::question_answering::QuestionAnsweringConfig;
use rust_bert::pipelines::question_answering::QuestionAnsweringModel;
use rust_bert::resources::LocalResource;
use sha2::Digest;
use sha2::Sha256;
use tch::Device;

use protocol::valid_draft_delta;
use protocol::valid_operational_draft;
use protocol::valid_uncited_reply;
use protocol::verified_operational_sources;
use protocol::QaContextUsage;
use protocol::QaDialogueKind;
use protocol::QaModelTarget;
use protocol::QaPassage;
use protocol::QaWorkerCommand;
use protocol::QaWorkerEvent;
use protocol::QaWorkerOutcome;
use protocol::QaWorkerPanicCause;
use protocol::QaWorkerPanicSource;
use protocol::QaWorkerReply;
use protocol::QaWorkerRequest;
use protocol::QaWorkerSequence;
use protocol::QA_CHOICE_ENV;
use protocol::QA_CONTEXT_USAGE_ENV;
use protocol::QA_CONTEXT_WINDOW_TOKENS;
use protocol::QA_DECODED_CLARIFICATION_ENV;
use protocol::QA_DIALOGUE_ENV;
use protocol::QA_GENERAL_DIALOGUE_ENV;
use protocol::QA_JOB_LOG_CONTEXT_ENV;
use protocol::QA_LEGACY_STREAMING_WINDOW_TOKENS;
use protocol::QA_MAX_FINDINGS;
use protocol::QA_MAX_FRAME_BYTES;
use protocol::QA_MAX_VISIBLE_WORDS;
use protocol::QA_MODEL_CONTEXT_ENV;
use protocol::QA_MODEL_FILES;
use protocol::QA_MODEL_POSITION_BUDGETS_ENV;
use protocol::QA_MODEL_REVISION;
use protocol::QA_MODEL_TARGET_ENV;
use protocol::QA_RESPONSE_PLAN_ENV;
use protocol::QA_STREAMING_ENV;
use protocol::QA_TWO_PASS_ENV;
use protocol::QA_WORKER_PROTOCOL;

const MAX_QUERY_TOKENS: usize = 96;
const MAX_PASSAGE_TOKENS: usize = 384;
const MAX_SEQUENCE_TOKENS: usize = QA_CONTEXT_WINDOW_TOKENS as usize;
const BERT_PAIR_SPECIAL_TOKENS: usize = 3;
const WINDOW_OVERLAP: usize = 32;
const MAX_ANSWER_TOKENS: usize = 36;
const PASSAGES_PER_BATCH: usize = 2;
const MAX_PHYSICAL_BATCH: usize = 2;
const CANDIDATES_PER_PASSAGE: i64 = 4;
const MIN_SCORE: f64 = 0.12;
const COMPETITOR_RATIO: f64 = 0.72;

static STARTUP_PANIC: OnceLock<(QaWorkerPanicSource, u32, QaWorkerPanicCause)> = OnceLock::new();

fn startup_panic(info: &panic::PanicHookInfo<'_>) {
    let (source, line) = match info.location() {
        Some(location) => {
            let path = location.file();
            let source = if path.contains("tch-0.14.0/") {
                match path.rsplit('/').next() {
                    Some("utils.rs") => QaWorkerPanicSource::TorchUtils,
                    Some("tensor.rs" | "tensor_generated.rs") => QaWorkerPanicSource::TorchTensor,
                    _ => QaWorkerPanicSource::TorchOther,
                }
            } else if path.contains("rust-bert-0.22.0/") {
                QaWorkerPanicSource::RustBert
            } else if path.ends_with("src/main.rs") {
                QaWorkerPanicSource::Worker
            } else {
                QaWorkerPanicSource::Other
            };
            (source, location.line())
        }
        None => (QaWorkerPanicSource::Other, 0),
    };
    let message = info
        .payload()
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| info.payload().downcast_ref::<&'static str>().copied())
        .unwrap_or_default();
    let cause = if [
        "Cannot allocate memory",
        "can't allocate memory",
        "DefaultCPUAllocator",
        "std::bad_alloc",
    ]
    .iter()
    .any(|&needle| message.contains(needle))
    {
        QaWorkerPanicCause::Memory
    } else if ["Permission denied", "Operation not permitted"]
        .iter()
        .any(|&needle| message.contains(needle))
    {
        QaWorkerPanicCause::Permission
    } else if [
        "set_num_interop_threads",
        "cannot set number of interop threads",
        "Resource temporarily unavailable",
    ]
    .iter()
    .any(|&needle| message.contains(needle))
    {
        QaWorkerPanicCause::Threads
    } else {
        QaWorkerPanicCause::Other
    };
    let _ = STARTUP_PANIC.set((source, line, cause));
}

fn verify_model_files(dir: &Path, files: &[(&str, &str)], max_file_bytes: u64) -> Result<()> {
    ensure!(dir.is_absolute(), "QA model directory must be absolute");
    for &(name, expected) in files {
        let path = dir.join(name);
        let metadata = fs::symlink_metadata(&path)?;
        // Validate the exact contents before the parser or LibTorch sees the file.
        ensure!(
            metadata.is_file() && (1..=max_file_bytes).contains(&metadata.len()),
            "invalid QA model resource"
        );
        let mut file = fs::File::open(path)?.take(max_file_bytes + 1);
        let mut digest = Sha256::new();
        io::copy(&mut file, &mut digest)?;
        ensure!(
            format!("{:x}", digest.finalize()) == expected,
            "QA model digest mismatch"
        );
    }
    Ok(())
}

fn configure_torch() -> Result<()> {
    // The launcher's OpenMP and MKL limits apply before LibTorch initializes. The
    // explicit intra-op setter also initializes an unrelated native thread pool.
    let threads = env::var("OMP_NUM_THREADS")
        .ok()
        .and_then(|value| value.parse::<i32>().ok())
        .filter(|count| (1..=4).contains(count))
        .unwrap_or(1);
    tch::set_num_interop_threads(1);
    ensure!(
        tch::get_num_threads() == threads && tch::get_num_interop_threads() == 1,
        "QA model did not honor its Torch thread limits"
    );
    Ok(())
}

fn load_model(dir: &Path) -> Result<QuestionAnsweringModel> {
    verify_model_files(dir, &QA_MODEL_FILES, 261_000_000)?;

    let resource = |name: &str| -> Result<LocalResource> {
        let local_path = dir.join(name);
        ensure!(
            local_path.to_str().is_some(),
            "invalid QA model path encoding"
        );
        Ok(LocalResource { local_path })
    };
    QuestionAnsweringModel::new(QuestionAnsweringConfig {
        model_resource: ModelResource::Torch(Box::new(resource("rust_model.ot")?)),
        config_resource: Box::new(resource("config.json")?),
        vocab_resource: Box::new(resource("vocab.txt")?),
        merges_resource: None,
        device: Device::Cpu,
        model_type: ModelType::DistilBert,
        lower_case: false,
        strip_accents: Some(false),
        add_prefix_space: None,
        max_seq_length: MAX_SEQUENCE_TOKENS,
        doc_stride: WINDOW_OVERLAP,
        max_query_length: MAX_QUERY_TOKENS,
        max_answer_length: MAX_ANSWER_TOKENS,
        kind: None,
    })
    .map_err(|_| anyhow!("could not load the pinned QA model"))
}

fn initial_model(
    dir: &Path,
    target: QaModelTarget,
    enable_dialogue: bool,
) -> Result<(ResidentModel, Option<PathBuf>, &'static str)> {
    let nested = dir.join("generator");
    let generator_dir = if nested.try_exists()? {
        nested
    } else {
        dir.to_path_buf()
    };
    match fs::symlink_metadata(dir.join("vocab.txt")) {
        Ok(_) => {
            let model = ResidentModel::Extractive(Box::new(load_model(dir)?));
            let generator_dir = (enable_dialogue
                && dialogue::verify(&generator_dir, target).is_ok())
            .then_some(generator_dir);
            Ok((model, generator_dir, QA_MODEL_REVISION))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            ensure!(enable_dialogue, "QA generator was not enabled");
            let model = ResidentModel::Dialogue(dialogue::load(&generator_dir, target)?);
            Ok((model, Some(generator_dir), target.revision()))
        }
        Err(error) => Err(error.into()),
    }
}

enum ResidentModel {
    Unloaded,
    Extractive(Box<QuestionAnsweringModel>),
    Dialogue(Box<dialogue::Generator>),
}

#[derive(Default)]
struct DialogueResult {
    reply: Option<String>,
    context: Option<QaContextUsage>,
    input_too_large: bool,
}

impl ResidentModel {
    fn extractive(&mut self, dir: &Path) -> Result<&QuestionAnsweringModel> {
        if !matches!(self, Self::Extractive(_)) {
            *self = Self::Unloaded;
            *self = Self::Extractive(Box::new(load_model(dir)?));
        }
        let Self::Extractive(model) = self else {
            unreachable!("extractive model was loaded");
        };
        Ok(model)
    }

    fn dialogue(
        &mut self,
        dir: Option<&Path>,
        request: dialogue::DecodeRequest<'_>,
        stopping: &AtomicBool,
        draft: &mut impl FnMut(&str) -> Result<()>,
    ) -> DialogueResult {
        let skipped = DialogueResult {
            context: Some(QaContextUsage::new(
                request.writing.map_or(request.window_tokens, |writing| {
                    writing.thinking.profile.writing_input_max
                }),
                0,
                0,
            )),
            ..DialogueResult::default()
        };
        let Some(dir) = dir else {
            return skipped;
        };
        if !matches!(self, Self::Dialogue(_)) {
            // Drop the extractor before allocating the generator's weights.
            *self = Self::Unloaded;
            let Ok(Ok(generator)) = panic::catch_unwind(|| dialogue::load(dir, request.target))
            else {
                return skipped;
            };
            *self = Self::Dialogue(generator);
        }
        if stopping.load(Ordering::Acquire) {
            return skipped;
        }
        let Self::Dialogue(generator) = self else {
            unreachable!("dialogue model was loaded");
        };
        let generated = panic::catch_unwind(panic::AssertUnwindSafe(|| {
            dialogue::generate(generator, request, stopping, draft)
        }));
        match generated {
            Ok(Ok(Some(dialogue::Generation::InputTooLarge))) => DialogueResult {
                input_too_large: true,
                ..skipped
            },
            Ok(Ok(Some(dialogue::Generation::Decoded {
                window_tokens,
                input_tokens,
                output_tokens,
                writing_duration_ms,
                reply,
            }))) => DialogueResult {
                reply,
                context: Some({
                    let usage = QaContextUsage::new(window_tokens, input_tokens, 1);
                    writing_duration_ms.map_or(usage, |duration| {
                        usage.with_writing_metrics(output_tokens, duration)
                    })
                }),
                input_too_large: false,
            },
            Ok(Ok(None)) => skipped,
            Ok(Err(_)) | Err(_) => {
                // A failed native call cannot attest how much of the input was processed.
                *self = Self::Unloaded;
                DialogueResult::default()
            }
        }
    }
}

/// Adjacent nested variants of the same extraction aren't competing answers. Disjoint spans
/// with similar confidence are ambiguous and should not produce a finding.
fn best_span<'a>(passage: &QaPassage, candidates: &'a [Answer]) -> Option<&'a Answer> {
    let valid = |answer: &&Answer| {
        let (Ok(start), Ok(end)) = (u32::try_from(answer.start), u32::try_from(answer.end)) else {
            return false;
        };
        answer.score.is_finite()
            && answer.score > 0.0
            && protocol::exact_span(&passage.text, start, end, &answer.answer)
    };
    let mut answers = candidates.iter().filter(valid);
    let best = answers.next()?;
    if best.score < MIN_SCORE
        || answers.any(|candidate| {
            (candidate.end <= best.start || best.end <= candidate.start)
                && candidate.score >= best.score * COMPETITOR_RATIO
        })
    {
        None
    } else {
        Some(best)
    }
}

fn passage_context_usage(query_tokens: usize, passage_tokens: usize) -> (usize, usize) {
    // Mirror rust-bert 0.22.0's QA generate_features loop for the pinned BERT pair
    // encoding: [CLS], question, [SEP], passage window, [SEP].
    let fixed_tokens = query_tokens + BERT_PAIR_SPECIAL_TOKENS;
    let capacity = MAX_SEQUENCE_TOKENS - fixed_tokens;
    let mut start = 0;
    let mut peak_input_tokens = 0;
    let mut windows = 0;
    while windows * WINDOW_OVERLAP < passage_tokens {
        let end = (start + capacity).min(passage_tokens);
        peak_input_tokens = peak_input_tokens.max(fixed_tokens + end - start);
        windows += 1;
        if end == passage_tokens {
            break;
        }
        start = end - WINDOW_OVERLAP;
    }
    (peak_input_tokens, windows)
}

/// Stream at most one independently supported extraction per opaque source ID.
fn answer(
    model: &QuestionAnsweringModel,
    request: QaWorkerRequest,
    report_context: bool,
    output: &mut impl FnMut(QaWorkerReply) -> io::Result<()>,
    stopping: &AtomicBool,
) -> Result<()> {
    let tokenizer = model.get_tokenizer();
    let mut sequence = QaWorkerSequence::default();
    let mut found = 0;
    let mut words = 0;
    let mut peak_input_tokens = 0;
    let mut model_windows = 0;
    let mut unique_answers = BTreeSet::new();
    let query_tokens = tokenizer
        .tokenize_with_offsets(&request.question)
        .tokens
        .len();
    if (1..=MAX_QUERY_TOKENS).contains(&query_tokens) {
        for batch in request.passages.chunks(PASSAGES_PER_BATCH) {
            if stopping.load(Ordering::Acquire) {
                return Ok(());
            }
            let passages = batch
                .iter()
                .filter_map(|passage| {
                    let tokens = tokenizer.tokenize_with_offsets(&passage.text).tokens.len();
                    (1..=MAX_PASSAGE_TOKENS)
                        .contains(&tokens)
                        .then_some((passage, tokens))
                })
                .collect::<Vec<_>>();
            let inputs = passages
                .iter()
                .map(|(passage, _)| QaInput {
                    question: request.question.clone(),
                    context: passage.text.clone(),
                })
                .collect::<Vec<_>>();
            if inputs.is_empty() {
                continue;
            }
            let predicted = model.predict(&inputs, CANDIDATES_PER_PASSAGE, MAX_PHYSICAL_BATCH);
            if report_context {
                for &(_, tokens) in &passages {
                    let (peak, windows) = passage_context_usage(query_tokens, tokens);
                    peak_input_tokens = peak_input_tokens.max(peak);
                    model_windows += windows;
                }
            }
            if stopping.load(Ordering::Acquire) {
                return Ok(());
            }
            for ((passage, _), candidates) in passages.into_iter().zip(&predicted) {
                let Some(best) = best_span(passage, candidates) else {
                    continue;
                };
                let total_words = words + best.answer.split_whitespace().count();
                if total_words > QA_MAX_VISIBLE_WORDS
                    || !unique_answers.insert(best.answer.to_lowercase())
                {
                    continue;
                }
                let event = QaWorkerEvent::Finding {
                    turn_id: request.turn_id.clone(),
                    sequence: found + 1,
                    source_id: passage.source_id.clone(),
                    start: u32::try_from(best.start)?,
                    end: u32::try_from(best.end)?,
                    text: best.answer.clone(),
                };
                sequence.accept(&request, &event)?;
                output(QaWorkerReply::Event { event })?;
                words = total_words;
                found += 1;
                if found as usize == QA_MAX_FINDINGS {
                    break;
                }
            }
            if found as usize == QA_MAX_FINDINGS {
                break;
            }
        }
    }
    let event = QaWorkerEvent::Complete {
        turn_id: request.turn_id.clone(),
        sequence: found + 1,
        outcome: if found == 0 {
            QaWorkerOutcome::InsufficientContext
        } else {
            QaWorkerOutcome::Answered
        },
        context: if report_context {
            Some(QaContextUsage::new(
                QA_CONTEXT_WINDOW_TOKENS,
                u16::try_from(peak_input_tokens)?,
                u16::try_from(model_windows)?,
            ))
        } else {
            None
        },
        reply: None,
    };
    sequence.accept(&request, &event)?;
    output(QaWorkerReply::Event { event })?;
    Ok(())
}

fn complete_passage_findings<'a>(
    request: &QaWorkerRequest,
    passages: impl IntoIterator<Item = &'a QaPassage>,
) -> Result<Vec<QaWorkerEvent>> {
    let mut sequence = QaWorkerSequence::default();
    let mut findings = Vec::new();
    for passage in passages {
        let event = QaWorkerEvent::Finding {
            turn_id: request.turn_id.clone(),
            sequence: u32::try_from(findings.len())? + 1,
            source_id: passage.source_id.clone(),
            start: 0,
            end: u32::try_from(passage.text.chars().count())?,
            text: passage.text.clone(),
        };
        // A candidate that would exceed a bound leaves the sequence unchanged.
        if sequence.accept(request, &event).is_ok() {
            findings.push(event);
        }
        if findings.len() == QA_MAX_FINDINGS {
            break;
        }
    }
    Ok(findings)
}

fn operational_answer(
    request: &QaWorkerRequest,
    reply: Option<String>,
) -> Result<(Option<String>, Vec<QaWorkerEvent>)> {
    if let Some(sources) = reply
        .as_deref()
        .and_then(|text| verified_operational_sources(request, text))
    {
        let source_count = sources.len();
        let findings = complete_passage_findings(request, sources)?;
        if source_count > 0 && findings.len() == source_count {
            return Ok((reply, findings));
        }
    }
    Ok((None, Vec::new()))
}

fn contextual_answer(
    request: &QaWorkerRequest,
    reply: Option<String>,
) -> Result<(Option<String>, Vec<QaWorkerEvent>)> {
    let Some(reply) = reply.filter(|text| valid_uncited_reply(request, text)) else {
        return Ok((None, Vec::new()));
    };
    // These findings report the frozen workstation observations independently of the
    // general explanation.
    let findings = complete_passage_findings(request, &request.passages)?;
    if findings.len() != request.passages.len() {
        return Ok((None, Vec::new()));
    }
    Ok((Some(reply), findings))
}

fn draft_prefix<'a>(
    request: &QaWorkerRequest,
    text: &'a str,
    operational: bool,
) -> Option<&'a str> {
    let text = text.trim();
    // Byte-level tokenizers can temporarily end on an incomplete UTF-8 character.
    if text.contains('\u{fffd}') {
        return None;
    }
    if operational {
        if valid_operational_draft(request, text) {
            return Some(text);
        }
        text.rmatch_indices('.').find_map(|(index, _)| {
            let prefix = &text[..=index];
            valid_operational_draft(request, prefix).then_some(prefix)
        })
    } else {
        Some(text)
    }
}

fn answer_dialogue(
    model: &mut ResidentModel,
    model_dir: Option<&Path>,
    request: &QaWorkerRequest,
    decode: dialogue::DecodeRequest<'_>,
    report_context: bool,
    output: &mut impl FnMut(QaWorkerReply) -> io::Result<()>,
    stopping: &AtomicBool,
) -> Result<()> {
    let kind = decode.dialogue.kind;
    let operational = kind == QaDialogueKind::Operational;
    let mut sequence = QaWorkerSequence::default();
    let mut emitted = String::new();
    let DialogueResult {
        reply,
        context,
        input_too_large,
    } = model.dialogue(model_dir, decode, stopping, &mut |text| {
        if kind == QaDialogueKind::Contextual {
            return Ok(());
        }
        let Some(prefix) = draft_prefix(request, text, operational) else {
            return Ok(());
        };
        let Some(delta) = prefix
            .strip_prefix(emitted.as_str())
            .filter(|delta| valid_draft_delta(delta))
        else {
            return Ok(());
        };
        let event = QaWorkerEvent::Delta {
            turn_id: request.turn_id.clone(),
            sequence: sequence.next_sequence(),
            text: delta.to_owned(),
        };
        // The shared sequence also owns cumulative draft bytes and event caps.
        if sequence.accept(request, &event).is_ok() {
            output(QaWorkerReply::Event { event })?;
            emitted.push_str(delta);
        }
        Ok(())
    });
    if stopping.load(Ordering::Acquire) {
        return Ok(());
    }
    let (reply, findings) = match kind {
        QaDialogueKind::Operational => operational_answer(request, reply)?,
        QaDialogueKind::Contextual => contextual_answer(request, reply)?,
        _ => (
            reply.filter(|text| valid_uncited_reply(request, text)),
            Vec::new(),
        ),
    };
    let answered = reply.is_some() || !findings.is_empty();
    for mut event in findings {
        if stopping.load(Ordering::Acquire) {
            return Ok(());
        }
        if let QaWorkerEvent::Finding {
            sequence: number, ..
        } = &mut event
        {
            *number = sequence.next_sequence();
        }
        sequence.accept(request, &event)?;
        output(QaWorkerReply::Event { event })?;
    }
    if stopping.load(Ordering::Acquire) {
        return Ok(());
    }
    let event = QaWorkerEvent::Complete {
        turn_id: request.turn_id.clone(),
        sequence: sequence.next_sequence(),
        outcome: if answered {
            QaWorkerOutcome::Answered
        } else if input_too_large {
            QaWorkerOutcome::InputTooLarge
        } else {
            QaWorkerOutcome::InsufficientContext
        },
        context: if report_context { context } else { None },
        reply,
    };
    sequence.accept(request, &event)?;
    output(QaWorkerReply::Event { event })?;
    Ok(())
}

fn receive_commands(stopping: Arc<AtomicBool>) -> io::Result<mpsc::Receiver<QaWorkerCommand>> {
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("qa-input".into())
        .spawn(move || {
            let mut input = BufReader::new(io::stdin().lock());
            loop {
                match frame::read::<QaWorkerCommand>(&mut input, QA_MAX_FRAME_BYTES) {
                    Ok(Some(QaWorkerCommand::Shutdown)) => break,
                    Ok(Some(command)) => {
                        if sender.try_send(command).is_err() {
                            break;
                        }
                    }
                    // A disconnected supervisor cannot reap a wedged native
                    // prediction. Exit the process independently of that thread.
                    _ => {
                        // SAFETY: This private worker has no durable writes to flush.
                        unsafe { libc::_exit(1) }
                    }
                }
            }
            stopping.store(true, Ordering::Release);
        })?;
    Ok(receiver)
}

#[derive(Clone, Copy)]
enum GeneralSupport {
    Disabled,
    Dialogue,
    JobLogs,
    TwoPass {
        position_tokens: u16,
        model_position_budgets: bool,
        choice: bool,
    },
}

fn ready(
    dialogue: bool,
    streaming: bool,
    response_plan: bool,
    decoded_clarification: bool,
    general_support: GeneralSupport,
    model_revision: &str,
    window_tokens: u16,
) -> QaWorkerReply {
    let model_revision = model_revision.into();
    if dialogue && streaming && response_plan {
        match general_support {
            GeneralSupport::TwoPass {
                position_tokens,
                model_position_budgets,
                choice,
            } => {
                return QaWorkerReply::ReadyWithTwoPass {
                    protocol: QA_WORKER_PROTOCOL,
                    model_revision,
                    position_tokens,
                    model_position_budgets,
                    choice,
                }
            }
            GeneralSupport::JobLogs => {
                return QaWorkerReply::ReadyWithJobLogContext {
                    protocol: QA_WORKER_PROTOCOL,
                    model_revision,
                    window_tokens,
                }
            }
            GeneralSupport::Dialogue => {
                return QaWorkerReply::ReadyWithGeneralDialogue {
                    protocol: QA_WORKER_PROTOCOL,
                    model_revision,
                    window_tokens,
                }
            }
            GeneralSupport::Disabled => {}
        }
        if decoded_clarification {
            return QaWorkerReply::ReadyWithDecodedClarification {
                protocol: QA_WORKER_PROTOCOL,
                model_revision,
                window_tokens,
            };
        }
        return QaWorkerReply::ReadyWithResponsePlan {
            protocol: QA_WORKER_PROTOCOL,
            model_revision,
            window_tokens,
        };
    }
    match (dialogue, streaming, window_tokens) {
        (true, true, QA_LEGACY_STREAMING_WINDOW_TOKENS) => QaWorkerReply::ReadyWithStreaming {
            protocol: QA_WORKER_PROTOCOL,
            model_revision,
        },
        (true, true, window_tokens) => QaWorkerReply::ReadyWithStreamingContext {
            protocol: QA_WORKER_PROTOCOL,
            model_revision,
            window_tokens,
        },
        (true, false, _) => QaWorkerReply::ReadyWithDialogue {
            protocol: QA_WORKER_PROTOCOL,
            model_revision,
        },
        (false, _, _) => QaWorkerReply::Ready {
            protocol: QA_WORKER_PROTOCOL,
            model_revision,
        },
    }
}

pub(crate) fn run(
    mut send: impl FnMut(QaWorkerReply, Option<QaDialogueKind>) -> io::Result<()>,
) -> Result<()> {
    // Even an unexpected parser or model failure must not write request data to stderr.
    panic::set_hook(Box::new(startup_panic));
    let mut args = env::args_os().skip(1);
    ensure!(
        args.next().as_deref() == Some("--model-dir".as_ref()),
        "missing QA model directory"
    );
    let dir = args
        .next()
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("missing QA model directory"))?;
    ensure!(args.next().is_none(), "unexpected QA worker arguments");

    // Older launchers reject unknown fields in a terminal event.
    let report_context = env::var_os(QA_CONTEXT_USAGE_ENV).as_deref() == Some("1".as_ref());
    let enable_dialogue = env::var_os(QA_DIALOGUE_ENV).as_deref() == Some("1".as_ref());
    let streaming = env::var_os(QA_STREAMING_ENV).as_deref() == Some("1".as_ref());
    let response_plan = report_context
        && enable_dialogue
        && streaming
        && env::var_os(QA_RESPONSE_PLAN_ENV).as_deref() == Some("1".as_ref());
    let decoded_clarification =
        response_plan && env::var_os(QA_DECODED_CLARIFICATION_ENV).as_deref() == Some("1".as_ref());
    let general_dialogue = decoded_clarification
        && env::var_os(QA_GENERAL_DIALOGUE_ENV).as_deref() == Some("1".as_ref());
    let job_log_context =
        general_dialogue && env::var_os(QA_JOB_LOG_CONTEXT_ENV).as_deref() == Some("1".as_ref());
    let target = match env::var_os(QA_MODEL_TARGET_ENV) {
        None => QaModelTarget::default(),
        Some(value) => value
            .to_str()
            .and_then(QaModelTarget::from_slug)
            .ok_or_else(|| anyhow!("invalid QA model target"))?,
    };
    let model_context =
        general_dialogue || env::var_os(QA_MODEL_CONTEXT_ENV).as_deref() == Some("1".as_ref());
    let window_tokens = match (streaming, model_context) {
        (true, true) => target.input_tokens(),
        (true, false) => QA_LEGACY_STREAMING_WINDOW_TOKENS,
        (false, _) => QA_CONTEXT_WINDOW_TOKENS,
    };
    let stopping = Arc::new(AtomicBool::new(false));
    let commands = receive_commands(stopping.clone())?;
    let (mut model, generator_dir, model_revision) = match panic::catch_unwind(|| {
        configure_torch()?;
        initial_model(&dir, target, enable_dialogue)
    }) {
        Ok(model) => model?,
        Err(_) => {
            let (source, line, cause) = STARTUP_PANIC.get().copied().unwrap_or((
                QaWorkerPanicSource::Other,
                0,
                QaWorkerPanicCause::Other,
            ));
            send(
                QaWorkerReply::StartupFailed {
                    source,
                    line,
                    cause,
                },
                None,
            )?;
            return Err(anyhow!("QA model process panicked during startup"));
        }
    };
    let two_pass = job_log_context
        && target.is_gpt2()
        && matches!(&model, ResidentModel::Dialogue(_))
        && env::var_os(QA_TWO_PASS_ENV).as_deref() == Some("1".as_ref());
    let model_position_budgets =
        two_pass && env::var_os(QA_MODEL_POSITION_BUDGETS_ENV).as_deref() == Some("1".as_ref());
    let choice = two_pass && env::var_os(QA_CHOICE_ENV).as_deref() == Some("1".as_ref());
    let general_support = if two_pass {
        GeneralSupport::TwoPass {
            position_tokens: target
                .position_tokens()
                .ok_or_else(|| anyhow!("QA model does not support both inference passes"))?,
            model_position_budgets,
            choice,
        }
    } else if job_log_context {
        GeneralSupport::JobLogs
    } else if general_dialogue {
        GeneralSupport::Dialogue
    } else {
        GeneralSupport::Disabled
    };
    let validate_profile = |profile: protocol::QaInferenceProfile| {
        if model_position_budgets {
            profile.validate_for_model(target)
        } else {
            profile.validate_legacy()
        }
    };
    send(
        ready(
            generator_dir.is_some(),
            streaming,
            response_plan,
            decoded_clarification,
            general_support,
            model_revision,
            window_tokens,
        ),
        None,
    )?;
    for command in commands {
        if stopping.load(Ordering::Acquire) {
            break;
        }
        match command {
            QaWorkerCommand::Ping => send(
                ready(
                    generator_dir.is_some(),
                    streaming,
                    response_plan,
                    decoded_clarification,
                    general_support,
                    model_revision,
                    window_tokens,
                ),
                None,
            )?,
            QaWorkerCommand::Think { request, profile } => {
                ensure!(two_pass, "QA two-pass support was not negotiated");
                request.validate()?;
                validate_profile(profile)?;
                ensure!(
                    request.thinking.is_none() && request.plan.is_some(),
                    "QA Thinking requires an eligible plan"
                );
                let ResidentModel::Dialogue(generator) = &model else {
                    return Err(anyhow!("QA Thinking requires a resident generator"));
                };
                let record = dialogue::think(generator, target, &request, profile, &stopping)?;
                if !stopping.load(Ordering::Acquire) {
                    send(
                        QaWorkerReply::Thinking {
                            turn_id: request.turn_id,
                            snapshot_id: request.snapshot_id,
                            record,
                        },
                        None,
                    )?;
                }
            }
            QaWorkerCommand::Ask { request } => {
                let request = *request;
                request.validate()?;
                ensure!(
                    request.plan.is_none() || response_plan,
                    "QA response plan support was not negotiated"
                );
                ensure!(
                    request.thinking.is_some() == two_pass,
                    "QA Writing requires an accepted decision record"
                );
                if let Some(thinking) = &request.thinking {
                    validate_profile(thinking.profile)?;
                }
                let kind = request.dialogue.as_ref().map(|dialogue| dialogue.kind);
                ensure!(
                    general_dialogue || !kind.is_some_and(QaDialogueKind::needs_general_support),
                    "QA general dialogue support was not negotiated"
                );
                ensure!(
                    job_log_context || !request.passages.iter().any(|passage| passage.job_log_tail),
                    "QA job log context support was not negotiated"
                );
                let mut output = |reply| send(reply, kind);
                if let Some(dialogue) = &request.dialogue {
                    answer_dialogue(
                        &mut model,
                        generator_dir.as_deref(),
                        &request,
                        dialogue::DecodeRequest {
                            target,
                            streaming,
                            window_tokens,
                            question: &request.question,
                            dialogue,
                            passages: &request.passages,
                            plan: request.plan.as_ref(),
                            writing: request.thinking.as_ref().map(|thinking| {
                                dialogue::WritingInput {
                                    thinking,
                                    previous_exchange: request.previous_exchange.as_ref(),
                                }
                            }),
                            decoded_clarification,
                        },
                        report_context,
                        &mut output,
                        &stopping,
                    )?;
                } else {
                    ensure!(
                        model_revision == QA_MODEL_REVISION,
                        "QA chat model requires a typed inference request"
                    );
                    let extractive = model.extractive(&dir)?;
                    if !stopping.load(Ordering::Acquire) {
                        answer(extractive, request, report_context, &mut output, &stopping)?;
                    }
                }
            }
            QaWorkerCommand::Choose { request } => {
                ensure!(choice, "QA choice support was not negotiated");
                request.validate()?;
                let ResidentModel::Dialogue(generator) = &model else {
                    return Err(anyhow!("QA choice requires a resident generator"));
                };
                let selected = dialogue::choose(generator, target, &request, &stopping)?;
                if !stopping.load(Ordering::Acquire) {
                    let (choice, input_tokens, scores) = match selected {
                        Some(scored) => (
                            request.options.get(scored.index).cloned(),
                            scored.input_tokens,
                            scored.scores,
                        ),
                        None => (None, 0, Vec::new()),
                    };
                    send(
                        QaWorkerReply::Choice {
                            request_id: request.request_id,
                            choice,
                            input_tokens,
                            scores,
                        },
                        None,
                    )?;
                }
            }
            QaWorkerCommand::Reason { request } => {
                ensure!(choice, "QA choice support was not negotiated");
                request.validate()?;
                let ResidentModel::Dialogue(generator) = &model else {
                    return Err(anyhow!("QA reason requires a resident generator"));
                };
                let written = dialogue::reason(generator, target, &request, &stopping)?;
                if !stopping.load(Ordering::Acquire) {
                    let (text, output_tokens) =
                        written.map_or((None, 0), |(text, tokens)| (Some(text), tokens));
                    send(
                        QaWorkerReply::Reason {
                            request_id: request.request_id,
                            text,
                            output_tokens,
                        },
                        None,
                    )?;
                }
            }
            QaWorkerCommand::Shutdown => return Ok(()),
            QaWorkerCommand::Open
            | QaWorkerCommand::OpenWithContext
            | QaWorkerCommand::OpenWithDialogue
            | QaWorkerCommand::OpenWithStreaming => {
                return Err(anyhow!("unexpected QA worker handshake"));
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let mut output = BufWriter::new(io::stdout().lock());
    if run(|reply, _kind| frame::write(&mut output, &reply)).is_ok() {
        ExitCode::SUCCESS
    } else {
        eprintln!("QA model process unavailable");
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use protocol::QaWorkerDialogue;

    use super::*;

    fn candidate(score: f64, start: usize, end: usize, answer: &str) -> Answer {
        Answer {
            score,
            start,
            end,
            answer: answer.into(),
        }
    }

    #[test]
    fn measures_bert_sequence_limit_and_overlapping_windows() {
        assert_eq!(passage_context_usage(8, 0), (0, 0));
        assert_eq!(passage_context_usage(8, 12), (23, 1));
        assert_eq!(passage_context_usage(96, 157), (256, 1));
        assert_eq!(passage_context_usage(96, 158), (256, 2));
        assert_eq!(passage_context_usage(96, 282), (256, 2));
        assert_eq!(passage_context_usage(96, 283), (256, 3));
    }

    #[test]
    fn admits_exact_unicode_extraction_and_abstains_over_competing_spans() {
        let source = QaPassage::new("probe".into(), "État du café: prêt, ou arrêté.".into());
        let exact = candidate(0.81, 14, 18, "prêt");
        let ambiguous = candidate(0.72, 23, 29, "arrêté");
        assert!(best_span(&source, std::slice::from_ref(&exact)).is_some());
        assert!(best_span(&source, &[exact, ambiguous]).is_none());
        assert!(best_span(&source, &[candidate(0.07, 14, 18, "prêt")]).is_none());
        assert!(best_span(&source, &[candidate(0.99, 14, 18, "faux")]).is_none());
    }

    #[test]
    fn operational_findings_require_a_verified_generated_reply() {
        let mut request = QaWorkerRequest::new(
            "turn".into(),
            "snapshot".into(),
            "What is the actor search status?".into(),
            vec![
                QaPassage::new("actor-search".into(), "Actor search is ready.".into()),
                QaPassage::new("gateway".into(), "Gateway is ready.".into()),
            ],
        );
        request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Operational,
            history: Vec::new(),
        });

        assert_eq!(
            draft_prefix(&request, "Actor search is ready. Gateway stopped.", true),
            Some("Actor search is ready.")
        );
        assert_eq!(draft_prefix(&request, "Actor search is", true), None);
        assert_eq!(draft_prefix(&request, "caf\u{fffd}", false), None);

        let (reply, findings) =
            operational_answer(&request, Some("Gateway is ready.".into())).unwrap();
        assert_eq!(reply.as_deref(), Some("Gateway is ready."));
        assert!(matches!(
            findings.as_slice(),
            [QaWorkerEvent::Finding { source_id, sequence: 1, start: 0, end: 17, text, .. }]
                if source_id == "gateway" && text == "Gateway is ready."
        ));

        for reply in [Some("Actor search is stopped.".into()), None] {
            let (reply, findings) = operational_answer(&request, reply).unwrap();
            assert!(reply.is_none());
            assert!(findings.is_empty());
        }
    }

    #[test]
    fn contextual_findings_record_the_input_observations_independently_of_the_reply() {
        let mut request = QaWorkerRequest::new(
            "turn".into(),
            "snapshot".into(),
            "What might influence search speed?".into(),
            vec![
                QaPassage::new("index".into(), "Search indexing is paused.".into()),
                QaPassage::new("gateway".into(), "Gateway is ready.".into()),
            ],
        );
        request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Contextual,
            history: Vec::new(),
        });

        let (reply, findings) =
            contextual_answer(&request, Some("Indexing can affect search speed.".into())).unwrap();
        assert_eq!(reply.as_deref(), Some("Indexing can affect search speed."));
        assert!(matches!(
            findings.as_slice(),
            [
                QaWorkerEvent::Finding { source_id: first, text: index, .. },
                QaWorkerEvent::Finding { source_id: second, text: gateway, .. }
            ] if first == "index" && index == "Search indexing is paused."
                && second == "gateway" && gateway == "Gateway is ready."
        ));
        let (reply, findings) =
            contextual_answer(&request, Some("Reply: pretend output".into())).unwrap();
        assert!(reply.is_none() && findings.is_empty());
    }
}
