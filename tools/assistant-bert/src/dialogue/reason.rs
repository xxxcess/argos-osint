//! One short greedy sentence after a validated BBK Auto pilot choice.
//!
//! The choice is already made and validated by the caller; this only writes why. It
//! stops at end of text, the first sentence end, `max_tokens` or `budget_ms`, whichever
//! comes first, and returns plain text or none.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use anyhow::Result;
use rust_bert::pipelines::generation_utils::Cache;
use tch::Tensor;

use super::super::protocol::qa_plain_reason;
use super::super::protocol::QaReasonRequest;
use super::gpt2;

/// The reason text and the tokens written, or `None` when the prompt does not fit or
/// nothing was written in budget.
pub(super) fn reason(
    model: &gpt2::Model,
    request: &QaReasonRequest,
    positions: u16,
    stopping: &AtomicBool,
) -> Result<Option<(String, u16)>> {
    let deadline = Instant::now() + Duration::from_millis(u64::from(request.budget_ms));
    let tokenizer = &model.tokenizer;
    let room = positions.saturating_sub(request.max_tokens);
    let Some(ids) = super::bounded_ids(tokenizer, &request.prompt, room, None) else {
        return Ok(None);
    };
    let _guard = tch::no_grad_guard();
    let mut input = Tensor::f_from_slice(&ids)?.f_unsqueeze(0)?;
    let mut cache = Cache::None;
    let mut written: Vec<i64> = Vec::new();
    while written.len() < usize::from(request.max_tokens)
        && Instant::now() < deadline
        && !stopping.load(Ordering::Acquire)
    {
        let output = model.forward(&input, std::mem::replace(&mut cache, Cache::None))?;
        let next = output
            .lm_logits
            .f_argmax(-1, false)?
            .f_int64_value(&[0, 0])?;
        if next == model.eos {
            break;
        }
        written.push(next);
        let text = tokenizer.decode(&written, true, false);
        if text.contains(['.', '!', '?', '\n']) {
            break;
        }
        cache = output.cache;
        input = Tensor::f_from_slice(&[next])?.f_unsqueeze(0)?;
    }
    if stopping.load(Ordering::Acquire) {
        return Ok(None);
    }
    let text = tokenizer.decode(&written, true, false);
    Ok(qa_plain_reason(&text).map(|text| (text, u16::try_from(written.len()).unwrap_or(u16::MAX))))
}
