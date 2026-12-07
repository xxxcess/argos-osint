//! Isolated constrained choice: one forward pass, one scored token per option label.
//!
//! Used by BBK Auto pilot. It never generates free text, so a reply is always one of
//! the caller's labels or none.

use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use anyhow::Result;
use rust_bert::pipelines::generation_utils::Cache;
use tch::Tensor;

use super::super::protocol::QaChoiceRequest;
use super::gpt2;

/// One scored choice: the best option index, the prompt token count and every
/// option's first-token logit in request order.
pub(crate) struct Scored {
    pub(crate) index: usize,
    pub(crate) input_tokens: u16,
    pub(crate) scores: Vec<f32>,
}

/// The scored choice, or `None` when the prompt does not fit or the labels do not
/// tokenize to distinct first tokens after it.
pub(super) fn choose(
    model: &gpt2::Model,
    request: &QaChoiceRequest,
    positions: u16,
    stopping: &AtomicBool,
) -> Result<Option<Scored>> {
    let tokenizer = &model.tokenizer;
    let Some(ids) = super::bounded_ids(
        tokenizer,
        &request.prompt,
        positions.saturating_sub(1),
        None,
    ) else {
        return Ok(None);
    };
    let mut firsts = Vec::with_capacity(request.options.len());
    for option in &request.options {
        let continuation = format!("{} {option}", request.prompt);
        let tokens = tokenizer.convert_tokens_to_ids(&tokenizer.tokenize(&continuation));
        let Some(&first) = tokens.strip_prefix(ids.as_slice()).and_then(<[i64]>::first) else {
            return Ok(None);
        };
        firsts.push(first);
    }
    if firsts.iter().collect::<BTreeSet<_>>().len() != firsts.len()
        || stopping.load(Ordering::Acquire)
    {
        return Ok(None);
    }
    let input = Tensor::f_from_slice(&ids)?.f_unsqueeze(0)?;
    let logits = tch::no_grad(|| model.forward(&input, Cache::None))?.lm_logits;
    if stopping.load(Ordering::Acquire) {
        return Ok(None);
    }
    let mut best: Option<(f64, usize)> = None;
    let mut scores = Vec::with_capacity(firsts.len());
    for (index, token) in firsts.into_iter().enumerate() {
        let score = logits.f_double_value(&[0, 0, token])?;
        scores.push(score as f32);
        if score.is_finite() && best.is_none_or(|(value, _)| score > value) {
            best = Some((score, index));
        }
    }
    Ok(best.map(|(_, index)| Scored {
        index,
        input_tokens: u16::try_from(ids.len()).unwrap_or(u16::MAX),
        scores,
    }))
}
